//! Knowledge base (`kh kb`): raw notes, the four lists, set-up, the search index. Owner: C2.

use std::cell::RefCell;
use std::collections::HashSet;

use serde_json::{Value, json};

use super::{Ctx, Outcome};
use crate::error::KhError;
use crate::formats::kb::{
    AGENT_INSTRUCTION_FILES, KbDir, SEARCH_INDEX, Scaffold, SetupPlan, SetupStatus, VERSION_FILE,
    plan_setup, query_words, raw_note, search_index, setup_message,
};
use crate::formats::wiki_links::parse_frontmatter;
use crate::store::{Base, Change, Store};

/// A file as UTF-8 text; `None` when missing.
pub(super) fn read_text(store: &dyn Store, path: &str) -> Result<Option<String>, KhError> {
    match store.read(path)? {
        None => Ok(None),
        Some(f) => Ok(Some(f.text()?.to_string())),
    }
}

/// The first non-empty line, at most 80 characters.
fn first_line_title(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .chars()
        .take(80)
        .collect()
}

fn plan_add(
    cx: &Ctx,
    title: Option<&str>,
    text: &str,
    tags: &[String],
) -> Result<(String, String, String), KhError> {
    if text.trim().is_empty() {
        return Err(KhError::Usage("the note is empty".into()));
    }
    let title = match title.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => t.to_string(),
        None => first_line_title(text),
    };
    let (path, content) = raw_note(&title, text, tags, &cx.now);
    Ok((title, path, content))
}

/// The path `kh kb add` would write now, without writing.
pub fn add_path(
    cx: &Ctx,
    title: Option<&str>,
    text: &str,
    tags: &[String],
) -> Result<String, KhError> {
    plan_add(cx, title, text, tags).map(|(_, path, _)| path)
}

/// `kh kb add`: a raw note `.kh/raw/<ms>-<slug>.md`, created without reading (never overwrites).
pub fn add(cx: &Ctx, title: Option<&str>, text: &str, tags: &[String]) -> Result<Outcome, KhError> {
    let (title, path, content) = plan_add(cx, title, text, tags)?;
    let msg = cx.message(format!("note: add \"{title}\""));
    let c = cx
        .store
        .commit(&[Change::put(&path, content, Base::Absent)], &msg)?;
    Ok(Outcome::new("kb.add")
        .committed(&c)
        .path(&path)
        .with("title", title))
}

/// `kh kb list <dir>`: the pages of one list, by path.
pub fn list(cx: &Ctx, dir: KbDir) -> Result<Vec<Value>, KhError> {
    Ok(cx
        .store
        .tree()?
        .into_iter()
        .filter(|e| dir.holds(&e.path))
        .map(|e| {
            let name = e.path.rsplit('/').next().unwrap_or(&e.path).to_string();
            json!({
                "kind": format!("kb.{}", dir.name()),
                "path": e.path,
                "name": name,
                "size": e.size,
                "sha": e.sha,
            })
        })
        .collect())
}

/// `kh kb cat <name>`: the page called `name` (path, filename or filename without `.md`) in the
/// raw list, the wiki, processed, then the journal.
pub fn cat(cx: &Ctx, name: &str) -> Result<(String, String), KhError> {
    let tree = cx.store.tree()?;
    let want = name.trim();
    let with_ext = format!("{want}.md");
    for dir in [KbDir::Raw, KbDir::Wiki, KbDir::Processed, KbDir::Journal] {
        let found = tree.iter().filter(|e| dir.holds(&e.path)).find(|e| {
            let base = e.path.rsplit('/').next().unwrap_or(&e.path);
            e.path == want || base == want || base == with_ext
        });
        if let Some(e) = found {
            let text = read_text(cx.store, &e.path)?
                .ok_or_else(|| KhError::NotFound(format!("{}: gone", e.path)))?;
            return Ok((e.path.clone(), text));
        }
    }
    Err(KhError::NotFound(format!(
        "no knowledge base page {name:?}"
    )))
}

/// `kh kb find`: the search index (`.kh/search.kb.json`); without one, or without a hit, a scan
/// of the wiki pages for the words.
pub fn find(cx: &Ctx, query: &str, limit: usize) -> Result<Vec<Value>, KhError> {
    if query_words(query).is_empty() {
        return Err(KhError::Usage("nothing to search for".into()));
    }
    if let Some(text) = read_text(cx.store, SEARCH_INDEX)?
        && let Some(hits) = search_index(&text, query, limit)
        && !hits.is_empty()
    {
        return Ok(hits
            .into_iter()
            .map(|h| {
                json!({
                    "kind": "kb.hit",
                    "path": format!("{}/{}", crate::formats::kb::WIKI_DIR, h.page),
                    "id": h.page,
                    "title": h.title,
                    "type": h.kind,
                    "tags": h.tags,
                    "score": h.score,
                    "source": "index",
                })
            })
            .collect());
    }
    scan_wiki(cx, query, limit)
}

