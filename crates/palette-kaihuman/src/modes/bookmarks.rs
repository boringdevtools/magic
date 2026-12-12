//! Mode: bookmarks (`b`, and the unprefixed main search).
//!
//! Owner: T4.6 (docs/plans/palette-3-plan.md). Port of REF `bookmarks.rs` (file shape, parse),
//! `bookmarks.ts` (`searchBookmarks`) and the cache-first `get_bookmarks` / `refresh_bookmarks`
//! of `requests.rs`.
//!
//! The file `.kh/browser.bookmarks.json` is cached for an hour (`bookmarks.json` in the cache
//! dir, with its ETag); a stale cache answers at once and is refreshed behind it with
//! `If-None-Match`. Items carry `url` and no `score`: the host fuzzy-ranks them. In the main
//! search one extra item offers the repo code search; its `children` (Tab) run
//! [`Client::search`], the only place that calls it.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use palette_core::proto::{Effect, Item, MAX_ITEMS};

use crate::cache::{Stamped, cached};
use crate::formats::safe_url::to_safe_url;
use crate::gh::client::{Client, Read};
use crate::plugin::{Act, Cx, KMode, Query, Req, item_id};

/// The repo file the console and the browser extension share.
pub const BOOKMARKS_PATH: &str = ".kh/browser.bookmarks.json";
/// A cached copy is served this long before it is refreshed behind the answer.
pub const TTL_MS: u64 = 60 * 60 * 1000;
const CACHE_FILE: &str = "bookmarks.json";
const MODE: &str = "bookmarks";
const SEARCH_PREFIX: &str = "search:";

/// A bookmark as the repo file holds it (REF `bookmarks.ts` `Bookmark`).
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Bookmark {
    pub id: String,
    pub title: String,
    pub url: String,
    pub tags: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
    pub use_count: u64,
    pub last_used_at: String,
    pub pinned: bool,
}

fn text(entry: &Value, key: &str) -> String {
    entry
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The extension's `parseBookmarks`: lenient per field, strict about the shape, and dropping
/// any entry without an http(s) URL. An empty file is no bookmarks.
pub fn parse(content: &str) -> Result<Vec<Bookmark>, String> {
    if content.trim().is_empty() {
        return Ok(Vec::new());
    }
    let root: Value =
        serde_json::from_str(content).map_err(|_| format!("{BOOKMARKS_PATH} is not valid JSON"))?;
    let entries = root
        .get("bookmarks")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("{BOOKMARKS_PATH} is missing a \"bookmarks\" array"))?;
    Ok(entries
        .iter()
        .filter(|entry| to_safe_url(&text(entry, "url")).is_some())
        .enumerate()
        .map(|(index, entry)| {
            let url = text(entry, "url");
            let id = text(entry, "id");
            let title = text(entry, "title");
            Bookmark {
                id: if id.is_empty() {
                    format!("bookmark-{index}")
                } else {
                    id
                },
                title: if title.is_empty() { url.clone() } else { title },
                tags: entry
                    .get("tags")
                    .and_then(Value::as_array)
                    .map(|tags| {
                        tags.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default(),
                created_at: text(entry, "createdAt"),
                updated_at: text(entry, "updatedAt"),
                use_count: entry
                    .get("useCount")
                    .and_then(Value::as_f64)
                    .filter(|count| count.is_finite() && *count > 0.0)
                    .map_or(0, |count| count.floor() as u64),
                last_used_at: text(entry, "lastUsedAt"),
                pinned: entry.get("pinned") == Some(&Value::Bool(true)),
                url,
            }
        })
        .collect())
}

/// Ranks a title prefix above a title substring, then tags, then the URL. Case-insensitive; an
/// empty query keeps the file's order (REF `searchBookmarks`).
pub fn search_bookmarks<'a>(
    bookmarks: &'a [Bookmark],
    query: &str,
    limit: usize,
) -> Vec<&'a Bookmark> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return bookmarks.iter().take(limit).collect();
    }
    let mut scored: Vec<(u8, usize, &Bookmark)> = bookmarks
        .iter()
        .enumerate()
        .filter_map(|(index, b)| {
            let title = b.title.to_lowercase();
            let score = if title.starts_with(&needle) {
                0
            } else if title.contains(&needle) {
                1
            } else if b.tags.iter().any(|t| t.to_lowercase().contains(&needle)) {
                2
            } else if b.url.to_lowercase().contains(&needle) {
                3
            } else {
                return None;
            };
            Some((score, index, b))
        })
        .collect();
    scored.sort_by_key(|(score, index, _)| (*score, *index));
    scored.into_iter().take(limit).map(|(_, _, b)| b).collect()
}

fn subtitle(b: &Bookmark) -> String {
    if b.tags.is_empty() {
        b.url.clone()
    } else {
        let tags: Vec<String> = b.tags.iter().map(|t| format!("#{t}")).collect();
        format!("{}  {}", b.url, tags.join(" "))
    }
}

