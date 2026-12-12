//! Marketplaces: `marketplace add/list/remove`, `install`, `update`, `remove`, `search`, `index`. IO.
//! Plan: teach-3-plan.md (T8); decisions teach-2-eval.md 2.5, 2.6. Nothing here runs on `show`.

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, IsTerminal, Write};
use std::path::{Path, PathBuf};

use anyhow::Result;

use super::git::{self, DEFAULT_TIMEOUT};
use super::index::{
    Config, Index, IndexDoc, IndexOverlay, LockEntry, Marketplace, check_market_name, check_ref,
    config_to_string, index_to_string, lock_key, normalize_url, parse_config, parse_index,
    parse_spec,
};
use super::paths::Paths;
use super::store::{
    escape_controls, installed_markets, installed_overlay_path, installed_path, read_capped,
    read_lock, read_opt, sha256_hex, write_atomic, write_lock,
};
use super::types::{Doc, Level};
use super::{coded, doc, overlay, store};

const DEFAULT_REPO: &str = "boringdevtools/teach-docs";
const INDEX_FILE: &str = "teach-index.toml";

fn allow_file() -> bool {
    std::env::var("MAGIC_TEACH_ALLOW_FILE").is_ok_and(|v| v == "1")
}

fn config_path(paths: &Paths) -> PathBuf {
    paths.config.join("teach.toml")
}

fn load_config(paths: &Paths) -> Result<Config> {
    match read_opt(&config_path(paths))? {
        Some(t) => parse_config(&t, allow_file()),
        None => Ok(Config::default()),
    }
}

fn default_market() -> Result<Marketplace> {
    let over = std::env::var("MAGIC_TEACH_DEFAULT_URL")
        .ok()
        .filter(|v| !v.is_empty());
    let (url, git_ref) = match over {
        Some(u) => (u, None),
        None => (DEFAULT_REPO.to_string(), Some("main".to_string())),
    };
    Ok(Marketplace {
        name: "default".into(),
        url: normalize_url(&url, allow_file())?,
        git_ref,
    })
}

/// Configured marketplaces in order, then `default` (unless disabled).
fn markets(paths: &Paths) -> Result<Vec<Marketplace>> {
    let cfg = load_config(paths)?;
    let mut v = cfg.marketplaces;
    if cfg.default {
        v.push(default_market()?);
    }
    Ok(v)
}

fn src_dir(paths: &Paths, name: &str) -> PathBuf {
    paths.cache.join("teach").join("src").join(name)
}

fn git_err(e: String) -> anyhow::Error {
    coded(1, escape_controls(&e))
}

fn confirm(yes: bool, question: &str) -> Result<()> {
    if yes {
        return Ok(());
    }
    if std::io::stdin().is_terminal()
        && let Ok(tty) = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/tty")
    {
        let mut out = tty.try_clone()?;
        write!(out, "{question} [y/N] ")?;
        out.flush()?;
        let mut ans = String::new();
        BufReader::new(tty).read_line(&mut ans)?;
        if matches!(ans.trim(), "y" | "Y" | "yes") {
            return Ok(());
        }
        return Err(coded(1, "cancelled; nothing written"));
    }
    Err(coded(
        1,
        "needs a terminal or --yes to confirm; nothing written",
    ))
}

struct Checkout {
    dir: PathBuf,
    sha: String,
    index: Index,
}

fn read_index(dir: &Path) -> Result<Index> {
    let p = dir.join(INDEX_FILE);
    if fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(coded(1, format!("{}: symlink refused", p.display())));
    }
    let bytes = read_capped(&p).map_err(|_| {
        coded(
            1,
            format!("no {INDEX_FILE} in the marketplace (run `magic teach index` there)"),
        )
    })?;
    let text =
        String::from_utf8(bytes).map_err(|_| coded(1, format!("{INDEX_FILE}: not UTF-8")))?;
    parse_index(&text).map_err(|e| coded(1, e.to_string()))
}

