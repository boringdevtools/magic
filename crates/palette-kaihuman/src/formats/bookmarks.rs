//! Bookmarks (`*.bookmarks.json`, `.kh/browser.bookmarks.json`): REF `ui` `BookmarksLogic.ts`.
//! The browser extension reads the same file, so the shape is the contract between the two.
//! (The palette's own reader stays in `modes/bookmarks.rs`.)

use anyhow::{Result, bail};
use serde::Serialize;
use serde_json::Value;

use super::streams::Url;

pub const BOOKMARKS_PATH: &str = ".kh/browser.bookmarks.json";

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Bookmark {
    pub id: String,
    pub title: String,
    pub url: String,
    pub tags: Vec<String>,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    #[serde(rename = "updatedAt")]
    pub updated_at: String,
    /// How often the browser extension has opened this bookmark.
    #[serde(rename = "useCount")]
    pub use_count: u64,
    /// When it was last opened, ISO, or empty if never.
    #[serde(rename = "lastUsedAt")]
    pub last_used_at: String,
    /// Kept at the top of the extension's start page.
    pub pinned: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct BookmarksConfig {
    pub bookmarks: Vec<Bookmark>,
    #[serde(rename = "updatedAt")]
    pub updated_at: String,
}

fn as_string(v: Option<&Value>) -> String {
    v.and_then(Value::as_str).unwrap_or("").to_string()
}

fn as_tags(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|t| t.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn as_count(v: Option<&Value>) -> u64 {
    match v.and_then(Value::as_f64) {
        Some(n) if n.is_finite() && n > 0.0 => n.floor() as u64,
        _ => 0,
    }
}

/// Bookmarks are opened as links, so only http(s) is accepted.
pub fn is_bookmark_url(url: &str) -> bool {
    Url::parse(url).is_some()
}

/// Canonical form of a URL, so the same page is not stored twice (`new URL(url).href`).
pub fn normalize_bookmark_url(url: &str) -> String {
    Url::parse(url).map_or_else(|| url.trim().to_string(), |u| u.href())
}

/// Hand-edited and remote files reach this, so entries without a usable url are dropped.
pub fn parse_bookmarks(content: &str) -> BookmarksConfig {
    if content.trim().is_empty() {
        return BookmarksConfig::default();
    }
    let Ok(parsed) = serde_json::from_str::<Value>(content) else {
        return BookmarksConfig::default();
    };
    let bookmarks = parsed
        .get("bookmarks")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter(|e| is_bookmark_url(&as_string(e.get("url"))))
                .enumerate()
                .map(|(index, e)| {
                    let url = as_string(e.get("url"));
                    let id = as_string(e.get("id"));
                    let title = as_string(e.get("title"));
                    Bookmark {
                        id: if id.is_empty() {
                            format!("bookmark-{index}")
                        } else {
                            id
                        },
                        title: if title.is_empty() { url.clone() } else { title },
                        url,
                        tags: as_tags(e.get("tags")),
                        created_at: as_string(e.get("createdAt")),
                        updated_at: as_string(e.get("updatedAt")),
                        use_count: as_count(e.get("useCount")),
                        last_used_at: as_string(e.get("lastUsedAt")),
                        pinned: e.get("pinned") == Some(&Value::Bool(true)),
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    BookmarksConfig {
        bookmarks,
        updated_at: as_string(parsed.get("updatedAt")),
    }
}

/// Like `parse_bookmarks`, but a file that is not valid JSON is an error: a write never replaces
/// a list it could not read.
pub fn parse_bookmarks_for_write(content: &str) -> Result<BookmarksConfig> {
    if !content.trim().is_empty() && serde_json::from_str::<Value>(content).is_err() {
        bail!("The bookmarks file is not valid JSON — fix it first");
    }
    Ok(parse_bookmarks(content))
}

/// `JSON.stringify(config, null, 2)` plus a newline.
pub fn serialize_bookmarks(config: &BookmarksConfig) -> String {
    format!(
        "{}\n",
        serde_json::to_string_pretty(config).unwrap_or_default()
    )
}

#[derive(Clone, Debug, Default)]
pub struct BookmarkDraft {
    pub title: String,
    pub url: String,
    pub tags: Vec<String>,
}

fn clean_tags(tags: &[String]) -> Vec<String> {
    tags.iter()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect()
}

/// Rejects unusable urls and pages already bookmarked; the new bookmark goes first. The id is
/// injected so callers (and tests) stay deterministic.
pub fn add_bookmark(
    config: &BookmarksConfig,
    draft: &BookmarkDraft,
    id: &str,
    now: &str,
) -> Result<BookmarksConfig> {
    let url = normalize_bookmark_url(&draft.url);
    if !is_bookmark_url(&url) {
        bail!("Enter an http(s) URL");
    }
    if config
        .bookmarks
        .iter()
        .any(|b| normalize_bookmark_url(&b.url) == url)
    {
        bail!("That page is already bookmarked");
    }
    let title = draft.title.trim();
    let bookmark = Bookmark {
        id: id.to_string(),
        title: if title.is_empty() {
            url.clone()
        } else {
            title.to_string()
        },
        url,
        tags: clean_tags(&draft.tags),
        created_at: now.to_string(),
        updated_at: now.to_string(),
        use_count: 0,
        last_used_at: String::new(),
        pinned: false,
    };
    let mut bookmarks = vec![bookmark];
    bookmarks.extend(config.bookmarks.iter().cloned());
    Ok(BookmarksConfig {
        bookmarks,
        updated_at: now.to_string(),
    })
}

pub fn delete_bookmark(config: &BookmarksConfig, id: &str, now: &str) -> BookmarksConfig {
    BookmarksConfig {
        bookmarks: config
            .bookmarks
            .iter()
            .filter(|b| b.id != id)
            .cloned()
            .collect(),
        updated_at: now.to_string(),
    }
}

#[derive(Clone, Debug)]
pub struct BookmarkEdit {
    pub title: String,
    pub url: String,
}

/// Renames and/or relinks one bookmark in place, same url rules as `add_bookmark`. Usage stats
/// and pin state stay.
pub fn update_bookmark(
    config: &BookmarksConfig,
    id: &str,
    edit: &BookmarkEdit,
    now: &str,
) -> Result<BookmarksConfig> {
    let url = normalize_bookmark_url(&edit.url);
    if !is_bookmark_url(&url) {
        bail!("Enter an http(s) URL");
    }
    if config
        .bookmarks
        .iter()
        .any(|b| b.id != id && normalize_bookmark_url(&b.url) == url)
    {
        bail!("That page is already bookmarked");
    }
    let title = edit.title.trim();
    Ok(map_one(config, id, now, |b| {
        b.title = if title.is_empty() {
            url.clone()
        } else {
            title.to_string()
        };
        b.url = url.clone();
        b.updated_at = now.to_string();
    }))
}

fn map_one(
    config: &BookmarksConfig,
    id: &str,
    now: &str,
    f: impl Fn(&mut Bookmark),
) -> BookmarksConfig {
    let mut next = config.clone();
    for b in next.bookmarks.iter_mut().filter(|b| b.id == id) {
        f(b);
    }
    next.updated_at = now.to_string();
    next
}

/// Replaces the tags of one bookmark (kh addition: the console edits tags with the add form).
pub fn set_bookmark_tags(
    config: &BookmarksConfig,
    id: &str,
    tags: &[String],
    now: &str,
) -> BookmarksConfig {
    let tags = clean_tags(tags);
    map_one(config, id, now, |b| {
        b.tags = tags.clone();
        b.updated_at = now.to_string();
    })
}

/// Pins or unpins one bookmark in place, so the file keeps its order.
pub fn set_bookmark_pinned(
    config: &BookmarksConfig,
    id: &str,
    pinned: bool,
    now: &str,
) -> BookmarksConfig {
    map_one(config, id, now, |b| {
        b.pinned = pinned;
        b.updated_at = now.to_string();
    })
}

/// Counts one use, as the extension does when it opens a bookmark (kh addition; `updatedAt` of
/// the bookmark is left alone).
pub fn record_use(config: &BookmarksConfig, id: &str, now: &str) -> BookmarksConfig {
    map_one(config, id, now, |b| {
        b.use_count += 1;
        b.last_used_at = now.to_string();
    })
}

pub fn collect_tags(bookmarks: &[Bookmark]) -> Vec<String> {
    let mut tags: Vec<String> = bookmarks.iter().flat_map(|b| b.tags.clone()).collect();
    tags.sort();
    tags.dedup();
    tags
}

/// Case-insensitive match across title, url and tags; an empty query keeps everything.
pub fn filter_bookmarks(bookmarks: &[Bookmark], query: &str, tag: Option<&str>) -> Vec<Bookmark> {
    let needle = query.trim().to_lowercase();
    bookmarks
        .iter()
        .filter(|b| {
            if let Some(t) = tag.filter(|t| !t.is_empty())
                && !b.tags.iter().any(|x| x == t)
            {
                return false;
            }
            needle.is_empty()
                || b.title.to_lowercase().contains(&needle)
                || b.url.to_lowercase().contains(&needle)
                || b.tags.iter().any(|t| t.to_lowercase().contains(&needle))
        })
        .cloned()
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BookmarkSort {
    Newest,
    LeastUsed,
    MostUsed,
}

/// Least-used first answers "what can I delete?". Ties keep the file's own order.
pub fn sort_bookmarks(bookmarks: &[Bookmark], sort: BookmarkSort) -> Vec<Bookmark> {
    let mut v = bookmarks.to_vec();
    match sort {
        BookmarkSort::Newest => {}
        BookmarkSort::LeastUsed => v.sort_by_key(|b| b.use_count),
        BookmarkSort::MostUsed => v.sort_by_key(|b| std::cmp::Reverse(b.use_count)),
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: &str = "2026-09-23T10:30:00.000Z";

    fn cfg() -> BookmarksConfig {
        parse_bookmarks(
            r#"{"updatedAt":"U","bookmarks":[
            {"id":"a","title":"Alpha","url":"https://a.example/x","tags":["dev","rust"],"createdAt":"c","updatedAt":"u","useCount":3,"lastUsedAt":"l","pinned":true},
            {"id":"b","title":"Beta","url":"https://b.example/","tags":["news"],"useCount":1},
            {"id":"c","title":"Gamma","url":"https://c.example/","tags":[],"useCount":3}
        ]}"#,
        )
    }

    #[test]
    fn parses_with_defaults_and_drops_unusable_urls() {
        let c = parse_bookmarks(
            r#"{"bookmarks":[
              {"url":"javascript:alert(1)","title":"bad"},
              {"title":"no url"},
              {"url":"https://ok.example","useCount":-4,"pinned":"yes","tags":["a",1]},
              {"id":"k","url":"https://k.example","title":"K","useCount":2.9}
            ],"updatedAt":3}"#,
        );
        assert_eq!(c.updated_at, "");
        assert_eq!(c.bookmarks.len(), 2);
        let b = &c.bookmarks[0];
        assert_eq!(b.id, "bookmark-0");
        assert_eq!(b.title, "https://ok.example");
        assert_eq!(b.use_count, 0);
        assert!(!b.pinned);
        assert_eq!(b.tags, ["a"]);
        assert_eq!(c.bookmarks[1].use_count, 2);
    }

    #[test]
    fn empty_and_broken_input_read_as_empty() {
        assert_eq!(parse_bookmarks(""), BookmarksConfig::default());
        assert_eq!(parse_bookmarks("{nope"), BookmarksConfig::default());
        assert!(parse_bookmarks_for_write("{nope").is_err());
        assert!(parse_bookmarks_for_write("").is_ok());
    }

    #[test]
    fn serializes_with_a_trailing_newline_and_the_extension_key_order() {
        let c = add_bookmark(
            &BookmarksConfig::default(),
            &BookmarkDraft {
                title: " T ".into(),
                url: "HTTPS://Example.com".into(),
                tags: vec![" x ".into(), " ".into()],
            },
            "id1",
            NOW,
        )
        .unwrap();
        assert_eq!(
            serialize_bookmarks(&c),
            "{\n  \"bookmarks\": [\n    {\n      \"id\": \"id1\",\n      \"title\": \"T\",\n      \"url\": \"https://example.com/\",\n      \"tags\": [\n        \"x\"\n      ],\n      \"createdAt\": \"2026-09-23T10:30:00.000Z\",\n      \"updatedAt\": \"2026-09-23T10:30:00.000Z\",\n      \"useCount\": 0,\n      \"lastUsedAt\": \"\",\n      \"pinned\": false\n    }\n  ],\n  \"updatedAt\": \"2026-09-23T10:30:00.000Z\"\n}\n"
        );
        assert_eq!(parse_bookmarks(&serialize_bookmarks(&c)), c);
    }

    #[test]
    fn add_rejects_bad_and_duplicate_urls_and_prepends() {
        let draft = |u: &str| BookmarkDraft {
            url: u.into(),
            ..Default::default()
        };
        let e = add_bookmark(&cfg(), &draft("javascript:alert(1)"), "n", NOW).unwrap_err();
        assert_eq!(e.to_string(), "Enter an http(s) URL");
        let e = add_bookmark(&cfg(), &draft("https://A.example/x"), "n", NOW).unwrap_err();
        assert_eq!(e.to_string(), "That page is already bookmarked");
        let c = add_bookmark(&cfg(), &draft("https://n.example"), "n", NOW).unwrap();
        assert_eq!(c.bookmarks[0].id, "n");
        assert_eq!(c.bookmarks[0].title, "https://n.example/");
        assert_eq!(c.bookmarks.len(), 4);
        assert_eq!(c.updated_at, NOW);
    }

    #[test]
    fn update_keeps_stats_and_pin_and_refuses_another_bookmarks_url() {
        let edit = |t: &str, u: &str| BookmarkEdit {
            title: t.into(),
            url: u.into(),
        };
        let c = update_bookmark(&cfg(), "a", &edit(" New ", "https://z.example"), NOW).unwrap();
        let b = &c.bookmarks[0];
        assert_eq!(
            (b.title.as_str(), b.url.as_str()),
            ("New", "https://z.example/")
        );
        assert_eq!(
            (b.use_count, b.pinned, b.updated_at.as_str()),
            (3, true, NOW)
        );
        let e = update_bookmark(&cfg(), "a", &edit("x", "https://b.example"), NOW).unwrap_err();
        assert!(e.to_string().contains("already bookmarked"));
        // its own url is fine
        assert!(update_bookmark(&cfg(), "a", &edit("", "https://a.example/x"), NOW).is_ok());
    }

    #[test]
    fn delete_pin_tags_and_use() {
        assert_eq!(delete_bookmark(&cfg(), "b", NOW).bookmarks.len(), 2);
        let p = set_bookmark_pinned(&cfg(), "b", true, NOW);
        assert!(p.bookmarks[1].pinned);
        assert_eq!(p.bookmarks[1].updated_at, NOW);
        let t = set_bookmark_tags(&cfg(), "c", &["x".into(), " ".into()], NOW);
        assert_eq!(t.bookmarks[2].tags, ["x"]);
        let u = record_use(&cfg(), "b", NOW);
        assert_eq!(u.bookmarks[1].use_count, 2);
        assert_eq!(u.bookmarks[1].last_used_at, NOW);
        assert_eq!(u.bookmarks[1].updated_at, "");
    }

    #[test]
    fn url_rules() {
        assert!(is_bookmark_url("http://x.example"));
        assert!(!is_bookmark_url("ftp://x.example"));
        assert!(!is_bookmark_url("nope"));
        assert_eq!(
            normalize_bookmark_url("HTTP://X.example:80"),
            "http://x.example/"
        );
        assert_eq!(normalize_bookmark_url(" nope "), "nope");
    }

    #[test]
    fn tags_filter_and_sort() {
        let c = cfg();
        assert_eq!(collect_tags(&c.bookmarks), ["dev", "news", "rust"]);
        let ids = |v: Vec<Bookmark>| v.into_iter().map(|b| b.id).collect::<Vec<_>>();
        assert_eq!(
            ids(filter_bookmarks(&c.bookmarks, "", None)),
            ["a", "b", "c"]
        );
        assert_eq!(ids(filter_bookmarks(&c.bookmarks, " RUS ", None)), ["a"]);
        assert_eq!(
            ids(filter_bookmarks(&c.bookmarks, "example", Some("news"))),
            ["b"]
        );
        assert_eq!(
            ids(filter_bookmarks(&c.bookmarks, "beta", Some("dev"))),
            Vec::<String>::new()
        );
        assert_eq!(
            ids(sort_bookmarks(&c.bookmarks, BookmarkSort::Newest)),
            ["a", "b", "c"]
        );
        assert_eq!(
            ids(sort_bookmarks(&c.bookmarks, BookmarkSort::LeastUsed)),
            ["b", "a", "c"]
        );
        assert_eq!(
            ids(sort_bookmarks(&c.bookmarks, BookmarkSort::MostUsed)),
            ["a", "c", "b"]
        );
    }
}
