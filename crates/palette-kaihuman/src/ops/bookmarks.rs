//! Use cases `bookmarks`: list, find, add, update, pin, rm and used for the extension's
//! `.kh/browser.bookmarks.json` (or any `*.bookmarks.json` passed as the file).

use serde_json::{Value, json};

use super::{Ctx, Outcome};
use crate::error::KhError;
use crate::formats::bookmarks::{
    BOOKMARKS_PATH, Bookmark, BookmarkDraft, BookmarkEdit, BookmarkSort, BookmarksConfig,
    add_bookmark, delete_bookmark, filter_bookmarks, parse_bookmarks, parse_bookmarks_for_write,
    record_use, serialize_bookmarks, set_bookmark_pinned, set_bookmark_tags, sort_bookmarks,
    update_bookmark,
};

fn text(bytes: &[u8]) -> Result<String, KhError> {
    String::from_utf8(bytes.to_vec()).map_err(|_| KhError::Invalid("file is not UTF-8 text".into()))
}

fn inv(e: anyhow::Error) -> KhError {
    KhError::Invalid(e.to_string())
}

/// JS `toISOString()`.
fn iso(cx: &Ctx) -> String {
    cx.now
        .timestamp()
        .strftime("%Y-%m-%dT%H:%M:%S.%3fZ")
        .to_string()
}