/// One row: `url` set, no `actions` (the host opens it itself), no `score` (the host ranks).
fn item(b: &Bookmark) -> Item {
    Item {
        subtitle: Some(subtitle(b)),
        url: Some(b.url.clone()),
        recent: true,
        ..Item::new(item_id(MODE, &b.id), &b.title)
    }
}

/// The row whose Tab runs the repo code search for `query`.
fn search_offer(query: &str) -> Item {
    Item {
        subtitle: Some("⇥ searches the code of the repository".into()),
        children: true,
        ..Item::new(
            item_id(MODE, &format!("{SEARCH_PREFIX}{query}")),
            format!("Search the repo for “{query}”"),
        )
    }
}

/// Fetches the file; a 304 only restamps what is cached, a missing file is no bookmarks.
fn refresh(
    gh: &Client,
    known: Option<Stamped<Vec<Bookmark>>>,
    now: u64,
) -> Result<Stamped<Vec<Bookmark>>, String> {
    let etag = known.as_ref().and_then(|k| k.etag.clone());
    Ok(match gh.read(BOOKMARKS_PATH, etag.as_deref())? {
        Read::NotModified => match known {
            Some(k) => Stamped {
                fetched_at: now,
                ..k
            },
            None => return Err("GitHub answered 304 without a cached copy".into()),
        },
        Read::Missing => Stamped::new(gh.repo(), now, None, Vec::new()),
        Read::Found { content, etag, .. } => Stamped::new(gh.repo(), now, etag, parse(&content)?),
    })
}

/// Cache first: only a missing or other-repo cache waits on GitHub.
fn load(cx: &Cx, gh: Client) -> Result<Vec<Bookmark>, String> {
    let repo = gh.repo().to_string();
    let now = cx.now_ms();
    let file = cx.env.cache_file(CACHE_FILE);
    let (stamped, _) = cached(&file, &repo, now, TTL_MS, move |known| {
        refresh(&gh, known, now)
    })?;
    Ok(stamped.value)
}

/// For the main search: the cache when it is for this repo (stale = refreshed behind), else
/// nothing now and a fetch on a background thread for the next keystroke.
fn load_main(cx: &Cx, gh: Client) -> Vec<Bookmark> {
    let file = cx.env.cache_file(CACHE_FILE);
    let usable = crate::cache::read_json::<Stamped<Vec<Bookmark>>>(&file)
        .is_some_and(|c| c.is_for(gh.repo()));
    if usable {
        return load(cx, gh).unwrap_or_default();
    }
    let cx = cx.clone();
    std::thread::spawn(move || {
        if let Err(e) = load(&cx, gh) {
            eprintln!("bookmark fetch failed: {e}");
        }
    });
    Vec::new()
}

struct Bookmarks;

/// Dispatch entry (`plugin::modes_table`).
pub fn new() -> Box<dyn KMode> {
    Box::new(Bookmarks)
}

impl KMode for Bookmarks {
    fn query(&self, cx: &Cx, req: &Req, q: &Query) -> Result<(), String> {
        let typed = q.text.trim();
        // The unprefixed search without text has nothing to rank.
        if q.main && typed.is_empty() {
            req.items(Vec::new(), false);
            return Ok(());
        }
        let all = if q.main {
            // Main search: never an error row, never a wait on GitHub.
            let Ok(gh) = cx.gh() else {
                req.items(Vec::new(), false);
                return Ok(());
            };
            load_main(cx, gh)
        } else {
            load(cx, cx.gh()?)?
        };
        let mut items = Vec::new();
        if q.main {
            items.push(search_offer(typed));
        }
        let room = MAX_ITEMS - items.len();
        if all.len() <= room {
            items.extend(all.iter().map(item));
        } else {
            // Too many for one answer: keep the best by REF ranking.
            items.extend(search_bookmarks(&all, typed, room).into_iter().map(item));
        }
        let empty = all
            .is_empty()
            .then(|| "No bookmarks yet: the kaihuman console syncs them".to_string());
        req.items_full(items, false, false, empty);
        Ok(())
    }

    fn children(&self, cx: &Cx, req: &Req, rest: &str) -> Result<(), String> {
        let query = rest
            .strip_prefix(SEARCH_PREFIX)
            .ok_or("nothing below this bookmark")?;
        let hits = cx.gh()?.search(query)?;
        let items = hits
            .into_iter()
            .map(|h| Item {
                subtitle: Some(h.path.clone()),
                url: Some(h.url),
                ..Item::new(item_id(MODE, &format!("hit:{}", h.path)), h.name)
            })
            .collect();
        req.items_full(
            items,
            false,
            false,
            Some(format!("No repo matches for “{query}”")),
        );
        Ok(())
    }

