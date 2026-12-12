//! Use cases `read_later`: list, add (deduped by url), read/unread, rm and clear of
//! `*.readitlater.json`. Without a file the single `*.readitlater.json` of the repo is used
//! (none: `.readitlater.json` at the root, created by `add`).

use std::cell::Cell;

use serde_json::{Value, json};

use super::{Ctx, Outcome};
use crate::error::KhError;
use crate::formats::read_later::{
    ReadItem, ReadLaterPage, add_read_later_entry, delete_all, delete_all_read, delete_item,
    has_unread, mark_read_it_later_status, parse_read_it_later, parse_read_it_later_for_write,
    serialize_read_it_later,
};

pub const SUFFIX: &str = ".readitlater.json";

fn text(bytes: &[u8]) -> Result<String, KhError> {
    String::from_utf8(bytes.to_vec()).map_err(|_| KhError::Invalid("file is not UTF-8 text".into()))
}

fn inv(e: anyhow::Error) -> KhError {
    let m = e.to_string();
    if m.contains("no longer on the list") {
        KhError::NotFound(m)
    } else {
        KhError::Invalid(m)
    }
}

/// The file to use: `file`, else the only `*.readitlater.json`, else `.readitlater.json`.
pub fn resolve_file(cx: &Ctx, file: Option<&str>) -> Result<String, KhError> {
    if let Some(f) = file {
        return Ok(f.to_string());
    }
    let found: Vec<String> = cx
        .store
        .tree()?
        .into_iter()
        .map(|e| e.path)
        .filter(|p| p.ends_with(SUFFIX))
        .collect();
    match found.len() {
        0 => Ok(SUFFIX.to_string()),
        1 => Ok(found[0].clone()),
        _ => Err(KhError::Usage(format!(
            "several read-later files, pass --file: {}",
            found.join(", ")
        ))),
    }
}

fn now_ms(cx: &Ctx) -> i64 {
    cx.now.timestamp().as_millisecond()
}

fn new_id() -> String {
    let mut b = [0u8; 8];
    let _ = getrandom::fill(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn item_json(path: &str, i: &ReadItem) -> Value {
    json!({
        "kind": "later",
        "path": path,
        "id": i.id,
        "url": i.url,
        "name": i.name_str(),
        "status": i.status.clone().unwrap_or_else(|| "new".into()),
        "tags": i.tag_list(),
        "createdAt": i.created_at,
    })
}

/// The saved pages, oldest first; `unread` hides the read ones.
pub fn list(cx: &Ctx, file: Option<&str>, unread: bool) -> Result<Vec<Value>, KhError> {
    let path = resolve_file(cx, file)?;
    let Some(f) = cx.store.read(&path)? else {
        return Ok(Vec::new());
    };
    let config = parse_read_it_later(Some(&text(&f.bytes)?));
    Ok(config
        .items
        .iter()
        .filter(|i| !unread || !i.is_read())
        .map(|i| item_json(&path, i))
        .collect())
}

/// Saves a page; a url already on the list unread is not added again (`added: false`).
pub fn add(
    cx: &Ctx,
    file: Option<&str>,
    url: &str,
    title: Option<&str>,
) -> Result<Outcome, KhError> {
    let path = resolve_file(cx, file)?;
    let page = ReadLaterPage {
        url: url.to_string(),
        title: title.unwrap_or("").to_string(),
        ..Default::default()
    };
    let id = new_id();
    let now = now_ms(cx);
    let dup = Cell::new(false);
    let existing = Cell::new(String::new());
    let msg = cx.message(format!("kh: later add {url}"));
    let commit = cx.store.edit(&path, &msg, &|old| {
        let old = match old {
            Some(b) => text(b)?,
            None => String::new(),
        };
        let config = parse_read_it_later_for_write(&old).map_err(inv)?;
        let target = crate::formats::safe_url::to_safe_url(url)
            .map(|u| u.as_str().to_string())
            .unwrap_or_default();
        if has_unread(&config, &target) {
            dup.set(true);
            existing.set(
                config
                    .items
                    .iter()
                    .find(|i| i.url_str() == Some(&target) && !i.is_read())
                    .map(|i| i.id.clone())
                    .unwrap_or_default(),
            );
            return Ok(old.into_bytes());
        }
        add_read_later_entry(&old, &page, &id, now)
            .map(String::into_bytes)
            .map_err(inv)
    })?;
    let duplicate = dup.get();
    Ok(Outcome::new("later.add")
        .committed(&commit)
        .path(&path)
        .id(if duplicate { existing.take() } else { id })
        .with("added", !duplicate))
}

fn change(
    cx: &Ctx,
    file: Option<&str>,
    id: &str,
    action: &str,
    apply: &dyn Fn(&str) -> Result<String, KhError>,
) -> Result<Outcome, KhError> {
    let path = resolve_file(cx, file)?;
    let msg = cx.message(format!("kh: later {action} {id}"));
    let commit = cx.store.edit(&path, &msg, &|old| match old {
        Some(b) => apply(&text(b)?).map(String::into_bytes),
        None => Err(KhError::NotFound(format!("{path}: no such file"))),
    })?;
    Ok(Outcome::new(format!("later.{action}"))
        .committed(&commit)
        .path(&path)
        .id(id))
}

/// Marks an item read.
pub fn read(cx: &Ctx, file: Option<&str>, id: &str) -> Result<Outcome, KhError> {
    let now = now_ms(cx);
    change(cx, file, id, "read", &|c| {
        mark_read_it_later_status(c, id, "read", now).map_err(inv)
    })
}

/// Marks an item unread again.
pub fn unread(cx: &Ctx, file: Option<&str>, id: &str) -> Result<Outcome, KhError> {
    let now = now_ms(cx);
    change(cx, file, id, "unread", &|c| {
        mark_read_it_later_status(c, id, "new", now).map_err(inv)
    })
}

/// Removes one item.
pub fn rm(cx: &Ctx, file: Option<&str>, id: &str) -> Result<Outcome, KhError> {
    change(cx, file, id, "rm", &|c| {
        let config = parse_read_it_later_for_write(c).map_err(inv)?;
        if !config.items.iter().any(|i| i.id == id) {
            return Err(KhError::NotFound(
                "That item is no longer on the list".into(),
            ));
        }
        Ok(serialize_read_it_later(&delete_item(&config, id)))
    })
}

/// Removes the read items (`only_read`) or every item.
pub fn clear(cx: &Ctx, file: Option<&str>, only_read: bool) -> Result<Outcome, KhError> {
    let before = Cell::new(0usize);
    let after = Cell::new(0usize);
    let o = change(cx, file, "", "clear", &|c| {
        let config = parse_read_it_later_for_write(c).map_err(inv)?;
        let next = if only_read {
            delete_all_read(&config)
        } else {
            delete_all(&config)
        };
        before.set(config.items.len());
        after.set(next.items.len());
        Ok(serialize_read_it_later(&next))
    })?;
    let mut o = o;
    o.id = None;
    Ok(o.with("removed", before.get().saturating_sub(after.get()))
        .with("only_read", only_read))
}