/// Clone or refresh the marketplace checkout and read its index.
fn fetch(paths: &Paths, m: &Marketplace) -> Result<Checkout> {
    let dir = src_dir(paths, &m.name);
    if let Some(parent) = dir.parent() {
        fs::create_dir_all(parent)?;
    }
    let sha = git::sync(
        &dir,
        &m.url,
        m.git_ref.as_deref(),
        DEFAULT_TIMEOUT,
        allow_file(),
    )
    .map_err(git_err)?;
    let index = read_index(&dir)?;
    Ok(Checkout { dir, sha, index })
}

/// Bytes of a repo file: no symlink on the way, regular file, <= 1 MiB, sha256 = `want` (else exit 4).
fn read_repo_bytes(dir: &Path, rel: &str, want: &str) -> Result<Vec<u8>> {
    let mut p = dir.to_path_buf();
    for c in rel.split('/') {
        p.push(c);
        match fs::symlink_metadata(&p) {
            Ok(m) if m.file_type().is_symlink() => {
                return Err(coded(1, format!("{rel}: symlink refused")));
            }
            Ok(_) => {}
            Err(_) => return Err(coded(1, format!("{rel}: missing in the repo"))),
        }
    }
    if !p.is_file() {
        return Err(coded(1, format!("{rel}: not a regular file")));
    }
    let bytes = read_capped(&p).map_err(|e| coded(1, e.to_string()))?;
    let sha = sha256_hex(&bytes);
    if sha != want {
        return Err(coded(
            4,
            format!("{rel}: sha256 {sha} differs from the index ({want})"),
        ));
    }
    Ok(bytes)
}

/// A doc file of a checkout: sha256 = index entry (else exit 4), lint clean.
fn read_repo_doc(dir: &Path, d: &IndexDoc) -> Result<String> {
    let bytes = read_repo_bytes(dir, &d.path, &d.sha256)?;
    let text = String::from_utf8(bytes).map_err(|_| coded(1, format!("{}: not UTF-8", d.path)))?;
    let mut bad = false;
    for i in doc::lint(&text, &d.name) {
        if i.level == Level::Error {
            bad = true;
            eprintln!("{}: error: {}", d.path, escape_controls(&i.msg));
        }
    }
    if bad {
        return Err(coded(1, format!("{}: doc does not lint", d.path)));
    }
    let parsed = doc::parse(&text).map_err(|e| coded(1, format!("{}: {e}", d.path)))?;
    if parsed.kind != d.kind || parsed.summary != d.summary || parsed.doc_version != d.doc_version {
        return Err(coded(
            4,
            format!(
                "{}: kind/summary/doc_version differ from the index entry",
                d.path
            ),
        ));
    }
    Ok(text)
}

fn find<'a>(idx: &'a Index, tool: &str) -> Option<&'a IndexDoc> {
    idx.docs.iter().find(|d| d.name == tool)
}

fn find_overlay<'a>(idx: &'a Index, tool: &str) -> Option<&'a IndexOverlay> {
    idx.overlays.iter().find(|o| o.name == tool)
}

/// Shape check without a doc: var names, plain values, refs, lists, caps.
fn check_overlay_shape(text: &str) -> Result<()> {
    overlay::parse_shape(text).map(|_| ())
}

/// An overlay file of a checkout (sha256 = index entry, else exit 4), checked against `doc`.
fn read_repo_overlay(dir: &Path, o: &IndexOverlay, doc: &Doc) -> Result<String> {
    let bytes = read_repo_bytes(dir, &o.path, &o.sha256)?;
    let text = String::from_utf8(bytes).map_err(|_| coded(1, format!("{}: not UTF-8", o.path)))?;
    overlay::parse(&text, doc).map_err(|e| {
        coded(
            1,
            format!("{}: {}", o.path, escape_controls(&e.to_string())),
        )
    })?;
    Ok(text)
}