    /// Replays a recent bookmark (`default`): opens its URL.
    fn action(&self, cx: &Cx, req: &Req, act: &Act) -> Result<(), String> {
        if act.action != "default" {
            return Err(format!("unknown action {}", act.action));
        }
        let id = act.item.as_deref().ok_or("no bookmark chosen")?;
        let all = load(cx, cx.gh()?)?;
        let b = all
            .iter()
            .find(|b| b.id == id)
            .ok_or_else(|| "That bookmark is gone".to_string())?;
        cx.effect(Effect::OpenUrl { url: b.url.clone() });
        req.done(None);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bookmark(title: &str, url: &str, tags: &[&str]) -> Bookmark {
        Bookmark {
            id: title.into(),
            title: title.into(),
            url: url.into(),
            tags: tags.iter().map(|t| t.to_string()).collect(),
            created_at: "now".into(),
            updated_at: "now".into(),
            use_count: 0,
            last_used_at: String::new(),
            pinned: false,
        }
    }

    fn titles(found: &[&Bookmark]) -> Vec<String> {
        found.iter().map(|b| b.title.clone()).collect()
    }

    fn sample() -> Vec<Bookmark> {
        vec![
            bookmark("Zulip", "https://zulip.example/", &["chat"]),
            bookmark("Vitest guide", "https://vitest.dev/guide", &["testing"]),
            bookmark(
                "Guide to nothing",
                "https://example.com/vitest-mention",
                &[],
            ),
        ]
    }

    // REF bookmarks.test.ts
    #[test]
    fn keeps_the_file_order_for_an_empty_query() {
        let b = sample();
        assert_eq!(
            titles(&search_bookmarks(&b, "  ", 20)),
            ["Zulip", "Vitest guide", "Guide to nothing"]
        );
    }

    #[test]
    fn ranks_a_title_prefix_above_a_substring_tags_and_the_url() {
        let b = sample();
        assert_eq!(
            titles(&search_bookmarks(&b, "vitest", 20)),
            ["Vitest guide", "Guide to nothing"]
        );
        assert_eq!(
            titles(&search_bookmarks(&b, "guide", 20)),
            ["Guide to nothing", "Vitest guide"]
        );
        assert_eq!(titles(&search_bookmarks(&b, "chat", 20)), ["Zulip"]);
    }

    #[test]
    fn drops_what_matches_nothing_and_honours_the_limit() {
        let b = sample();
        assert!(search_bookmarks(&b, "nonexistent", 20).is_empty());
        assert_eq!(
            titles(&search_bookmarks(&b, "guide", 1)),
            ["Guide to nothing"]
        );
    }

    // REF bookmarks.rs tests
    #[test]
    fn reads_every_field_and_fills_the_gaps_like_the_extension() {
        let parsed = parse(
            r#"{"bookmarks":[
                {"id":"b1","title":"Example","url":"https://example.com/","tags":["dev",3],
                 "createdAt":"c","updatedAt":"u","useCount":2.7,"lastUsedAt":"l","pinned":true},
                {"url":"http://untitled.example/","useCount":-1,"pinned":"yes"}
            ]}"#,
        )
        .unwrap();
        assert_eq!(
            parsed[0],
            Bookmark {
                id: "b1".into(),
                title: "Example".into(),
                url: "https://example.com/".into(),
                tags: vec!["dev".into()],
                created_at: "c".into(),
                updated_at: "u".into(),
                use_count: 2,
                last_used_at: "l".into(),
                pinned: true,
            }
        );
        assert_eq!(parsed[1].id, "bookmark-1");
        assert_eq!(parsed[1].title, "http://untitled.example/");
        assert_eq!(parsed[1].use_count, 0);
        assert!(!parsed[1].pinned);
    }

    #[test]
    fn drops_entries_that_could_not_be_opened_safely() {
        let parsed = parse(
            r#"{"bookmarks":[{"url":"javascript:alert(1)"},{"url":"file:///etc/passwd"},{"title":"no url"}]}"#,
        )
        .unwrap();
        assert!(parsed.is_empty());
    }

    #[test]
    fn an_empty_file_is_no_bookmarks_and_a_broken_one_an_error() {
        assert_eq!(parse("  \n").unwrap(), Vec::new());
        assert!(parse("{").unwrap_err().contains("not valid JSON"));
        assert!(parse("{}").unwrap_err().contains("missing"));
    }

    #[test]
    fn rows_carry_a_url_and_no_score_with_stable_ids() {
        let b = bookmark(
            "Vitest guide",
            "https://vitest.dev/guide",
            &["testing", "js"],
        );
        let i = item(&b);
        assert_eq!(i.id, "bookmarks:Vitest guide");
        assert_eq!(i.url.as_deref(), Some("https://vitest.dev/guide"));
        assert_eq!(i.score, None);
        assert!(i.actions.is_empty() && i.host_enter() && !i.children);
        assert_eq!(
            i.subtitle.as_deref(),
            Some("https://vitest.dev/guide  #testing #js")
        );
        assert_eq!(
            item(&bookmark("A", "https://a.example/", &[]))
                .subtitle
                .unwrap(),
            "https://a.example/"
        );
    }

    #[test]
    fn the_search_offer_opens_children_for_its_query() {
        let o = search_offer("needle: x");
        assert!(o.children && o.url.is_none() && o.copy.is_none());
        assert_eq!(o.id, "bookmarks:search:needle: x");
        assert!(o.title.contains("needle: x"));
    }
}
