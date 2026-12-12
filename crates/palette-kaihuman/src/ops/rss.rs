//! Use cases `rss`: list, add, rm, fetch (network) and read for `*.rss.json`.

use std::time::Duration;

use serde_json::{Value, json};

use super::{Ctx, Outcome};
use crate::error::KhError;
use crate::formats::rss::{
    RssConfig, RssItem, add_rss_feed, mark_rss_item_read, parse_feed_xml, parse_rss_config,
    parse_rss_config_strict, remove_rss_feed, serialize_rss_config,
};
use crate::formats::safe_url::to_safe_url;

pub const SUFFIX: &str = ".rss.json";

/// A feed this large is hostile or broken (REF `MAX_FEED_BYTES`).
const MAX_FEED_BYTES: u64 = 2 * 1024 * 1024;

fn text(bytes: &[u8]) -> Result<String, KhError> {
    String::from_utf8(bytes.to_vec()).map_err(|_| KhError::Invalid("file is not UTF-8 text".into()))
}

fn load(cx: &Ctx, path: &str) -> Result<RssConfig, KhError> {
    match cx.store.read(path)? {
        Some(f) => Ok(parse_rss_config(&text(&f.bytes)?)),
        None => Err(KhError::NotFound(format!("{path}: no such file"))),
    }
}

fn load_strict(old: &str) -> Result<RssConfig, KhError> {
    parse_rss_config_strict(old).map_err(KhError::Invalid)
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

/// The feeds of a file with their read counts.
pub fn list(cx: &Ctx, path: &str) -> Result<Vec<Value>, KhError> {
    Ok(load(cx, path)?
        .feed_options
        .iter()
        .map(|f| {
            json!({"kind": "rss-feed", "path": path, "id": f.id, "url": f.url, "read": f.read.len()})
        })
        .collect())
}

/// Adds a feed; a url already in the file is not added twice (`added: false`).
pub fn add(cx: &Ctx, path: &str, url: &str) -> Result<Outcome, KhError> {
    let Some(safe) = to_safe_url(url) else {
        return Err(KhError::Invalid("Only http(s) feeds can be added".into()));
    };
    let url = safe.as_str().to_string();
    let id = uuid();
    let dup = std::cell::RefCell::new(None::<String>);
    let msg = cx.message(format!("kh: rss add {url}"));
    let commit = cx.store.edit(path, &msg, &|old| {
        let old = match old {
            Some(b) => text(b)?,
            None => String::new(),
        };
        let config = load_strict(&old)?;
        if let Some(f) = config.feed_options.iter().find(|f| f.url == url) {
            *dup.borrow_mut() = Some(f.id.clone());
            return Ok(old.into_bytes());
        }
        Ok(serialize_rss_config(&add_rss_feed(&config, &url, &id)).into_bytes())
    })?;
    let existing = dup.borrow().clone();
    Ok(Outcome::new("rss.add")
        .committed(&commit)
        .path(path)
        .id(existing.clone().unwrap_or(id))
        .with("url", url)
        .with("added", existing.is_none()))
}

/// Removes a feed by id or url.
pub fn rm(cx: &Ctx, path: &str, key: &str) -> Result<Outcome, KhError> {
    let removed = std::cell::RefCell::new(String::new());
    let msg = cx.message(format!("kh: rss rm {key}"));
    let commit = cx.store.edit(path, &msg, &|old| {
        let Some(old) = old else {
            return Err(KhError::NotFound(format!("{path}: no such file")));
        };
        let config = load_strict(&text(old)?)?;
        let Some(feed) = config
            .feed_options
            .iter()
            .find(|f| f.id == key || f.url == key)
        else {
            return Err(KhError::NotFound(format!("{key}: no such feed in {path}")));
        };
        *removed.borrow_mut() = feed.id.clone();
        Ok(serialize_rss_config(&remove_rss_feed(&config, &feed.id)).into_bytes())
    })?;
    Ok(Outcome::new("rss.rm")
        .committed(&commit)
        .path(path)
        .id(removed.borrow().clone()))
}

/// Marks an item key (guid, else link) read; `feed` = id or url, optional with a single feed.
pub fn read(cx: &Ctx, path: &str, key: &str, feed: Option<&str>) -> Result<Outcome, KhError> {
    let target = std::cell::RefCell::new(String::new());
    let changed = std::cell::Cell::new(false);
    let msg = cx.message(format!("kh: rss read {key}"));
    let commit = cx.store.edit(path, &msg, &|old| {
        let Some(old) = old else {
            return Err(KhError::NotFound(format!("{path}: no such file")));
        };
        let old = text(old)?;
        let config = load_strict(&old)?;
        let id = match feed {
            Some(f) => config
                .feed_options
                .iter()
                .find(|x| x.id == f || x.url == f)
                .map(|x| x.id.clone())
                .ok_or_else(|| KhError::NotFound(format!("{f}: no such feed in {path}")))?,
            None if config.feed_options.len() == 1 => config.feed_options[0].id.clone(),
            None => return Err(KhError::Usage("several feeds: pass --feed <id|url>".into())),
        };
        *target.borrow_mut() = id.clone();
        match mark_rss_item_read(&config, &id, key) {
            Some(next) => {
                changed.set(true);
                Ok(serialize_rss_config(&next).into_bytes())
            }
            None => Ok(old.into_bytes()),
        }
    })?;
    Ok(Outcome::new("rss.read")
        .committed(&commit)
        .path(path)
        .id(key)
        .with("feed", target.borrow().clone())
        .with("changed", changed.get()))
}

/// Downloads one feed (http/https only, 20 s, 2 MiB).
pub fn fetch_xml(url: &str) -> Result<String, KhError> {
    if to_safe_url(url).is_none() {
        return Err(KhError::Invalid(format!("{url}: not an http(s) url")));
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(20)))
        .user_agent("kh (kaihuman)")
        .build()
        .into();
    let mut resp = agent
        .get(url)
        .call()
        .map_err(|e| KhError::Net(format!("{url}: {e}")))?;
    let status = resp.status().as_u16();
    if status >= 400 {
        return Err(KhError::Net(format!("{url}: HTTP {status}")));
    }
    resp.body_mut()
        .with_config()
        .limit(MAX_FEED_BYTES)
        .read_to_string()
        .map_err(|e| KhError::Net(format!("{url}: {e}")))
}