/// The doc an overlay-only install is checked against: what `resolve(tool)` would show.
fn doc_for_overlay(tool: &str, paths: &Paths) -> Result<Doc> {
    let Some(r) = store::resolve(tool, None, paths)? else {
        return Err(coded(
            3,
            format!(
                "no doc for {}: install the doc first (magic teach install {})",
                escape_controls(tool),
                escape_controls(tool)
            ),
        ));
    };
    doc::parse(&r.text).map_err(|e| coded(1, format!("{}: {e}", r.path.display())))
}

/// One file to write (doc or overlay) with its lock entry.
struct Part {
    is_overlay: bool,
    text: String,
    target: PathBuf,
    entry: LockEntry,
    /// File content equals the repo's.
    same_content: bool,
    /// Lock entry equals the new one.
    same_entry: bool,
}

impl Part {
    fn new(
        is_overlay: bool,
        target: PathBuf,
        text: String,
        entry: LockEntry,
        old: Option<&LockEntry>,
    ) -> Result<Part> {
        let same_content = read_opt(&target)?.as_deref() == Some(text.as_str())
            && old.is_some_and(|o| o.sha256 == entry.sha256);
        let same_entry = old == Some(&entry);
        Ok(Part {
            is_overlay,
            text,
            target,
            entry,
            same_content,
            same_entry,
        })
    }

    /// Write the file, then its lock entry at once: any crash point leaves file and lock matching.
    fn write(&self, lock: &mut super::index::Lock, key: &str, paths: &Paths) -> Result<()> {
        write_atomic(&self.target, self.text.as_bytes(), None)?;
        let map = if self.is_overlay {
            &mut lock.overlay
        } else {
            &mut lock.doc
        };
        map.insert(key.to_string(), self.entry.clone());
        write_lock(paths, lock)
    }
}

fn overlay_summary(tool: &str, market: &str, o: &IndexOverlay, url: &str, commit: &str) {
    eprintln!(
        "{tool}@{market} overlay\n  url    {url}\n  commit {commit}\n  sha256 {}",
        o.sha256
    );
}

// ---- marketplace add / list / remove ----

fn derive_name(url: &str) -> String {
    let last = url
        .trim_end_matches('/')
        .rsplit(['/', ':'])
        .next()
        .unwrap_or("");
    let last = last.strip_suffix(".git").unwrap_or(last);
    last.to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .take(40)
        .collect()
}

pub fn market_add(
    url: &str,
    name: Option<&str>,
    git_ref: Option<&str>,
    yes: bool,
    paths: &Paths,
) -> Result<()> {
    let url = normalize_url(url, allow_file()).map_err(|e| coded(1, e.to_string()))?;
    let name = name.map_or_else(|| derive_name(&url), str::to_string);
    check_market_name(&name).map_err(|e| coded(1, format!("{e} (use --name)")))?;
    if let Some(r) = git_ref {
        check_ref(r).map_err(|e| coded(1, e.to_string()))?;
    }
    let mut cfg = load_config(paths)?;
    if cfg.marketplaces.iter().any(|m| m.name == name) {
        return Err(coded(1, format!("marketplace `{name}` already exists")));
    }
    let m = Marketplace {
        name: name.clone(),
        url,
        git_ref: git_ref.map(str::to_string),
    };
    let co = match fetch(paths, &m) {
        Ok(c) => c,
        Err(e) => {
            let _ = fs::remove_dir_all(src_dir(paths, &name));
            return Err(e);
        }
    };
    eprintln!(
        "marketplace {name}\n  url    {}\n  commit {}\n  index  {} (owner {})\n  docs   {}",
        m.url,
        co.sha,
        escape_controls(&co.index.name),
        escape_controls(&co.index.owner),
        co.index.docs.len()
    );
    if let Err(e) = confirm(yes, &format!("Add marketplace {name}?")) {
        let _ = fs::remove_dir_all(src_dir(paths, &name));
        return Err(e);
    }
    cfg.marketplaces.push(m);
    write_atomic(
        &config_path(paths),
        config_to_string(&cfg)?.as_bytes(),
        None,
    )?;
    eprintln!("added marketplace {name}");
    Ok(())
}

