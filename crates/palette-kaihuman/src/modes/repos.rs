//! Mode `r`: your GitHub repositories, most opened first (eee counts), with 12 sub-pages.
//!
//! Port of REF `actions.ts` (`githubRepoItems`, `GITHUB_REPO_VIEWS`) and REF `repos.rs`
//! (counts file, ranking). Item ids: `repos:<owner>/<name>` (children: `…/<path>`); the default
//! action opens the page with the `open_url` effect.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use palette_core::proto::{Effect, Item};

use crate::config::is_repo_name;
use crate::gh::client::{Client, UserRepo};
use crate::plugin::{Act, Cx, KMode, Query, Req, item_id};

/// A repository's pages on GitHub (title, path).
pub const REPO_VIEWS: [(&str, &str); 12] = [
    ("Issues", "/issues"),
    ("Pull requests", "/pulls"),
    ("Actions", "/actions"),
    ("Releases", "/releases"),
    ("Discussions", "/discussions"),
    ("Commits", "/commits/HEAD"),
    ("Branches", "/branches"),
    ("Tags", "/tags"),
    ("Wiki", "/wiki"),
    ("Projects", "/projects"),
    ("Insights", "/pulse"),
    ("Settings", "/settings"),
];

/// `$EEE_COUNTS_FILE`, else `~/.config/eee/counts`.
pub fn counts_file(cx: &Cx) -> PathBuf {
    std::env::var_os("EEE_COUNTS_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| cx.env.home.join(".config/eee/counts"))
}

/// `owner/repo  count` per line; the count is the last field.
pub fn parse_counts(text: &str) -> Vec<(String, u64)> {
    text.lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let (name, count) = (fields.first()?, fields.last()?.parse().ok()?);
            (fields.len() >= 2 && is_repo_name(name)).then(|| (name.to_string(), count))
        })
        .collect()
}

/// Most opened first (then by name), then GitHub's order; each repo once.
pub fn ranked(
    mut counts: Vec<(String, u64)>,
    github: Vec<UserRepo>,
) -> Vec<(String, Option<String>)> {
    counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let descriptions: HashMap<String, Option<String>> = github
        .iter()
        .map(|r| (r.full_name.clone(), r.description.clone()))
        .collect();
    let mut listed = HashSet::new();
    counts
        .into_iter()
        .map(|(n, _)| n)
        .chain(github.into_iter().map(|r| r.full_name))
        .filter(|n| listed.insert(n.clone()))
        .map(|n| {
            let d = descriptions.get(&n).cloned().flatten();
            (n, d)
        })
        .collect()
}

/// A client for `/user/repos` (no repository needed; any chosen one is only a placeholder).
pub(crate) fn user_client(cx: &Cx) -> Result<Client, String> {
    let repo = cx.settings().repo().unwrap_or_else(|| "none/none".into());
    cx.gh_for(&repo)
}

/// The ranked repositories (shared by `r` and `g`).
pub(crate) fn ranked_repos(cx: &Cx) -> Result<Vec<(String, Option<String>)>, String> {
    let github = user_client(cx)?.user_repos()?;
    let counts = std::fs::read_to_string(counts_file(cx))
        .map(|t| parse_counts(&t))
        .unwrap_or_default();
    Ok(ranked(counts, github))
}

/// `owner/name` and the rest (`/issues`, empty for the repo itself) of an item rest.
pub(crate) fn split_repo(rest: &str) -> Option<(&str, &str)> {
    let first = rest.find('/')?;
    let end = rest[first + 1..]
        .find('/')
        .map_or(rest.len(), |i| first + 1 + i);
    let (repo, path) = rest.split_at(end);
    is_repo_name(repo).then_some((repo, path))
}

struct Repos;

/// Dispatch entry (`plugin::modes_table`).
pub fn new() -> Box<dyn KMode> {
    Box::new(Repos)
}

impl KMode for Repos {
    fn query(&self, cx: &Cx, req: &Req, _q: &Query) -> Result<(), String> {
        let items = ranked_repos(cx)?
            .into_iter()
            .map(|(name, d)| {
                let mut i = Item::new(item_id("repos", &name), name);
                i.subtitle = Some(d.unwrap_or_default());
                i.children = true;
                i
            })
            .collect();
        req.items(items, false);
        Ok(())
    }

    fn children(&self, _cx: &Cx, req: &Req, item: &str) -> Result<(), String> {
        let (repo, path) = split_repo(item).ok_or("not a repository")?;
        if !path.is_empty() {
            return Err("nothing below this item".into());
        }
        let items = REPO_VIEWS
            .iter()
            .map(|(title, path)| {
                Item::new(
                    item_id("repos", &format!("{repo}{path}")),
                    format!("{repo} · {title}"),
                )
            })
            .collect();
        req.items(items, false);
        Ok(())
    }

    fn action(&self, cx: &Cx, req: &Req, act: &Act) -> Result<(), String> {
        let item = act.item.as_deref().ok_or("no item")?;
        let (repo, path) = split_repo(item).ok_or("not a repository")?;
        cx.effect(Effect::OpenUrl {
            url: format!("https://github.com/{repo}{path}"),
        });
        req.done(None);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(name: &str, d: Option<&str>) -> UserRepo {
        UserRepo {
            full_name: name.into(),
            description: d.map(str::to_string),
        }
    }

    #[test]
    fn reads_counts_and_skips_what_is_no_repo() {
        let text = "urbanisierung/e-invoice 11\no/r   3\nbroken\n../x 4\no/nocount x\n";
        assert_eq!(
            parse_counts(text),
            vec![
                ("urbanisierung/e-invoice".to_string(), 11),
                ("o/r".to_string(), 3)
            ]
        );
    }

    #[test]
    fn most_opened_first_then_github_order_once_each() {
        let counts = vec![("o/b".into(), 2), ("o/a".into(), 2), ("o/c".into(), 9)];
        let github = vec![
            repo("o/z", None),
            repo("o/a", Some("A")),
            repo("o/y", Some("Y")),
        ];
        let got: Vec<(String, Option<String>)> = ranked(counts, github);
        let want: Vec<(String, Option<String>)> = [
            ("o/c", None),
            ("o/a", Some("A")),
            ("o/b", None),
            ("o/z", None),
            ("o/y", Some("Y")),
        ]
        .iter()
        .map(|(n, d)| (n.to_string(), d.map(str::to_string)))
        .collect();
        assert_eq!(got, want);
    }

    #[test]
    fn splits_repo_and_page() {
        assert_eq!(split_repo("o/r"), Some(("o/r", "")));
        assert_eq!(
            split_repo("o/r/commits/HEAD"),
            Some(("o/r", "/commits/HEAD"))
        );
        assert_eq!(split_repo("nope"), None);
        assert_eq!(REPO_VIEWS.len(), 12);
    }
}
