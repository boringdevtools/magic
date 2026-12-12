//! Mode `id`: the repository's ideas (`.kh/ideas/<slug>.md`).
//!
//! Port of REF `palette/ideas.ts` and the backend's `ideas.rs` / `list_ideas` / `save_idea`.
//! With nothing typed it lists the open ideas, most recently active first (Enter opens one in the
//! console). Typing searches all of them as `kaihuman ideas find` does and offers **New idea: …**
//! for a title no idea has yet; `<slug>: <text>` offers **Log on <slug>: …** instead. Both write as
//! `human`.
//!
//! Items: `ideas:idea:<slug>` (url), `ideas:new:<title>`, `ideas:log:<slug>:<text>` (Enter =
//! action `default`). The folder is listed on every query (a write goes over the version listed,
//! so it must be current); only files whose blob sha changed are read again (cache
//! `ideas.json`).

use std::collections::HashSet;

use jiff::Zoned;
use palette_core::proto::Item;
use serde::{Deserialize, Serialize};

use crate::cache::{read_json, write_json};
use crate::error::KhError;
use crate::formats::ideas::{
    IDEAS_FOLDER, Idea, IdeaEdit, IdeaRef, IdeaSlug, NewIdea, OPEN_IDEA_STATUSES, find_ideas,
    idea_activity, idea_slug_of, new_idea, parse_idea,
};
use crate::gh::client::{Client, Read};
use crate::gh::paths::console_file_url;
use crate::ops::{Ctx as OpCtx, ideas as ops_ideas};
use crate::plugin::{Act, Cx, KMode, Query, Req, item_id};
use crate::store::gh::GhStore;

const MODE: &str = "ideas";

/// What the palette writes as the author: the person typing, not an agent.
pub const IDEA_AUTHOR: &str = "human";

/// One idea file as listed.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct IdeaFile {
    pub path: String,
    pub sha: String,
    pub text: String,
}

#[derive(Debug, Default, Deserialize, Serialize)]
struct IdeaCache {
    repo: String,
    files: Vec<IdeaFile>,
}

/// A listed idea, parsed.
#[derive(Clone)]
pub struct Listed {
    pub slug: IdeaSlug,
    pub idea: Idea,
    pub file: IdeaFile,
    pub url: String,
}

/// What is typed in `id`: nothing, a log line for a known slug, or words to search or name.
#[derive(Debug, PartialEq, Eq)]
pub enum IdeaQuery {
    List,
    Log { slug: String, text: String },
    Search(String),
}

/// `palette-sync: tried CRDTs` is a log line only when `palette-sync` is an idea already.
pub fn parse_idea_query(query: &str, known: &HashSet<String>) -> IdeaQuery {
    let text = query.trim();
    if text.is_empty() {
        return IdeaQuery::List;
    }
    // `^([^\s:]+):\s*(\S[\s\S]*)$`
    if let Some((head, tail)) = text.split_once(':')
        && !head.is_empty()
        && !head.chars().any(char::is_whitespace)
    {
        let rest = tail.trim_start();
        let slug = head.to_lowercase();
        if !rest.is_empty() && known.contains(&slug) {
            return IdeaQuery::Log {
                slug,
                text: rest.to_string(),
            };
        }
    }
    IdeaQuery::Search(text.to_string())
}

fn is_listed_file(kind: &str, path: &str) -> bool {
    kind == "file" && idea_slug_of(path).is_some()
}

/// Every idea: the unchanged ones from the cache, the rest read from GitHub. Writes the cache.
fn fetch(cx: &Cx, gh: &Client) -> Result<Vec<IdeaFile>, String> {
    let file = cx.env.cache_file("ideas.json");
    let known = read_json::<IdeaCache>(&file)
        .filter(|c| c.repo == gh.repo())
        .map(|c| c.files)
        .unwrap_or_default();
    let mut files = Vec::new();
    for entry in gh.folder(IDEAS_FOLDER)? {
        let path = format!("{IDEAS_FOLDER}/{}", entry.name);
        if !is_listed_file(&entry.kind, &path) {
            continue;
        }
        if let Some(hit) = known.iter().find(|f| f.path == path && f.sha == entry.sha) {
            files.push(hit.clone());
        } else if let Read::Found { content, sha, .. } = gh.read(&path, None)? {
            files.push(IdeaFile {
                path,
                sha,
                text: content,
            });
        }
    }
    let cache = IdeaCache {
        repo: gh.repo().to_string(),
        files: files.clone(),
    };
    if let Err(e) = write_json(&file, &cache) {
        eprintln!("could not cache the ideas: {e}");
    }
    Ok(files)
}

fn listed(gh: &Client, files: Vec<IdeaFile>) -> Vec<Listed> {
    files
        .into_iter()
        .filter_map(|file| {
            let slug = idea_slug_of(&file.path)?;
            Some(Listed {
                idea: parse_idea(&file.text),
                url: console_file_url(&file.path, gh.repo()),
                slug,
                file,
            })
        })
        .collect()
}