pub fn market_list(paths: &Paths) -> Result<()> {
    for m in markets(paths)? {
        println!(
            "{}\t{}\t{}",
            m.name,
            m.url,
            m.git_ref.as_deref().unwrap_or("HEAD")
        );
    }
    Ok(())
}

pub fn market_remove(name: &str, paths: &Paths) -> Result<()> {
    let mut cfg = load_config(paths)?;
    if name == "default" {
        if !cfg.default {
            return Err(coded(1, "the default marketplace is already disabled"));
        }
        cfg.default = false;
    } else {
        let before = cfg.marketplaces.len();
        cfg.marketplaces.retain(|m| m.name != name);
        if cfg.marketplaces.len() == before {
            return Err(coded(
                1,
                format!("no marketplace `{}`", escape_controls(name)),
            ));
        }
    }
    write_atomic(
        &config_path(paths),
        config_to_string(&cfg)?.as_bytes(),
        None,
    )?;
    let _ = fs::remove_dir_all(src_dir(paths, name));
    eprintln!("removed marketplace {name}; installed docs stay (teach remove <tool>@{name})");
    Ok(())
}

// ---- install / update / remove ----

fn summary(tool: &str, market: &str, d: &IndexDoc, url: &str, commit: &str) {
    eprintln!(
        "{tool}@{market} ({}) doc {}: {}\n  url    {url}\n  commit {commit}\n  sha256 {}",
        d.kind.as_str(),
        d.doc_version,
        escape_controls(&d.summary),
        d.sha256
    );
}

/// Unified diff of the installed file against `new` text (empty when nothing is installed).
fn diff_against(installed: &Path, new: &str) -> Result<String> {
    if !installed.exists() {
        return Ok(String::new());
    }
    let tmp = tempfile::Builder::new().suffix(".toml").tempfile()?;
    fs::write(tmp.path(), new)?;
    git::diff_files(installed, tmp.path(), DEFAULT_TIMEOUT).map_err(git_err)
}

pub fn install(spec: &str, yes: bool, paths: &Paths) -> Result<()> {
    let spec = parse_spec(spec).map_err(|e| coded(2, e.to_string()))?;
    let all = markets(paths)?;
    let cands: Vec<&Marketplace> = match &spec.market {
        Some(n) => {
            let v: Vec<_> = all.iter().filter(|m| &m.name == n).collect();
            if v.is_empty() {
                return Err(coded(1, format!("no marketplace `{n}`")));
            }
            v
        }
        None => all.iter().collect(),
    };
    let mut pinned_in: Vec<&Marketplace> = Vec::new();
    let res = install_in(&spec, &cands, yes, paths, &mut pinned_in);
    // A pin leaves the cache detached at that commit: put it back on the ref.
    for m in pinned_in {
        let _ = fetch(paths, m);
    }
    res
}

