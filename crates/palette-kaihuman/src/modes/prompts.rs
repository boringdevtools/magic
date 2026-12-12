//! Mode: prompts (`p`).
//!
//! Owner: T4.6 (docs/plans/palette-3-plan.md). Port of REF `prompts.rs` (find + fetch the
//! `*.prompts.md` files, 5 min cache) and the `>p` items of `actions.ts` (`promptItems`).
//! [`repo_files`] is shared with `commands.rs` (same cache pattern, other suffix and file).

use serde::{Deserialize, Serialize};

use palette_core::proto::{Effect, Item};

use crate::cache::{Stamped, cached};
use crate::formats::prompts::{Prompt, parse_prompts};
use crate::gh::client::{Client, Read, TreeEntry};
use crate::plugin::{Act, Cx, KMode, Query, Req, item_id};

/// A cache younger than this answers on its own; an older one is refreshed behind the answer.
pub const TTL_MS: u64 = 5 * 60 * 1000;
const MODE: &str = "prompts";

/// One file of the repo, raw.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct RepoFile {
    pub path: String,
    pub content: String,
}

/// Every blob in a tree listing whose name ends in `suffix` (case-insensitive).
pub fn file_paths(tree: &[TreeEntry], suffix: &str) -> Vec<String> {
    tree.iter()
        .filter(|e| e.kind == "blob" && e.path.to_lowercase().ends_with(suffix))
        .map(|e| e.path.clone())
        .collect()
}

/// One tree listing to find the files, then one read per file.
fn fetch(gh: &Client, suffix: &str) -> Result<Vec<RepoFile>, String> {
    let mut files = Vec::new();
    for path in file_paths(&gh.tree()?, suffix) {
        if let Read::Found { content, .. } = gh.read(&path, None)? {
            files.push(RepoFile { path, content });
        }
    }
    Ok(files)
}

/// The repo's files ending in `suffix`, cache first (`cache_name` in the cache dir): a stale
/// cache answers and is refreshed behind it; only a missing or other-repo one waits.
pub(crate) fn repo_files(
    cx: &Cx,
    gh: Client,
    suffix: &'static str,
    cache_name: &str,
) -> Result<Vec<RepoFile>, String> {
    let repo = gh.repo().to_string();
    let now = cx.now_ms();
    let (stamped, _) = cached(
        &cx.env.cache_file(cache_name),
        &repo,
        now,
        TTL_MS,
        move |_known: Option<Stamped<Vec<RepoFile>>>| {
            Ok(Stamped::new(gh.repo(), now, None, fetch(&gh, suffix)?))
        },
    )?;
    Ok(stamped.value)
}

/// `#tag … first non-blank line`.
pub(crate) fn subtitle(tags: &[String], text: &str) -> String {
    let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    tags.iter()
        .map(|t| format!("#{t}"))
        .chain(std::iter::once(first.to_string()))
        .collect::<Vec<_>>()
        .join(" ")
}

/// `(path, prompt)` for every prompt of every file, in file order.
fn all_prompts(files: &[RepoFile]) -> Vec<(&str, usize, Prompt)> {
    files
        .iter()
        .flat_map(|f| {
            parse_prompts(&f.content)
                .into_iter()
                .enumerate()
                .map(|(i, p)| (f.path.as_str(), i, p))
        })
        .collect()
}

fn item(path: &str, index: usize, p: &Prompt) -> Item {
    Item {
        subtitle: Some(subtitle(&p.tags, &p.body)),
        copy: Some(p.body.clone()),
        recent: true,
        ..Item::new(item_id(MODE, &format!("{path}:{index}")), &p.title)
    }
}

struct Prompts;

/// Dispatch entry (`plugin::modes_table`).
pub fn new() -> Box<dyn KMode> {
    Box::new(Prompts)
}

impl KMode for Prompts {
    fn query(&self, cx: &Cx, req: &Req, _q: &Query) -> Result<(), String> {
        let files = repo_files(cx, cx.gh()?, ".prompts.md", "prompts.json")?;
        if files.is_empty() {
            return Err("No .prompts.md files in this repository yet".into());
        }
        let items = all_prompts(&files)
            .iter()
            .map(|(path, i, p)| item(path, *i, p))
            .collect();
        req.items_full(
            items,
            false,
            false,
            Some("No prompts in the .prompts.md files yet".into()),
        );
        Ok(())
    }

    /// Replays a recent prompt (`default`): copies its body.
    fn action(&self, cx: &Cx, req: &Req, act: &Act) -> Result<(), String> {
        if act.action != "default" {
            return Err(format!("unknown action {}", act.action));
        }
        let rest = act.item.as_deref().ok_or("no prompt chosen")?;
        let (path, index) = rest
            .rsplit_once(':')
            .and_then(|(p, i)| Some((p, i.parse::<usize>().ok()?)))
            .ok_or("unknown prompt")?;
        let files = repo_files(cx, cx.gh()?, ".prompts.md", "prompts.json")?;
        let body = files
            .iter()
            .filter(|f| f.path == path)
            .find_map(|f| parse_prompts(&f.content).into_iter().nth(index))
            .ok_or("That prompt is gone")?
            .body;
        cx.effect(Effect::Copy {
            text: body,
            keep: false,
            secret: false,
        });
        req.done(Some("Copied".into()));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, kind: &str) -> TreeEntry {
        TreeEntry {
            path: path.into(),
            kind: kind.into(),
            sha: None,
        }
    }

    // REF prompts.rs tests
    #[test]
    fn keeps_only_matching_blobs() {
        let tree = [
            entry("ai/useful.prompts.md", "blob"),
            entry("ai/Other.PROMPTS.md", "blob"),
            entry("notes.md", "blob"),
            entry("dir.prompts.md", "tree"),
        ];
        assert_eq!(
            file_paths(&tree, ".prompts.md"),
            ["ai/useful.prompts.md", "ai/Other.PROMPTS.md"]
        );
        let tree = [
            entry("ops.commands.md", "blob"),
            entry("a.prompts.md", "blob"),
        ];
        assert_eq!(file_paths(&tree, ".commands.md"), ["ops.commands.md"]);
    }

    // REF actions.test.ts: "lists the prompts of every prompts file, copying the body"
    #[test]
    fn lists_the_prompts_of_every_file_copying_the_body() {
        let files = vec![
            RepoFile {
                path: "a.prompts.md".into(),
                content: "## Commit #git\n\nWrite it.\nThen stop.".into(),
            },
            RepoFile {
                path: "b/c.prompts.md".into(),
                content: "## Review\nLook closely.".into(),
            },
        ];
        let items: Vec<Item> = all_prompts(&files)
            .iter()
            .map(|(p, i, pr)| item(p, *i, pr))
            .collect();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].id, "prompts:a.prompts.md:0");
        assert_eq!(items[0].title, "Commit");
        assert_eq!(items[0].subtitle.as_deref(), Some("#git Write it."));
        assert_eq!(items[0].copy.as_deref(), Some("Write it.\nThen stop."));
        assert_eq!(items[1].id, "prompts:b/c.prompts.md:0");
        assert_eq!(items[1].subtitle.as_deref(), Some("Look closely."));
        assert!(items.iter().all(|i| i.host_enter() && i.score.is_none()));
    }
}
