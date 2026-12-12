//! Files (kh plan 5.1): list, cat, new, put, mv, mvdir, rm. Owner: C1.
//!
//! Frozen guard as the console's `touchesFrozen`: issued invoices/offers and their pdf/xml/sha256
//! never change (exit 6). Moves and deletes also fix the dashboard config (`entries`,
//! `files.recentlyOpened|quickNotes|opened|selected`) in the same commit.

use serde_json::Value;

use super::{Ctx, Outcome};
use crate::error::KhError;
use crate::formats::business::paths::{ArtifactDoc, BusinessPath, classify_business_path};
use crate::formats::dashboard::{dashboard_config_path, retarget_tiles};
use crate::formats::kinds;
use crate::formats::merge::merge_for_path;
use crate::store::{Base, Change, Entry, File, Store};

pub const FROZEN_MESSAGE: &str =
    "issued documents never change; issue a credit note from the client page";

/// Issued yaml and issued invoice / offer artifacts; contract PDFs stay editable.
pub fn is_frozen(path: &str) -> bool {
    match classify_business_path(path) {
        BusinessPath::Issued { .. } => true,
        BusinessPath::Artifact { doc, .. } => doc != ArtifactDoc::Contract,
        _ => false,
    }
}

/// The path itself, or a folder with a frozen file inside.
pub fn touches_frozen(path: &str, tree: &[Entry]) -> bool {
    if is_frozen(path) {
        return true;
    }
    let prefix = format!("{}/", path.trim_end_matches('/'));
    tree.iter()
        .any(|e| e.path.starts_with(&prefix) && is_frozen(&e.path))
}

fn guard(path: &str, tree: &[Entry]) -> Result<(), KhError> {
    if touches_frozen(path, tree) {
        Err(KhError::Invalid(format!("{path}: {FROZEN_MESSAGE}")))
    } else {
        Ok(())
    }
}

/// `.kh`, or the legacy `.lifeos` when that is what the repository has.
pub fn app_folder(tree: &[Entry]) -> &'static str {
    if tree.iter().any(|e| e.path.starts_with(".kh/")) {
        ".kh"
    } else if tree.iter().any(|e| e.path.starts_with(".lifeos/")) {
        ".lifeos"
    } else {
        ".kh"
    }
}

pub fn config_path(tree: &[Entry]) -> String {
    let paths: Vec<String> = tree.iter().map(|e| e.path.clone()).collect();
    dashboard_config_path(&paths)
}

/// The console reads legacy `.lifeos/` paths as `.kh/`.
fn kh_path(p: &str) -> String {
    match p.strip_prefix(".lifeos/") {
        Some(r) => format!(".kh/{r}"),
        None => p.to_string(),
    }
}

fn same(a: &str, b: &str) -> bool {
    kh_path(a) == kh_path(b)
}

/// Rewrites the paths in the dashboard config's `files.*` lists: `map(path)` = new path, or
/// `None` to drop the reference. `None` when nothing changes or the text is not a JSON object.
fn retarget_file_lists(text: &str, map: &dyn Fn(&str) -> Option<Option<String>>) -> Option<String> {
    let before: Value = serde_json::from_str(text).ok()?;
    let mut v = before.clone();
    let root = v.as_object_mut()?;
    let fix = |p: &str| match map(p) {
        None => Some(p.to_string()),
        Some(r) => r,
    };
    if let Some(Value::Object(files)) = root.get_mut("files") {
        for key in ["recentlyOpened", "quickNotes", "opened"] {
            if let Some(Value::Array(list)) = files.get_mut(key) {
                *list = list
                    .iter()
                    .filter_map(|p| match p.as_str() {
                        Some(p) => fix(p).map(Value::String),
                        None => Some(p.clone()),
                    })
                    .collect();
            }
        }
        if let Some(sel) = files
            .get("selected")
            .and_then(Value::as_str)
            .map(String::from)
        {
            match fix(&sel) {
                Some(np) => {
                    files.insert("selected".into(), Value::String(np));
                }
                None => {
                    files.remove("selected");
                }
            }
        }
    }
    (v != before).then(|| serde_json::to_string_pretty(&v).unwrap_or_default())
}