fn install_in<'a>(
    spec: &super::index::Spec,
    cands: &[&'a Marketplace],
    yes: bool,
    paths: &Paths,
    pinned_in: &mut Vec<&'a Marketplace>,
) -> Result<()> {
    let explicit = spec.market.is_some();
    let mut found = None;
    let mut failed: Vec<String> = Vec::new();
    for &m in cands {
        let mut co = match fetch(paths, m) {
            Ok(c) => c,
            Err(e) if !explicit => {
                eprintln!("note: marketplace {}: {e}", m.name);
                failed.push(m.name.clone());
                continue;
            }
            Err(e) => return Err(e),
        };
        if let Some(sha) = &spec.sha {
            pinned_in.push(m);
            match git::pin(&co.dir, sha, DEFAULT_TIMEOUT, allow_file()) {
                Ok(h) => co.sha = h,
                Err(e) if !explicit => {
                    eprintln!("note: marketplace {}: {}", m.name, escape_controls(&e));
                    continue;
                }
                Err(e) => return Err(git_err(e)),
            }
            co.index = read_index(&co.dir)?;
        }
        let has_doc = find(&co.index, &spec.tool).is_some();
        if has_doc || (explicit && find_overlay(&co.index, &spec.tool).is_some()) {
            found = Some((m, co));
            break;
        }
    }
    if !explicit && !failed.is_empty() {
        return Err(coded(
            1,
            format!(
                "marketplace {} could not be fetched, so {} may exist there: use {}@<market>",
                failed.join(", "),
                escape_controls(&spec.tool),
                escape_controls(&spec.tool)
            ),
        ));
    }
    let Some((m, co)) = found else {
        if spec.sha.is_some() {
            return Err(coded(
                3,
                format!(
                    "{} is not in the index at that commit",
                    escape_controls(&spec.tool)
                ),
            ));
        }
        eprintln!(
            "no teach doc for {tool} in any marketplace",
            tool = escape_controls(&spec.tool)
        );
        return Err(coded(3, ""));
    };
    let d = find(&co.index, &spec.tool);
    let ov = find_overlay(&co.index, &spec.tool);
    if d.is_none() && ov.is_none() {
        return Err(coded(
            3,
            format!("{} is not in the index at that commit", spec.tool),
        ));
    }
    let lock = read_lock(paths)?;
    let key = lock_key(&spec.tool, &m.name);
    if ov.is_none() && lock.overlay.contains_key(&key) {
        eprintln!(
            "note: overlay {key} is no longer in the marketplace; the installed copy stays (magic teach remove {key} removes it)"
        );
    }
    let mk = |sha: &str| LockEntry {
        url: m.url.clone(),
        commit: co.sha.clone(),
        sha256: sha.to_string(),
        pinned: spec.sha.is_some(),
    };
    let mut parts: Vec<Part> = Vec::new();
    let mut new_doc: Option<Doc> = None;
    if let Some(d) = d {
        let text = read_repo_doc(&co.dir, d)?;
        new_doc = Some(doc::parse(&text).map_err(|e| coded(1, format!("{}: {e}", d.path)))?);
        let target = installed_path(paths, &m.name, &spec.tool);
        parts.push(Part::new(
            false,
            target,
            text,
            mk(&d.sha256),
            lock.doc.get(&key),
        )?);
    }
    if let Some(o) = ov {
        let doc = match new_doc {
            Some(d) => d,
            None => doc_for_overlay(&spec.tool, paths)?,
        };
        let text = read_repo_overlay(&co.dir, o, &doc)?;
        let target = installed_overlay_path(paths, &m.name, &spec.tool);
        parts.push(Part::new(
            true,
            target,
            text,
            mk(&o.sha256),
            lock.overlay.get(&key),
        )?);
    }
    if parts.iter().all(|p| p.same_content && p.same_entry) {
        eprintln!("{key} is already installed at {}", co.sha);
        return Ok(());
    }
    for p in &parts {
        if p.is_overlay {
            if let Some(o) = ov {
                overlay_summary(&spec.tool, &m.name, o, &m.url, &co.sha);
            }
        } else if let Some(d) = d {
            summary(&spec.tool, &m.name, d, &m.url, &co.sha);
        }
        let diff = diff_against(&p.target, &p.text)?;
        if !diff.is_empty() {
            eprint!("{}", escape_controls(&diff));
        }
    }
    confirm(yes, &format!("Install {key}?"))?;
    let mut lock = lock;
    for p in &parts {
        p.write(&mut lock, &key, paths)?;
    }
    eprintln!("installed {key}");
    Ok(())
}

pub fn update(tool: Option<&str>, yes: bool, paths: &Paths) -> Result<()> {
    let mut lock = read_lock(paths)?;
    let mut by_market: BTreeMap<String, std::collections::BTreeSet<String>> = BTreeMap::new();
    for k in lock.doc.keys().chain(lock.overlay.keys()) {
        if let Some((t, m)) = k.split_once('@')
            && tool.is_none_or(|w| w == t)
        {
            by_market
                .entry(m.to_string())
                .or_default()
                .insert(t.to_string());
        }
    }
    if by_market.is_empty() {
        return match tool {
            Some(t) => Err(coded(3, format!("{} is not installed", escape_controls(t)))),
            None => {
                eprintln!("nothing installed");
                Ok(())
            }
        };
    }
    let all = markets(paths)?;
    for (mname, tools) in by_market {
        let Some(m) = all.iter().find(|m| m.name == mname) else {
            eprintln!(
                "note: marketplace {mname} is not configured; skipping {}",
                tools.into_iter().collect::<Vec<_>>().join(", ")
            );
            continue;
        };
        let co = fetch(paths, m)?;
        for t in tools {
            update_one(&t, m, &co, &mut lock, yes, paths)?;
        }
    }
    Ok(())
}

