//! Mode `g`: pick a repository, then issues or pull requests, then a term; opens GitHub's search.
//!
//! Port of REF `actions.ts` (`githubSearchItems`, `githubSearchUrl`). Item ids:
//! `github:<owner>/<name>` (children) and `github:<owner>/<name>/issues|pulls` (a prompt for the
//! term; action `search` opens the URL with the `open_url` effect).

use palette_core::proto::{Effect, Item, PromptStep, StepKind};

use super::repos::{ranked_repos, split_repo};
use crate::gh::paths::form_encode;
use crate::plugin::{Act, Cx, KMode, Query, Req, item_id};

/// (path, title, GitHub search filter).
const SEARCHES: [(&str, &str, &str); 2] = [
    ("issues", "Issues", "is:issue"),
    ("pulls", "Pull requests", "is:pr"),
];

/// The repository's issues or pull requests matching `term`; no term = the plain list.
pub fn search_url(repo: &str, path: &str, term: &str) -> Option<String> {
    let (_, _, filter) = SEARCHES.iter().find(|s| s.0 == path)?;
    let base = format!("https://github.com/{repo}/{path}");
    let term = term.trim();
    Some(if term.is_empty() {
        base
    } else {
        format!("{base}?q={}", form_encode(&format!("{filter} {term}")))
    })
}

struct Github;

/// Dispatch entry (`plugin::modes_table`).
pub fn new() -> Box<dyn KMode> {
    Box::new(Github)
}

impl KMode for Github {
    fn query(&self, cx: &Cx, req: &Req, _q: &Query) -> Result<(), String> {
        let items = ranked_repos(cx)?
            .into_iter()
            .map(|(name, d)| {
                let mut i = Item::new(item_id("github", &name), name);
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
        let items = SEARCHES
            .iter()
            .map(|(p, title, _)| {
                let mut i = Item::new(item_id("github", &format!("{repo}/{p}")), *title);
                i.subtitle = Some(format!("Search the {} of {repo}", title.to_lowercase()));
                i
            })
            .collect();
        req.items(items, false);
        Ok(())
    }

    fn action(&self, cx: &Cx, req: &Req, act: &Act) -> Result<(), String> {
        let item = act.item.as_deref().ok_or("no item")?;
        let (repo, path) = split_repo(item).ok_or("not a repository")?;
        let path = path.trim_start_matches('/');
        let (_, title, _) = SEARCHES
            .iter()
            .find(|s| s.0 == path)
            .ok_or("pick issues or pull requests first")?;
        match act.action.as_str() {
            "search" => {
                let term = act.inputs.get("term").map_or("", String::as_str);
                let url = search_url(repo, path, term).ok_or("unknown search")?;
                cx.effect(Effect::OpenUrl { url });
                req.done(None);
            }
            _ => req.prompt(
                &format!("{repo} · {title}"),
                "search",
                Some(item_id("github", item)),
                vec![PromptStep {
                    name: "term".into(),
                    label: "Search term".into(),
                    kind: StepKind::Text,
                    placeholder: None,
                    value: None,
                    choices: vec![],
                    word: None,
                }],
            ),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_search_urls() {
        assert_eq!(
            search_url("o/r", "issues", "login bug").unwrap(),
            "https://github.com/o/r/issues?q=is%3Aissue+login+bug"
        );
        assert_eq!(
            search_url("o/r", "pulls", " flaky test ").unwrap(),
            "https://github.com/o/r/pulls?q=is%3Apr+flaky+test"
        );
        assert_eq!(
            search_url("o/r", "issues", "  ").unwrap(),
            "https://github.com/o/r/issues"
        );
        assert_eq!(search_url("o/r", "wiki", "x"), None);
    }
}