/// Fixes the dashboard config for a rename (`to` = new path) or delete (`None`) of `from`
/// (a file, or a folder: everything below it): tiles through `dashboard::retarget_tiles`, the
/// `files.*` lists through `map`. `None` when nothing changes or the file is not a JSON object
/// (never overwritten).
pub fn retarget_config(
    old: Option<&File>,
    from: &str,
    to: Option<&str>,
    map: &dyn Fn(&str) -> Option<Option<String>>,
) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(&old?.bytes).ok()?;
    serde_json::from_str::<Value>(text).ok()?.as_object()?;
    let tiles = retarget_tiles(text, from, to);
    let cur = tiles.as_deref().unwrap_or(text);
    let lists = retarget_file_lists(cur, map);
    lists.or(tiles).map(String::into_bytes)
}

fn clean(path: &str) -> &str {
    path.trim_end_matches('/')
}

fn exists(tree: &[Entry], path: &str) -> bool {
    let dir = format!("{path}/");
    tree.iter()
        .any(|e| e.path == path || e.path.starts_with(&dir))
}

/// Files under `prefix` (plain string prefix), of `kind` when given; `(entry, kind)`.
pub fn list(
    store: &dyn Store,
    prefix: &str,
    kind: Option<&str>,
) -> Result<Vec<(Entry, &'static str)>, KhError> {
    Ok(store
        .tree()?
        .into_iter()
        .filter(|e| e.path.starts_with(prefix))
        .map(|e| {
            let k = kinds::kind_of(&e.path);
            (e, k)
        })
        .filter(|(_, k)| kind.is_none_or(|w| w == *k))
        .collect())
}

pub fn cat(store: &dyn Store, path: &str) -> Result<File, KhError> {
    store
        .read(path)?
        .ok_or_else(|| KhError::NotFound(format!("{path}: no such file")))
}

/// `kh file new`: the kind's empty template; never overwrites. `kind` (an id of
/// [`kinds::KINDS`]) appends its suffix when the path lacks it; else the path's own suffix decides.
pub fn new_file(cx: &Ctx, path: &str, kind: Option<&str>) -> Result<Outcome, KhError> {
    let (path, id) = match kind {
        Some(id) => {
            let k = kinds::kind(id).ok_or_else(|| {
                let all: Vec<_> = kinds::KINDS.iter().map(|k| k.id).collect();
                KhError::Usage(format!("unknown kind {id:?}: {}", all.join(", ")))
            })?;
            (kinds::with_suffix(path, k), k.id)
        }
        None => (path.to_string(), kinds::kind_of(path)),
    };
    if is_frozen(&path) {
        return Err(KhError::Invalid(format!("{path}: {FROZEN_MESSAGE}")));
    }
    let body = kinds::template(id).unwrap_or_default();
    let c = cx
        .store
        .commit(
            &[Change::put(&path, body, Base::Absent)],
            &cx.message(format!("kh: file new {path}")),
        )
        .map_err(|e| match e {
            KhError::Conflict(_) => KhError::Conflict(format!("{path} already exists")),
            e => e,
        })?;
    Ok(Outcome::new("file.new")
        .committed(&c)
        .path(path)
        .with("kind", id))
}

/// `kh file put`: whole-file write. With `base` (a sha from `cat`) a changed file is a conflict
/// (exit 4); without it the current content is replaced.
pub fn put(cx: &Ctx, path: &str, bytes: Vec<u8>, base: Option<&str>) -> Result<Outcome, KhError> {
    if is_frozen(path) {
        return Err(KhError::Invalid(format!("{path}: {FROZEN_MESSAGE}")));
    }
    let message = cx.message(format!("kh: file put {path}"));
    let size = bytes.len();
    let c = match base {
        Some(sha) => cx.store.commit(
            &[Change::put(path, bytes, Base::Sha(sha.to_string()))],
            &message,
        )?,
        None => cx.store.edit(path, &message, &|_| Ok(bytes.clone()))?,
    };
    Ok(Outcome::new("file.put")
        .committed(&c)
        .path(path)
        .with("size", size))
}

/// Adds `lines` to the top or the bottom of a text file, a blank line away from what is there
/// (the palette's note widgets); a missing file is created.
pub fn append_lines(cx: &Ctx, path: &str, lines: &str, at_top: bool) -> Result<Outcome, KhError> {
    if is_frozen(path) {
        return Err(KhError::Invalid(format!("{path}: {FROZEN_MESSAGE}")));
    }
    let message = cx.message(format!("kh: file append {path}"));
    let c = cx.store.edit(path, &message, &|old| {
        let old = std::str::from_utf8(old.unwrap_or_default())
            .map_err(|_| KhError::Invalid(format!("{path} is not UTF-8 text")))?;
        Ok(crate::gh::paths::with_lines(old, lines, at_top).into_bytes())
    })?;
    Ok(Outcome::new("file.append").committed(&c).path(path))
}