fn update_one(
    t: &str,
    m: &Marketplace,
    co: &Checkout,
    lock: &mut super::index::Lock,
    yes: bool,
    paths: &Paths,
) -> Result<()> {
    let mname = &m.name;
    let key = lock_key(t, mname);
    let fresh = |sha: &str| LockEntry {
        url: m.url.clone(),
        commit: co.sha.clone(),
        sha256: sha.to_string(),
        pinned: false,
    };
    let mut parts: Vec<Part> = Vec::new();
    let mut new_doc: Option<Doc> = None;
    let mut shown: Option<(&IndexDoc, bool)> = None;
    let mut shown_ov: Option<&IndexOverlay> = None;
    if let Some(entry) = lock.doc.get(&key).cloned() {
        if entry.pinned {
            eprintln!("note: {key} is pinned at {}; skipped", entry.commit);
        } else if let Some(d) = find(&co.index, t) {
            let text = read_repo_doc(&co.dir, d)?;
            new_doc = Some(doc::parse(&text).map_err(|e| coded(1, format!("{}: {e}", d.path)))?);
            let target = installed_path(paths, mname, t);
            let p = Part::new(false, target, text, fresh(&d.sha256), Some(&entry))?;
            shown = Some((d, p.same_content));
            parts.push(p);
        } else {
            eprintln!("note: {key} is no longer in the marketplace; skipped");
        }
    }
    if let Some(entry) = lock.overlay.get(&key).cloned() {
        if entry.pinned {
            eprintln!("note: overlay {key} is pinned at {}; skipped", entry.commit);
        } else if let Some(o) = find_overlay(&co.index, t) {
            let doc = match new_doc.take() {
                Some(d) => Some(d),
                None => match doc_for_overlay(t, paths) {
                    Ok(d) => Some(d),
                    Err(e)
                        if e.downcast_ref::<super::Coded>()
                            .is_some_and(|c| c.code == 3) =>
                    {
                        None
                    }
                    Err(e) => return Err(e),
                },
            };
            match doc {
                Some(doc) => {
                    let text = read_repo_overlay(&co.dir, o, &doc)?;
                    let target = installed_overlay_path(paths, mname, t);
                    let p = Part::new(true, target, text, fresh(&o.sha256), Some(&entry))?;
                    shown_ov = Some(o);
                    parts.push(p);
                }
                None => eprintln!("note: overlay {key}: no doc to check it against; skipped"),
            }
        } else {
            eprintln!("note: overlay {key} is no longer in the marketplace; skipped");
        }
    }
    // Refresh lock-only differences (new commit, same content) without asking.
    let mut dirty = false;
    for p in parts.iter().filter(|p| p.same_content && !p.same_entry) {
        let map = if p.is_overlay {
            &mut lock.overlay
        } else {
            &mut lock.doc
        };
        map.insert(key.clone(), p.entry.clone());
        dirty = true;
    }
    if dirty {
        write_lock(paths, lock)?;
    }
    let changed: Vec<&Part> = parts.iter().filter(|p| !p.same_content).collect();
    if changed.is_empty() {
        if !parts.is_empty() {
            eprintln!("{key} is up to date");
        }
        return Ok(());
    }
    for p in &changed {
        if p.is_overlay {
            if let Some(o) = shown_ov {
                overlay_summary(t, mname, o, &m.url, &co.sha);
            }
        } else if let Some((d, _)) = shown {
            summary(t, mname, d, &m.url, &co.sha);
        }
        let diff = diff_against(&p.target, &p.text)?;
        eprint!("{}", escape_controls(&diff));
    }
    confirm(yes, &format!("Update {key}?"))?;
    for p in changed {
        p.write(lock, &key, paths)?;
    }
    eprintln!("updated {key}");
    Ok(())
}

