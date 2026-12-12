//! Wiki (`kh wiki`): pages of `.kh/wiki`, wikilinks and backlinks. Owner: C2.

use std::collections::{BTreeMap, HashMap};

use serde_json::{Value, json};

use super::Ctx;
use super::kb::read_text;
use crate::error::KhError;
use crate::formats::kb::KbDir;
use crate::formats::wiki_links::{
    find_backlinks, parse_frontmatter, resolve_wikilink, wikilink_targets,
};

/// Every wiki page: path -> content, and the frontmatter titles, plus every path of the tree.
struct Wiki {
    contents: BTreeMap<String, String>,
    titles: HashMap<String, String>,
    paths: Vec<String>,
}

fn load(cx: &Ctx) -> Result<Wiki, KhError> {
    let tree = cx.store.tree()?;
    let mut contents = BTreeMap::new();
    let mut titles = HashMap::new();
    for e in tree.iter().filter(|e| KbDir::Wiki.holds(&e.path)) {
        if let Some(text) = read_text(cx.store, &e.path)? {
            if let Some(t) = parse_frontmatter(&text).title {
                titles.insert(e.path.clone(), t);
            }
            contents.insert(e.path.clone(), text);
        }
    }
    Ok(Wiki {
        contents,
        titles,
        paths: tree.into_iter().map(|e| e.path).collect(),
    })
}

fn page(w: &Wiki, name: &str) -> Result<String, KhError> {
    resolve_wikilink(name, &w.paths, &w.titles, "")
        .ok_or_else(|| KhError::NotFound(format!("no wiki page {name:?}")))
}

fn file_stem(path: &str) -> String {
    let base = path.rsplit('/').next().unwrap_or(path);
    base.strip_suffix(".md").unwrap_or(base).to_string()
}

/// `kh wiki list [--tag] [--type]`.
pub fn list(cx: &Ctx, tag: Option<&str>, kind: Option<&str>) -> Result<Vec<Value>, KhError> {
    let w = load(cx)?;
    Ok(w.contents
        .iter()
        .filter_map(|(path, text)| {
            let meta = parse_frontmatter(text);
            if tag.is_some_and(|t| !meta.tags.iter().any(|x| x.eq_ignore_ascii_case(t))) {
                return None;
            }
            if kind.is_some_and(|k| {
                meta.kind
                    .as_deref()
                    .is_none_or(|x| !x.eq_ignore_ascii_case(k))
            }) {
                return None;
            }
            Some(json!({
                "kind": "wiki",
                "path": path,
                "id": file_stem(path),
                "title": meta.title.unwrap_or_else(|| file_stem(path)),
                "type": meta.kind,
                "tags": meta.tags,
            }))
        })
        .collect())
}

/// `kh wiki show <page>`: path and content (page = title, filename or path).
pub fn show(cx: &Ctx, name: &str) -> Result<(String, String), KhError> {
    let w = load(cx)?;
    let path = page(&w, name)?;
    let text = match w.contents.get(&path) {
        Some(t) => t.clone(),
        None => {
            read_text(cx.store, &path)?.ok_or_else(|| KhError::NotFound(format!("{path}: gone")))?
        }
    };
    Ok((path, text))
}

/// `kh wiki links <page>`: the targets the page links to, each resolved or `null`.
pub fn links(cx: &Ctx, name: &str) -> Result<Vec<Value>, KhError> {
    let w = load(cx)?;
    let path = page(&w, name)?;
    let text = match w.contents.get(&path) {
        Some(t) => t.clone(),
        None => read_text(cx.store, &path)?.unwrap_or_default(),
    };
    Ok(wikilink_targets(&text)
        .into_iter()
        .map(|t| {
            let to = resolve_wikilink(&t, &w.paths, &w.titles, &path);
            json!({"kind": "wiki.link", "from": path, "target": t, "path": to})
        })
        .collect())
}

/// `kh wiki backlinks <page>`: the wiki pages whose links resolve to the page.
pub fn backlinks(cx: &Ctx, name: &str) -> Result<Vec<Value>, KhError> {
    let w = load(cx)?;
    let path = page(&w, name)?;
    Ok(find_backlinks(&path, &w.contents, &w.paths, &w.titles)
        .into_iter()
        .map(|from| {
            json!({
                "kind": "wiki.backlink",
                "path": from,
                "to": path,
                "title": w.titles.get(&from).cloned().unwrap_or_else(|| file_stem(&from)),
            })
        })
        .collect())
}

/// `kh wiki resolve <target> [--from]`.
pub fn resolve(cx: &Ctx, target: &str, from: &str) -> Result<Value, KhError> {
    let w = load(cx)?;
    match resolve_wikilink(target, &w.paths, &w.titles, from) {
        Some(path) => Ok(json!({"kind": "wiki.resolve", "target": target, "path": path})),
        None => Err(KhError::NotFound(format!("{target:?} resolves to no page"))),
    }
}
