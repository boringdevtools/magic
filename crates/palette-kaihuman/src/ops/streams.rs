//! Use cases `streams`: list and show the work streams of `.kh/browser.streams.json`
//! (read-only; write ops are deferred, kh plan section 8).

use serde_json::{Value, json};

use super::Ctx;
use crate::error::KhError;
use crate::formats::streams::{
    STREAMS_PATH, Stream, StreamItem, StreamsFile, item_ref_of, parse_streams,
};

fn load(cx: &Ctx, path: &str) -> Result<Option<StreamsFile>, KhError> {
    let Some(f) = cx.store.read(path)? else {
        return Ok(None);
    };
    let text = String::from_utf8(f.bytes)
        .map_err(|_| KhError::Invalid(format!("{path} is not UTF-8 text")))?;
    parse_streams(&text).map(Some).map_err(KhError::Invalid)
}

fn stream_json(path: &str, st: &Stream) -> Value {
    json!({
        "kind": "stream", "path": path, "id": st.id, "name": st.name, "createdAt": st.created_at,
        "items": st.items.len(),
        "open": st.items.iter().filter(|i| i.done_at.is_none()).count(),
        "invalid": st.invalid_items.len(),
    })
}

fn item_json(path: &str, st: &Stream, i: &StreamItem) -> Value {
    let r = item_ref_of(&i.url);
    json!({
        "kind": "stream-item", "path": path, "id": i.id, "stream": st.id, "stream_name": st.name,
        "url": i.url, "title": i.title, "labels": i.labels, "addedAt": i.added_at,
        "doneAt": i.done_at, "done": i.done_at.is_some(),
        "ref": r.as_ref().map(|r| r.kind()),
        "key": r.and_then(|r| match r {
            crate::formats::streams::ItemRef::Github(g) => Some(g.key),
            _ => None,
        }),
    })
}

/// The streams with their open/total item counts (no file = none).
pub fn list(cx: &Ctx, file: Option<&str>) -> Result<Vec<Value>, KhError> {
    let path = file.unwrap_or(STREAMS_PATH);
    Ok(load(cx, path)?
        .map(|f| f.streams.iter().map(|s| stream_json(path, s)).collect())
        .unwrap_or_default())
}

/// The items of the streams matching `stream` (id or name, case-insensitive); `open` hides done
/// items.
pub fn show(cx: &Ctx, file: Option<&str>, stream: &str, open: bool) -> Result<Vec<Value>, KhError> {
    let path = file.unwrap_or(STREAMS_PATH);
    let f = load(cx, path)?.ok_or_else(|| KhError::NotFound(format!("{path}: no such file")))?;
    let found: Vec<&Stream> = f
        .streams
        .iter()
        .filter(|s| s.id == stream || s.name.eq_ignore_ascii_case(stream))
        .collect();
    if found.is_empty() {
        return Err(KhError::NotFound(format!("{stream}: no such stream")));
    }
    Ok(found
        .iter()
        .flat_map(|st| {
            st.items
                .iter()
                .filter(|i| !open || i.done_at.is_none())
                .map(|i| item_json(path, st, i))
        })
        .collect())
}