/// Whether `path` is an `.enc` file (the body is ciphertext).
pub fn is_enc(path: &str) -> bool {
    path.to_lowercase().ends_with(".enc")
}

fn enc_err(e: crate::formats::enc::EncError) -> KhError {
    match e {
        crate::formats::enc::EncError::Wrong => KhError::Auth(e.to_string()),
        crate::formats::enc::EncError::Format(_) => KhError::Invalid(e.to_string()),
    }
}

/// An `.enc` file's text. Wrong passphrase = auth error (exit 3).
pub fn decrypt_file(bytes: &[u8], pass: &str) -> Result<String, KhError> {
    let body = std::str::from_utf8(bytes)
        .map_err(|_| KhError::Invalid("not an .enc file (not UTF-8)".into()))?;
    crate::formats::enc::decrypt(body.trim(), pass).map_err(enc_err)
}

/// `kh file put --base`: three-way merge of `local` (what the caller edited) with the stored
/// file, `base` being the version `local` was edited from. A stored file equal to `base` is
/// replaced; otherwise the structural merger for its suffix (else a line merge) combines both,
/// and a clash is a conflict (exit 4). Re-applied on a concurrent write. With `pass` (an `.enc`
/// path) all three sides are plaintext and the result is encrypted again.
pub fn put_merged(
    cx: &Ctx,
    path: &str,
    local: Vec<u8>,
    base: Vec<u8>,
    pass: Option<&str>,
) -> Result<Outcome, KhError> {
    if is_frozen(path) {
        return Err(KhError::Invalid(format!("{path}: {FROZEN_MESSAGE}")));
    }
    let utf8 = |b: &[u8]| {
        std::str::from_utf8(b)
            .map(String::from)
            .map_err(|_| KhError::Invalid("merging needs UTF-8 text".into()))
    };
    let (local, base) = (utf8(&local)?, utf8(&base)?);
    let merged = std::cell::Cell::new(false);
    let seal = |text: &str| match pass {
        Some(p) => crate::formats::enc::encrypt(text, p).into_bytes(),
        None => text.as_bytes().to_vec(),
    };
    let message = cx.message(format!("kh: file put {path}"));
    let c = cx.store.edit(path, &message, &|old| {
        merged.set(false);
        let Some(old) = old else {
            return Ok(seal(&local));
        };
        let remote = match pass {
            Some(p) => decrypt_file(old, p)?,
            None => utf8(old)?,
        };
        if remote == base || remote == local {
            return Ok(if remote == local {
                old.to_vec()
            } else {
                seal(&local)
            });
        }
        merged.set(true);
        merge_for_path(path, &base, &local, &remote)
            .map(|t| seal(&t))
            .ok_or_else(|| KhError::Conflict(format!("{path}: changes clash with the stored file")))
    })?;
    Ok(Outcome::new("file.put")
        .committed(&c)
        .path(path)
        .with("merged", merged.get()))
}

/// A move must not turn plaintext into an `.enc` name or the other way round.
fn enc_same(from: &str, to: &str) -> Result<(), KhError> {
    if is_enc(from) != is_enc(to) {
        return Err(KhError::Usage(format!(
            "{from} -> {to}: moving between .enc and plain names would break the encryption"
        )));
    }
    Ok(())
}

/// `kh file mv`: one commit with the delete, the new file and the dashboard fix-up.
pub fn mv(cx: &Ctx, from: &str, to: &str) -> Result<Outcome, KhError> {
    let (from, to) = (clean(from), clean(to));
    if from.is_empty() || to.is_empty() || from == to {
        return Err(KhError::Usage("mv needs two different paths".into()));
    }
    enc_same(from, to)?;
    let tree = cx.store.tree()?;
    if !tree.iter().any(|e| e.path == from) {
        return Err(KhError::NotFound(format!("{from}: no such file")));
    }
    guard(from, &tree)?;
    guard(to, &tree)?;
    if exists(&tree, to) {
        return Err(KhError::Conflict(format!("{to} already exists")));
    }
    let cfg = config_path(&tree);
    let c = cx.store.edit_many(
        &[from, &cfg],
        &cx.message(format!("kh: file mv {from} {to}")),
        &|files| {
            let src = files[0]
                .as_ref()
                .ok_or_else(|| KhError::NotFound(format!("{from}: no such file")))?;
            let mut out = vec![
                (from.to_string(), None),
                (to.to_string(), Some(src.bytes.clone())),
            ];
            let map = |p: &str| same(p, from).then(|| Some(to.to_string()));
            if let Some(new) = retarget_config(files[1].as_ref(), from, Some(to), &map) {
                out.push((cfg.clone(), Some(new)));
            }
            Ok(out)
        },
    )?;
    Ok(Outcome::new("file.mv")
        .committed(&c)
        .path(to)
        .with("from", from))
}

