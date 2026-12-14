//! Mode `gw`: open issues and pull requests that wait on you.
//!
//! Port of REF `actions.ts` (`githubWorkItems`): three searches (`WorkFilter`), each item once
//! under the first search that found it. Item id `github-work:<url>`; the default action opens
//! the URL with the `open_url` effect.

use std::collections::HashSet;

use palette_core::proto::{Effect, Item};

use super::repos::user_client;
use crate::gh::client::{WorkFilter, WorkItem};
use crate::plugin::{Act, Cx, KMode, Query, Req, item_id};

/// Search order and the group each is listed under.
const GROUPS: [(WorkFilter, &str); 3] = [
    (WorkFilter::ReviewRequested, "Review requested"),
    (WorkFilter::Assigned, "Assigned to you"),
    (
        WorkFilter::Failing,
        "Your pull requests with failing checks",
    ),
];

/// Each item once, under the first group that has it.
pub fn merge(answers: Vec<Vec<WorkItem>>) -> Vec<(&'static str, WorkItem)> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for ((_, group), items) in GROUPS.iter().zip(answers) {
        for w in items {
            if seen.insert(w.url.clone()) {
                out.push((*group, w));
            }
        }
    }
    out
}

fn subtitle(w: &WorkItem) -> String {
    format!(
        "{}#{} · {} · updated {}",
        w.repo,
        w.number,
        if w.pull_request {
            "pull request"
        } else {
            "issue"
        },
        w.updated_at.chars().take(10).collect::<String>()
    )
}

struct Work;

/// Dispatch entry (`plugin::modes_table`).
pub fn new() -> Box<dyn KMode> {
    Box::new(Work)
}

impl KMode for Work {
    fn query(&self, cx: &Cx, req: &Req, _q: &Query) -> Result<(), String> {
        let client = user_client(cx)?;
        let answers: Vec<Result<Vec<WorkItem>, String>> = std::thread::scope(|s| {
            let hs: Vec<_> = GROUPS
                .iter()
                .map(|(f, _)| {
                    let c = &client;
                    s.spawn(move || c.work(*f))
                })
                .collect();
            hs.into_iter()
                .map(|h| h.join().unwrap_or_else(|_| Err("search failed".into())))
                .collect()
        });
        let answers = answers.into_iter().collect::<Result<Vec<_>, _>>()?;
        let items: Vec<Item> = merge(answers)
            .into_iter()
            .map(|(group, w)| {
                let mut i = Item::new(item_id("github-work", &w.url), w.title.clone());
                i.subtitle = Some(subtitle(&w));
                i.section = Some(group.into());
                i
            })
            .collect();
        if items.is_empty() {
            return Err("Nothing on GitHub is waiting on you".into());
        }
        req.items(items, false);
        Ok(())
    }

    fn action(&self, cx: &Cx, req: &Req, act: &Act) -> Result<(), String> {
        let url = act.item.as_deref().ok_or("no item")?;
        if !url.starts_with("https://") {
            return Err("not a GitHub link".into());
        }
        cx.effect(Effect::OpenUrl { url: url.into() });
        req.done(None);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(url: &str, pr: bool) -> WorkItem {
        WorkItem {
            repo: "o/r".into(),
            number: 1,
            title: "T".into(),
            url: url.into(),
            pull_request: pr,
            updated_at: "2026-09-24T08:00:00Z".into(),
        }
    }

    #[test]
    fn each_item_once_under_the_first_group() {
        let m = merge(vec![
            vec![w("a", true)],
            vec![w("a", true), w("b", false)],
            vec![w("c", true)],
        ]);
        let got: Vec<(&str, &str)> = m.iter().map(|(g, i)| (*g, i.url.as_str())).collect();
        assert_eq!(
            got,
            [
                ("Review requested", "a"),
                ("Assigned to you", "b"),
                ("Your pull requests with failing checks", "c")
            ]
        );
    }

    #[test]
    fn subtitle_reads_like_ref() {
        assert_eq!(
            subtitle(&w("a", true)),
            "o/r#1 · pull request · updated 2026-09-24"
        );
        assert_eq!(
            subtitle(&w("a", false)),
            "o/r#1 · issue · updated 2026-09-24"
        );
    }
}