fn item_json(path: &str, feed_id: &str, feed_title: &str, i: &RssItem, read: bool) -> Value {
    json!({
        "kind": "rss-item", "path": path, "id": i.key(), "feed": feed_id, "feed_title": feed_title,
        "title": i.title, "link": i.link, "comments": i.comments, "date": i.pub_date,
        "description": i.description, "read": read,
    })
}

/// Fetches every feed (or `feed`) and lists its items, `unread` hides the read ones. A feed that
/// fails becomes an `rss-error` object; when every feed fails the result is a `net` error.
pub fn fetch(
    cx: &Ctx,
    path: &str,
    unread: bool,
    feed: Option<&str>,
) -> Result<Vec<Value>, KhError> {
    let config = load(cx, path)?;
    let feeds: Vec<_> = config
        .feed_options
        .iter()
        .filter(|f| feed.is_none_or(|k| f.id == k || f.url == k))
        .collect();
    if feeds.is_empty() && feed.is_some() {
        return Err(KhError::NotFound("no such feed".into()));
    }
    let mut out = Vec::new();
    let mut failed = 0;
    let mut last_error = None;
    for f in &feeds {
        match fetch_xml(&f.url) {
            Ok(xml) => {
                let (title, items) = parse_feed_xml(&xml);
                for i in &items {
                    let read = f.read.iter().any(|k| k == i.key());
                    if !unread || !read {
                        out.push(item_json(path, &f.id, &title, i, read));
                    }
                }
            }
            Err(e) => {
                failed += 1;
                out.push(json!({
                    "kind": "rss-error", "path": path, "id": f.id, "url": f.url,
                    "error": e.message(),
                }));
                last_error = Some(e);
            }
        }
    }
    match last_error {
        Some(e) if failed == feeds.len() => Err(e),
        _ => Ok(out),
    }
}