/// `kh file mvdir`: every file under `from/` to `to/`, one commit.
pub fn mvdir(cx: &Ctx, from: &str, to: &str) -> Result<Outcome, KhError> {
    let (from, to) = (clean(from), clean(to));
    if from.is_empty() || to.is_empty() || from == to {
        return Err(KhError::Usage("mvdir needs two different folders".into()));
    }
    if to.starts_with(&format!("{from}/")) {
        return Err(KhError::Usage(format!("{to} is inside {from}")));
    }
    let tree = cx.store.tree()?;
    let prefix = format!("{from}/");
    let sources: Vec<String> = tree
        .iter()
        .filter(|e| e.path.starts_with(&prefix))
        .map(|e| e.path.clone())
        .collect();
    if sources.is_empty() {
        return Err(KhError::NotFound(format!("{from}: no such folder")));
    }
    guard(from, &tree)?;
    guard(to, &tree)?;
    let target = |p: &str| format!("{to}/{}", &p[prefix.len()..]);
    for s in &sources {
        let t = target(s);
        enc_same(s, &t)?;
        if guard(&t, &tree).is_err() {
            return Err(KhError::Invalid(format!("{t}: {FROZEN_MESSAGE}")));
        }
        if exists(&tree, &t) {
            return Err(KhError::Conflict(format!("{t} already exists")));
        }
    }
    let cfg = config_path(&tree);
    let mut paths: Vec<&str> = sources.iter().map(String::as_str).collect();
    paths.push(&cfg);
    let c = cx.store.edit_many(
        &paths,
        &cx.message(format!("kh: file mvdir {from} {to}")),
        &|files| {
            let mut out = Vec::new();
            for (s, f) in sources.iter().zip(files) {
                let f = f
                    .as_ref()
                    .ok_or_else(|| KhError::Conflict(format!("{s} changed since it was listed")))?;
                out.push((s.clone(), None));
                out.push((target(s), Some(f.bytes.clone())));
            }
            let map = |p: &str| {
                kh_path(p)
                    .strip_prefix(&prefix)
                    .map(|rest| Some(format!("{to}/{rest}")))
            };
            if let Some(new) = retarget_config(files[sources.len()].as_ref(), from, Some(to), &map)
            {
                out.push((cfg.clone(), Some(new)));
            }
            Ok(out)
        },
    )?;
    Ok(Outcome::new("file.mvdir")
        .committed(&c)
        .path(to)
        .with("from", from)
        .with("files", sources.len()))
}