fn uuid() -> String {
    let mut b = [0u8; 16];
    let _ = getrandom::fill(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

fn item(path: &str, b: &Bookmark) -> Value {
    json!({
        "kind": "bookmark", "path": path, "id": b.id, "title": b.title, "url": b.url,
        "tags": b.tags, "pinned": b.pinned, "useCount": b.use_count,
        "lastUsedAt": b.last_used_at, "createdAt": b.created_at, "updatedAt": b.updated_at,
    })
}

fn load(cx: &Ctx, path: &str) -> Result<BookmarksConfig, KhError> {
    Ok(match cx.store.read(path)? {
        Some(f) => parse_bookmarks(&text(&f.bytes)?),
        None => BookmarksConfig::default(),
    })
}

pub fn parse_sort(s: &str) -> Result<BookmarkSort, KhError> {
    match s {
        "new" | "newest" => Ok(BookmarkSort::Newest),
        "least" => Ok(BookmarkSort::LeastUsed),
        "used" | "most" => Ok(BookmarkSort::MostUsed),
        _ => Err(KhError::Usage(format!("{s}: sort is used, least or new"))),
    }
}

/// The bookmarks, optionally of one tag, sorted (default: the file's order = newest first).
pub fn list(
    cx: &Ctx,
    file: Option<&str>,
    tag: Option<&str>,
    sort: Option<&str>,
) -> Result<Vec<Value>, KhError> {
    let path = file.unwrap_or(BOOKMARKS_PATH);
    let sort = sort
        .map(parse_sort)
        .transpose()?
        .unwrap_or(BookmarkSort::Newest);
    let c = load(cx, path)?;
    let rows = sort_bookmarks(&filter_bookmarks(&c.bookmarks, "", tag), sort);
    Ok(rows.iter().map(|b| item(path, b)).collect())
}

/// Case-insensitive search across title, url and tags.
pub fn find(
    cx: &Ctx,
    file: Option<&str>,
    query: &str,
    tag: Option<&str>,
) -> Result<Vec<Value>, KhError> {
    let path = file.unwrap_or(BOOKMARKS_PATH);
    let c = load(cx, path)?;
    Ok(filter_bookmarks(&c.bookmarks, query, tag)
        .iter()
        .map(|b| item(path, b))
        .collect())
}

/// Edits the file's bookmarks with `f`; the file is created when `create`.
fn edit(
    cx: &Ctx,
    file: Option<&str>,
    message: String,
    create: bool,
    f: &dyn Fn(&BookmarksConfig) -> Result<BookmarksConfig, KhError>,
) -> Result<(crate::store::Commit, String), KhError> {
    let path = file.unwrap_or(BOOKMARKS_PATH).to_string();
    let msg = cx.message(message);
    let commit = cx.store.edit(&path, &msg, &|old| {
        let old = match old {
            Some(b) => text(b)?,
            None if create => String::new(),
            None => return Err(KhError::NotFound(format!("{path}: no such file"))),
        };
        let c = parse_bookmarks_for_write(&old).map_err(inv)?;
        Ok(serialize_bookmarks(&f(&c)?).into_bytes())
    })?;
    Ok((commit, path))
}

fn must_exist(c: &BookmarksConfig, id: &str) -> Result<(), KhError> {
    if c.bookmarks.iter().any(|b| b.id == id) {
        Ok(())
    } else {
        Err(KhError::NotFound(format!("{id}: no such bookmark")))
    }
}

/// Bookmarks a page (new ones go first); a page already bookmarked is an `invalid` error.
pub fn add(
    cx: &Ctx,
    file: Option<&str>,
    url: &str,
    title: Option<&str>,
    tags: &[String],
) -> Result<Outcome, KhError> {
    let id = uuid();
    let now = iso(cx);
    let draft = BookmarkDraft {
        title: title.unwrap_or("").to_string(),
        url: url.to_string(),
        tags: tags.to_vec(),
    };
    let (commit, path) = edit(cx, file, format!("kh: bookmark add {url}"), true, &|c| {
        add_bookmark(c, &draft, &id, &now).map_err(inv)
    })?;
    Ok(Outcome::new("bookmark.add")
        .committed(&commit)
        .path(path)
        .id(id))
}

/// Renames, relinks and/or retags (`tags` replaces them) one bookmark.
pub fn update(
    cx: &Ctx,
    file: Option<&str>,
    id: &str,
    title: Option<&str>,
    url: Option<&str>,
    tags: Option<&[String]>,
) -> Result<Outcome, KhError> {
    if title.is_none() && url.is_none() && tags.is_none() {
        return Err(KhError::Usage(
            "nothing to update: pass --title, --url or --tag".into(),
        ));
    }
    let now = iso(cx);
    let (commit, path) = edit(cx, file, format!("kh: bookmark update {id}"), false, &|c| {
        must_exist(c, id)?;
        let cur = c.bookmarks.iter().find(|b| b.id == id).expect("checked");
        let mut next = c.clone();
        if title.is_some() || url.is_some() {
            let e = BookmarkEdit {
                title: title.map_or_else(|| cur.title.clone(), str::to_string),
                url: url.map_or_else(|| cur.url.clone(), str::to_string),
            };
            next = update_bookmark(&next, id, &e, &now).map_err(inv)?;
        }
        if let Some(t) = tags {
            next = set_bookmark_tags(&next, id, t, &now);
        }
        Ok(next)
    })?;
    Ok(Outcome::new("bookmark.update")
        .committed(&commit)
        .path(path)
        .id(id))
}

/// Pins or unpins one bookmark.
pub fn pin(cx: &Ctx, file: Option<&str>, id: &str, pinned: bool) -> Result<Outcome, KhError> {
    let now = iso(cx);
    let verb = if pinned { "pin" } else { "unpin" };
    let (commit, path) = edit(cx, file, format!("kh: bookmark {verb} {id}"), false, &|c| {
        must_exist(c, id)?;
        Ok(set_bookmark_pinned(c, id, pinned, &now))
    })?;
    Ok(Outcome::new(format!("bookmark.{verb}"))
        .committed(&commit)
        .path(path)
        .id(id))
}

/// Removes one bookmark.
pub fn rm(cx: &Ctx, file: Option<&str>, id: &str) -> Result<Outcome, KhError> {
    let now = iso(cx);
    let (commit, path) = edit(cx, file, format!("kh: bookmark rm {id}"), false, &|c| {
        must_exist(c, id)?;
        Ok(delete_bookmark(c, id, &now))
    })?;
    Ok(Outcome::new("bookmark.rm")
        .committed(&commit)
        .path(path)
        .id(id))
}

/// Counts one use (what the extension does when it opens a bookmark).
pub fn used(cx: &Ctx, file: Option<&str>, id: &str) -> Result<Outcome, KhError> {
    let now = iso(cx);
    let count = std::cell::Cell::new(0u64);
    let (commit, path) = edit(cx, file, format!("kh: bookmark used {id}"), false, &|c| {
        must_exist(c, id)?;
        let next = record_use(c, id, &now);
        count.set(
            next.bookmarks
                .iter()
                .find(|b| b.id == id)
                .map_or(0, |b| b.use_count),
        );
        Ok(next)
    })?;
    Ok(Outcome::new("bookmark.used")
        .committed(&commit)
        .path(path)
        .id(id)
        .with("useCount", count.get()))
}