fn now_zoned(cx: &Cx) -> Zoned {
    jiff::Timestamp::from_millisecond(cx.now_ms() as i64)
        .unwrap_or_default()
        .to_zoned(jiff::tz::TimeZone::system())
}

fn idea_item(l: &Listed) -> Item {
    let mut item = Item::new(
        item_id(MODE, &format!("idea:{}", l.slug.as_str())),
        &l.idea.title,
    );
    let parts = [
        Some(l.idea.status.as_str()),
        Some(l.slug.as_str()),
        l.idea.product.as_deref(),
    ];
    item.subtitle = Some(
        parts
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · "),
    );
    item.url = Some(l.url.clone());
    item
}

/// Newest activity first; ideas with none last, by slug.
fn by_activity<'a>(ideas: &[&'a Listed], now: &Zoned) -> Vec<&'a Listed> {
    let mut keyed: Vec<(i64, &Listed)> = ideas
        .iter()
        .map(|l| (idea_activity(&l.idea, now).last_at.unwrap_or(-1), *l))
        .collect();
    keyed.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.slug.as_str().cmp(b.1.slug.as_str()))
    });
    keyed.into_iter().map(|(_, l)| l).collect()
}

/// Keeps the order the plugin chose (the host would otherwise fuzzy-rank).
fn ranked(items: Vec<Item>) -> Vec<Item> {
    let n = items.len();
    items
        .into_iter()
        .enumerate()
        .map(|(i, mut item)| {
            item.score = Some((n - i) as f64);
            item
        })
        .collect()
}

/// What `id` lists for `query` (REF `ideaItems`).
pub fn idea_items(ideas: &[Listed], query: &str, now: &Zoned) -> Vec<Item> {
    let known: HashSet<String> = ideas.iter().map(|l| l.slug.as_str().to_string()).collect();
    let items = match parse_idea_query(query, &known) {
        IdeaQuery::List => {
            let open: Vec<&Listed> = ideas
                .iter()
                .filter(|l| OPEN_IDEA_STATUSES.contains(&l.idea.status))
                .collect();
            by_activity(&open, now).into_iter().map(idea_item).collect()
        }
        IdeaQuery::Log { slug, text } => match ideas.iter().find(|l| l.slug.as_str() == slug) {
            Some(l) => {
                let mut log = Item::new(
                    item_id(MODE, &format!("log:{slug}:{text}")),
                    format!("Log on {slug}: {text}"),
                );
                log.subtitle = Some(l.idea.title.clone());
                vec![log, idea_item(l)]
            }
            None => Vec::new(),
        },
        IdeaQuery::Search(text) => {
            let wanted = text.to_lowercase();
            let exact = ideas
                .iter()
                .any(|l| l.slug.as_str() == wanted || l.idea.title.to_lowercase() == wanted);
            let refs: Vec<IdeaRef> = ideas
                .iter()
                .map(|l| IdeaRef {
                    slug: l.slug.clone(),
                    idea: l.idea.clone(),
                })
                .collect();
            let found: Vec<Item> = find_ideas(&refs, &text)
                .into_iter()
                .filter_map(|r| ideas.iter().find(|l| l.slug == r.slug))
                .map(idea_item)
                .collect();
            if exact {
                found
            } else {
                let mut new = Item::new(
                    item_id(MODE, &format!("new:{text}")),
                    format!("New idea: {text}"),
                );
                new.subtitle = Some("Creates it as a seed in .kh/ideas/".into());
                std::iter::once(new).chain(found).collect()
            }
        }
    };
    ranked(items)
}

pub struct Ideas;

/// Dispatch entry (`plugin::modes_table`).
pub fn new() -> Box<dyn KMode> {
    Box::new(Ideas)
}

fn rejected(slug: &str, update: bool) -> String {
    if update {
        format!("The idea {slug} changed since it was listed — open it again and retry")
    } else {
        format!("There is an idea {slug} already")
    }
}

impl KMode for Ideas {
    fn query(&self, cx: &Cx, req: &Req, q: &Query) -> Result<(), String> {
        let gh = cx.gh()?;
        let ideas = listed(&gh, fetch(cx, &gh)?);
        req.items(idea_items(&ideas, &q.text, &now_zoned(cx)), false);
        Ok(())
    }