/// `kh file rm`: the file and its dashboard references, one commit. The caller confirms.
pub fn rm(cx: &Ctx, path: &str) -> Result<Outcome, KhError> {
    let path = clean(path);
    let tree = cx.store.tree()?;
    if !tree.iter().any(|e| e.path == path) {
        return Err(KhError::NotFound(format!("{path}: no such file")));
    }
    guard(path, &tree)?;
    let cfg = config_path(&tree);
    let c = cx.store.edit_many(
        &[path, &cfg],
        &cx.message(format!("kh: file rm {path}")),
        &|files| {
            if files[0].is_none() {
                return Err(KhError::NotFound(format!("{path}: no such file")));
            }
            let mut out = vec![(path.to_string(), None)];
            let map = |p: &str| same(p, path).then_some(None);
            if let Some(new) = retarget_config(files[1].as_ref(), path, None, &map) {
                out.push((cfg.clone(), Some(new)));
            }
            Ok(out)
        },
    )?;
    Ok(Outcome::new("file.rm").committed(&c).path(path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::mem::MemStore;

    fn cx(s: &MemStore) -> Ctx<'_> {
        Ctx::new(s, "2026-03-04T10:00:00+00:00[UTC]".parse().unwrap())
    }

    #[test]
    fn put_merged_merges_structurally_and_by_lines_and_conflicts() {
        let s = MemStore::with(&[("n.md", "a\nb\nc\n")]);
        // remote changed line 3 meanwhile; local edited line 1 from the old base
        s.commit(&[Change::put("n.md", "a\nb\nC\n", Base::Any)], "remote")
            .unwrap();
        let o = put_merged(
            &cx(&s),
            "n.md",
            b"A\nb\nc\n".to_vec(),
            b"a\nb\nc\n".to_vec(),
            None,
        )
        .unwrap();
        assert_eq!(o.data["merged"], true);
        assert_eq!(s.read("n.md").unwrap().unwrap().bytes, b"A\nb\nC\n");
        let e = put_merged(
            &cx(&s),
            "n.md",
            b"X\nb\nC\n".to_vec(),
            b"a\nb\nc\n".to_vec(),
            None,
        )
        .unwrap_err();
        assert!(matches!(e, KhError::Conflict(_)), "{e:?}");
    }

    #[test]
    fn put_merged_plain_replace_when_base_is_current() {
        let s = MemStore::with(&[("n.md", "a\n")]);
        let o = put_merged(&cx(&s), "n.md", b"b\n".to_vec(), b"a\n".to_vec(), None).unwrap();
        assert_eq!(o.data["merged"], false);
        assert_eq!(s.read("n.md").unwrap().unwrap().bytes, b"b\n");
    }

    #[test]
    fn put_merged_enc_merges_plaintext() {
        let enc = |t: &str| crate::formats::enc::encrypt(t, "pw");
        let s = MemStore::with(&[("s.md.enc", &enc("a\nb\nC\n"))]);
        put_merged(
            &cx(&s),
            "s.md.enc",
            b"A\nb\nc\n".to_vec(),
            b"a\nb\nc\n".to_vec(),
            Some("pw"),
        )
        .unwrap();
        let stored = s.read("s.md.enc").unwrap().unwrap();
        assert_eq!(decrypt_file(&stored.bytes, "pw").unwrap(), "A\nb\nC\n");
        assert!(matches!(
            decrypt_file(&stored.bytes, "no"),
            Err(KhError::Auth(_))
        ));
    }

    #[test]
    fn frozen_paths() {
        assert!(is_frozen(".kh/business/invoices/2026/RE-2026-0001.yaml"));
        assert!(is_frozen(".kh/business/offers/2026/AN-2026-001.pdf"));
        assert!(!is_frozen(".kh/business/clients/acme/client.yaml"));
        assert!(!is_frozen("notes.md"));
    }

    #[test]
    fn mv_is_one_commit_with_config() {
        let s = MemStore::with(&[
            ("a.md", "x"),
            (
                ".kh/.dashboard.config.json",
                r#"{"entries":[{"path":"a.md","dashboard":"d"}],"files":{"selected":"a.md"}}"#,
            ),
        ]);
        mv(&cx(&s), "a.md", "b.md").unwrap();
        assert_eq!(s.commits().len(), 1);
        let c: Value =
            serde_json::from_str(&s.text(".kh/.dashboard.config.json").unwrap()).unwrap();
        assert_eq!(c["entries"][0]["path"], "b.md");
        assert_eq!(c["files"]["selected"], "b.md");
        rm(&cx(&s), "b.md").unwrap();
        let c: Value =
            serde_json::from_str(&s.text(".kh/.dashboard.config.json").unwrap()).unwrap();
        assert_eq!(c["entries"].as_array().unwrap().len(), 0);
        assert!(c["files"].get("selected").is_none());
    }

    #[test]
    fn broken_config_is_left_alone() {
        let s = MemStore::with(&[("a.md", "x"), (".kh/.dashboard.config.json", "{nope")]);
        mv(&cx(&s), "a.md", "b.md").unwrap();
        assert_eq!(s.text(".kh/.dashboard.config.json").unwrap(), "{nope");
    }

    #[test]
    fn legacy_paths_match() {
        let s = MemStore::with(&[
            (".lifeos/n.md", "x"),
            (
                ".lifeos/.dashboard.config.json",
                r#"{"entries":[{"path":".lifeos/n.md","dashboard":"d"}]}"#,
            ),
        ]);
        rm(&cx(&s), ".lifeos/n.md").unwrap();
        assert!(
            s.text(".lifeos/.dashboard.config.json")
                .unwrap()
                .contains("[]")
        );
    }

    #[test]
    fn append_lines_go_a_blank_line_from_the_old_text() {
        let m = MemStore::with(&[("n.md", "- old")]);
        let c = Ctx::new(&m, "2026-03-04T10:00:00+00:00[UTC]".parse().unwrap());
        append_lines(&c, "n.md", "- new", true).unwrap();
        assert_eq!(m.text("n.md").unwrap(), "- new\n\n- old");
        append_lines(&c, "fresh.md", "- a", true).unwrap();
        assert_eq!(m.text("fresh.md").unwrap(), "- a");
    }
}