fn scan_wiki(cx: &Ctx, query: &str, limit: usize) -> Result<Vec<Value>, KhError> {
    let words = query_words(query);
    let mut hits: Vec<(usize, Value)> = Vec::new();
    for e in cx
        .store
        .tree()?
        .iter()
        .filter(|e| KbDir::Wiki.holds(&e.path))
    {
        let Some(text) = read_text(cx.store, &e.path)? else {
            continue;
        };
        let lower = format!("{} {}", e.path.to_lowercase(), text.to_lowercase());
        let score = words.iter().filter(|w| lower.contains(w.as_str())).count();
        if score == 0 {
            continue;
        }
        let meta = parse_frontmatter(&text);
        let id = e.path.rsplit('/').next().unwrap_or(&e.path).to_string();
        hits.push((
            score,
            json!({
                "kind": "kb.hit", "path": e.path, "id": id, "title": meta.title,
                "type": meta.kind, "tags": meta.tags, "score": score, "source": "scan",
            }),
        ));
    }
    hits.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1["path"].as_str().cmp(&b.1["path"].as_str()))
    });
    Ok(hits.into_iter().take(limit).map(|(_, v)| v).collect())
}

/// What `kb setup` found or did.
#[derive(Clone, Debug)]
pub struct Setup {
    pub status: SetupStatus,
    pub installed: Option<String>,
    /// The files written (or, with `check`, the files that would be).
    pub files: Vec<String>,
    pub outcome: Outcome,
}

fn all_paths(scaffold: &Scaffold) -> Vec<String> {
    let mut paths: Vec<String> = vec![VERSION_FILE.to_string()];
    paths.extend(AGENT_INSTRUCTION_FILES.map(String::from));
    for (p, _) in scaffold.data.iter().chain(&scaffold.skills) {
        if !paths.contains(p) {
            paths.push(p.clone());
        }
    }
    paths
}

fn plan_for(
    files: &[Option<crate::store::File>],
    paths: &[String],
    scaffold: &Scaffold,
) -> SetupPlan {
    let text = |p: &str| {
        paths
            .iter()
            .position(|x| x == p)
            .and_then(|i| files[i].as_ref())
            .and_then(|f| String::from_utf8(f.bytes.clone()).ok())
    };
    let present: HashSet<&str> = paths
        .iter()
        .zip(files)
        .filter(|(_, f)| f.is_some())
        .map(|(p, _)| p.as_str())
        .collect();
    plan_setup(&|p| present.contains(p), &text, scaffold, true)
}

/// `kh kb setup [--check]`: skills, scaffold and the `CLAUDE.md` / `AGENTS.md` section, in one
/// commit. Creates what is missing (never overwrites notes, log or schema), rewrites skills an
/// older version installed. `check` writes nothing.
pub fn setup(cx: &Ctx, scaffold: &Scaffold, check: bool) -> Result<Setup, KhError> {
    let paths = all_paths(scaffold);
    let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
    if check {
        let files = refs
            .iter()
            .map(|p| cx.store.read(p))
            .collect::<Result<Vec<_>, _>>()?;
        let plan = plan_for(&files, &paths, scaffold);
        return Ok(finish(plan, Outcome::new("kb.check"), scaffold));
    }
    let installed = read_text(cx.store, VERSION_FILE)?.map(|v| v.trim().to_string());
    let message = cx.message(setup_message(installed.as_deref(), &scaffold.version));
    let seen: RefCell<Option<SetupPlan>> = RefCell::new(None);
    let commit = cx.store.edit_many(&refs, &message, &|files| {
        let plan = plan_for(files, &paths, scaffold);
        let edits = plan
            .writes
            .iter()
            .map(|(p, c)| (p.clone(), Some(c.clone().into_bytes())))
            .collect();
        *seen.borrow_mut() = Some(plan);
        Ok(edits)
    })?;
    let plan = seen
        .take()
        .ok_or_else(|| KhError::Other("kb setup: no plan".into()))?;
    Ok(finish(
        plan,
        Outcome::new("kb.setup").committed(&commit),
        scaffold,
    ))
}

fn finish(plan: SetupPlan, outcome: Outcome, scaffold: &Scaffold) -> Setup {
    let files: Vec<String> = plan.writes.iter().map(|(p, _)| p.clone()).collect();
    let status = if files.is_empty() {
        SetupStatus::Current
    } else {
        SetupStatus::Outdated
    };
    let mut outcome = outcome;
    outcome.ok = status == SetupStatus::Current || outcome.action != "kb.check";
    let outcome = outcome
        .with(
            "status",
            match status {
                SetupStatus::Current => "current",
                _ => "outdated",
            },
        )
        .with("version", scaffold.version.clone())
        .with("files", files.clone());
    Setup {
        status,
        installed: plan.installed,
        files,
        outcome,
    }
}