pub fn remove(spec: &str, paths: &Paths) -> Result<()> {
    let spec = parse_spec(spec).map_err(|e| coded(2, e.to_string()))?;
    if spec.sha.is_some() {
        return Err(coded(2, "remove takes <tool>[@market] without #<sha>"));
    }
    let installed = installed_markets(paths, &spec.tool)?;
    let market = match &spec.market {
        Some(m) if installed.contains(m) => m.clone(),
        Some(_) => String::new(),
        None => match installed.as_slice() {
            [one] => one.clone(),
            [] => String::new(),
            _ => {
                return Err(coded(
                    1,
                    format!(
                        "{} is installed from {}: use {}@<market>",
                        spec.tool,
                        installed.join(", "),
                        spec.tool
                    ),
                ));
            }
        },
    };
    if market.is_empty() {
        return Err(coded(
            3,
            format!("{} is not installed", escape_controls(&spec.tool)),
        ));
    }
    let mut lock = read_lock(paths)?;
    let key = lock_key(&spec.tool, &market);
    lock.doc.remove(&key);
    lock.overlay.remove(&key);
    write_lock(paths, &lock)?;
    let _ = fs::remove_file(installed_path(paths, &market, &spec.tool));
    let _ = fs::remove_file(installed_overlay_path(paths, &market, &spec.tool));
    eprintln!("removed {}@{market}", spec.tool);
    Ok(())
}

// ---- search ----

pub fn search(q: &str, paths: &Paths) -> Result<()> {
    let q = q.to_lowercase();
    for m in markets(paths)? {
        let cached = src_dir(paths, &m.name);
        let idx = match read_index(&cached)
            .ok()
            .filter(|_| cached.join(INDEX_FILE).exists())
        {
            Some(i) => i,
            None => match fetch(paths, &m) {
                Ok(c) => c.index,
                Err(e) => {
                    eprintln!("note: marketplace {}: {e}", m.name);
                    continue;
                }
            },
        };
        for d in &idx.docs {
            if d.name.to_lowercase().contains(&q) || d.summary.to_lowercase().contains(&q) {
                println!(
                    "{}@{}\t{}\t{}",
                    d.name,
                    m.name,
                    d.kind.as_str(),
                    escape_controls(&d.summary)
                );
            }
        }
    }
    Ok(())
}

// ---- index ----