    fn action(&self, cx: &Cx, req: &Req, act: &Act) -> Result<(), String> {
        let item = act.item.as_deref().unwrap_or("");
        let gh = cx.gh()?;
        let edit = IdeaEdit {
            now: now_zoned(cx),
            author: IDEA_AUTHOR.into(),
        };
        let store = GhStore::new(cx.gh()?);
        let mut octx = OpCtx::new(&store, edit.now.clone());
        match (act.action.as_str(), item.split_once(':')) {
            ("default", Some(("new", title))) => {
                let ideas = listed(&gh, fetch(cx, &gh)?);
                let made = new_idea(
                    &NewIdea {
                        title: title.into(),
                        ..NewIdea::default()
                    },
                    &edit,
                )
                .map_err(|e| e.to_string())?;
                let slug = made.slug.as_str();
                // The backend would refuse it too; this says what to do instead.
                if ideas.iter().any(|l| l.slug == made.slug) {
                    return Err(format!(
                        "There is an idea {slug} already — “{slug}: …” logs on it"
                    ));
                }
                if idea_slug_of(&made.path).is_none() {
                    return Err(format!("Refusing to write {}", made.path));
                }
                octx.message = Some(format!(
                    "kaihuman: idea {slug} — new via the desktop palette"
                ));
                ops_ideas::new(
                    &octx,
                    &ops_ideas::New {
                        text: title.into(),
                        by: IDEA_AUTHOR.into(),
                        ..Default::default()
                    },
                )
                .map_err(|e| match e {
                    KhError::Conflict(_) => rejected(slug, false),
                    e => e.to_string(),
                })?;
                req.done(Some(format!("New idea {slug}")));
                Ok(())
            }
            ("default", Some(("log", rest))) => {
                let (slug, text) = rest
                    .split_once(':')
                    .ok_or_else(|| format!("unknown idea log {rest}"))?;
                let ideas = listed(&gh, fetch(cx, &gh)?);
                let found = ideas
                    .iter()
                    .find(|l| l.slug.as_str() == slug)
                    .ok_or_else(|| format!("There is no idea {slug}"))?;
                octx.message = Some(format!(
                    "kaihuman: idea {slug} — update via the desktop palette"
                ));
                ops_ideas::log(&octx, found.slug.as_str(), text, IDEA_AUTHOR).map_err(
                    |e| match e {
                        KhError::Conflict(_) => rejected(slug, true),
                        e => e.to_string(),
                    },
                )?;
                req.done(Some(format!("Logged on {slug}")));
                Ok(())
            }
            _ => Err(format!("unknown action {} on {item}", act.action)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::ideas::{NewIdea, log_idea, new_idea};

    fn known(slugs: &[&str]) -> HashSet<String> {
        slugs.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_what_is_typed() {
        let k = known(&["palette-sync"]);
        let log = |text: &str| IdeaQuery::Log {
            slug: "palette-sync".into(),
            text: text.into(),
        };
        let search = |t: &str| IdeaQuery::Search(t.into());
        for (query, want) in [
            ("", IdeaQuery::List),
            ("   ", IdeaQuery::List),
            ("palette-sync: tried CRDTs", log("tried CRDTs")),
            ("Palette-Sync:tried", log("tried")),
            ("  palette-sync:   spaced out  ", log("spaced out")),
            ("palette-sync:", search("palette-sync:")),
            ("palette-sync:   ", search("palette-sync:")),
            ("other: tried", search("other: tried")),
            ("palette sync: tried", search("palette sync: tried")),
            (": tried", search(": tried")),
            ("a: b: c", search("a: b: c")),
            ("sync", search("sync")),
        ] {
            assert_eq!(parse_idea_query(query, &k), want, "{query:?}");
        }
        assert_eq!(
            parse_idea_query("palette-sync: a: b", &k),
            log("a: b"),
            "later colons stay in the text"
        );
    }

    fn listed_idea(title: &str, now: &Zoned, notes: &[(&str, &Zoned)]) -> Listed {
        let edit = IdeaEdit {
            now: now.clone(),
            author: "claude".into(),
        };
        let made = new_idea(
            &NewIdea {
                title: title.into(),
                ..NewIdea::default()
            },
            &edit,
        )
        .unwrap();
        let mut text = made.content;
        for (note, at) in notes {
            let edit = IdeaEdit {
                now: (*at).clone(),
                author: "claude".into(),
            };
            text = log_idea(&text, note, &edit).unwrap();
        }
        Listed {
            idea: parse_idea(&text),
            url: format!("u/{}", made.slug.as_str()),
            file: IdeaFile {
                path: made.path,
                sha: "s".into(),
                text,
            },
            slug: made.slug,
        }
    }

    fn at(ms: i64) -> Zoned {
        jiff::Timestamp::from_millisecond(ms)
            .unwrap()
            .to_zoned(jiff::tz::TimeZone::UTC)
    }

    #[test]
    fn lists_by_activity_then_slug_and_searches_with_a_new_offer() {
        let day = 86_400_000;
        let now = at(1_700_000_000_000);
        let ideas = [
            listed_idea("Beta", &at(1_700_000_000_000 - 3 * day), &[]),
            listed_idea("Alpha", &at(1_700_000_000_000 - 3 * day), &[]),
            listed_idea("Gamma", &at(1_700_000_000_000 - day), &[]),
        ];
        let titles = |q: &str| -> Vec<String> {
            idea_items(&ideas, q, &now)
                .into_iter()
                .map(|i| i.title)
                .collect()
        };
        assert_eq!(titles(""), ["Gamma", "Alpha", "Beta"]);
        assert_eq!(titles("alp"), ["New idea: alp", "Alpha"]);
        assert_eq!(titles("Alpha"), ["Alpha"]);
        assert_eq!(titles("alpha: more"), ["Log on alpha: more", "Alpha"]);
        assert_eq!(titles("nope: more"), ["New idea: nope: more"]);
    }
}