fn collect_docs(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for d in [dir.to_path_buf(), dir.join("docs")] {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let is_file = fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_file());
            let name = e.file_name().to_string_lossy().into_owned();
            if is_file && name.ends_with(".toml") && name != INDEX_FILE {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// `overlays/*.toml` (regular files only), checked against the doc of the same repo if indexed.
fn collect_overlays(dir: &Path, docs: &[Doc], bad: &mut bool) -> Vec<IndexOverlay> {
    let mut files: Vec<PathBuf> = Vec::new();
    let odir = dir.join("overlays");
    let odir_link = fs::symlink_metadata(&odir).is_ok_and(|m| m.file_type().is_symlink());
    if odir_link {
        eprintln!("overlays: error: symlink refused");
        *bad = true;
    } else if let Ok(rd) = fs::read_dir(&odir) {
        for e in rd.flatten() {
            let p = e.path();
            let is_file = fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_file());
            if is_file && e.file_name().to_string_lossy().ends_with(".toml") {
                files.push(p);
            }
        }
    }
    files.sort();
    if files.len() > super::index::MAX_DOCS {
        eprintln!(
            "overlays: error: more than {} overlays",
            super::index::MAX_DOCS
        );
        *bad = true;
        return Vec::new();
    }
    let mut out = Vec::new();
    for f in files {
        let raw_rel = f
            .strip_prefix(dir)
            .unwrap_or(&f)
            .to_string_lossy()
            .into_owned();
        let rel = escape_controls(&raw_rel);
        let stem = f
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let fail = |msg: String, bad: &mut bool| {
            eprintln!("{rel}: error: {}", escape_controls(&msg));
            *bad = true;
        };
        if !doc::valid_doc_name(&stem) {
            fail(format!("`{stem}` is not a valid tool name"), bad);
            continue;
        }
        let bytes = match read_capped(&f) {
            Ok(b) => b,
            Err(e) => {
                fail(e.to_string(), bad);
                continue;
            }
        };
        let Ok(text) = String::from_utf8(bytes.clone()) else {
            fail("not UTF-8".into(), bad);
            continue;
        };
        let checked = match docs.iter().find(|d| d.name == stem) {
            Some(d) => overlay::parse(&text, d).map(|(_, issues)| {
                for i in issues {
                    eprintln!("{rel}: warning: {}", escape_controls(&i.msg));
                }
            }),
            None => text
                .parse::<toml::Table>()
                .map(|_| ())
                .map_err(|_| anyhow::anyhow!("invalid TOML"))
                .and_then(|()| check_overlay_shape(&text)),
        };
        if let Err(e) = checked {
            fail(e.to_string(), bad);
            continue;
        }
        out.push(IndexOverlay {
            name: stem,
            path: raw_rel,
            sha256: sha256_hex(&bytes),
        });
    }
    out
}

pub fn write_index(dir: Option<&Path>) -> Result<()> {
    let dir = match dir {
        Some(d) => d.to_path_buf(),
        None => std::env::current_dir()?,
    };
    let files = collect_docs(&dir);
    let mut docs: Vec<IndexDoc> = Vec::new();
    let mut parsed_docs: Vec<Doc> = Vec::new();
    let mut bad = false;
    for f in &files {
        let rel = f
            .strip_prefix(&dir)
            .unwrap_or(f)
            .to_string_lossy()
            .into_owned();
        let stem = f
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let bytes = match read_capped(f) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("{rel}: error: {e}");
                bad = true;
                continue;
            }
        };
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let issues = doc::lint(&text, &stem);
        let mut file_bad = false;
        for i in &issues {
            match i.level {
                Level::Error => {
                    file_bad = true;
                    eprintln!("{rel}: error: {}", i.msg);
                }
                Level::Warning => eprintln!("{rel}: warning: {}", i.msg),
            }
        }
        bad |= file_bad;
        if file_bad {
            continue;
        }
        let d = doc::parse(&text)?;
        if docs.iter().any(|x| x.name == d.name) {
            eprintln!("{rel}: error: duplicate doc name `{}`", d.name);
            bad = true;
            continue;
        }
        parsed_docs.push(d.clone());
        docs.push(IndexDoc {
            name: d.name,
            path: rel,
            kind: d.kind,
            summary: d.summary,
            doc_version: d.doc_version,
            sha256: sha256_hex(&bytes),
        });
    }
    let overlays = collect_overlays(&dir, &parsed_docs, &mut bad);
    if bad {
        return Err(coded(1, "index not written: fix the docs above"));
    }
    docs.sort_by(|a, b| a.name.cmp(&b.name));
    let path = dir.join(INDEX_FILE);
    let (name, owner) = match read_opt(&path)?.and_then(|t| parse_index(&t).ok()) {
        Some(old) => (old.name, old.owner),
        None => {
            let base = dir
                .canonicalize()
                .ok()
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .map(|n| derive_name(&n))
                .filter(|n| doc_name_ok(n))
                .unwrap_or_else(|| "docs".into());
            (base, "unknown".to_string())
        }
    };
    let mut idx = Index::new(&name, &owner, docs);
    idx.overlays = overlays;
    write_atomic(&path, index_to_string(&idx)?.as_bytes(), None)?;
    println!("{}", path.display());
    Ok(())
}

fn doc_name_ok(n: &str) -> bool {
    doc::valid_doc_name(n)
}
