//! The global actions of the kaihuman plugin: Add a note…, Switch repository…, Sync now, Open the
//! console. Never queried; the host routes an `action` without a mode prefix here, with the full
//! item id (`note:<path>`, `repo:<owner/name>`).
//!
//! Port of REF `palette/actions.ts` (`noteTargets`, `repoChoices`, `repoActions`) and the backend's
//! `fetch_quick_notes`, `DUMP_NOTE`, `GET_REPOS`, `SET_REPO`, `SYNC_NOW`, `OPEN_URL`.
//!
//! - `note` → items `note:<path>` (`.lifeos/dump.md` + the dashboard's quick notes); Enter =
//!   `default` → a prompt (the widget's own for an entry file, else one `Note` line), answered by
//!   `note-add`.
//! - `switch-repo` → items `repo:<owner/name>`; Enter = `default` sets it.
//! - `sync-now`, `open-console`, `login` (console login, URL row first).
//!
//! Not ported (browser only): pinned tab groups, importing the browser's bookmarks. The DeepL key
//! is T2.6's.

use palette_core::proto::{Effect, Item, PromptStep, StepKind};

use super::files::{add_entry, answers, entry_kind_of, prompt_steps};
use crate::config::{Settings, is_repo_name};
use crate::gh::client::Read;
use crate::gh::paths::{CONSOLE_URL, is_entry_path, is_note_path};
use crate::ops::files as ops_files;
use crate::plugin::{Act, Cx, KMode, Query, Req};

/// The default dump, always offered.
const DUMP: &str = ".lifeos/dump.md";
const DASHBOARD_CONFIG: &str = ".lifeos/.dashboard.config.json";

pub struct Actions;

/// Dispatch entry (`plugin::modes_table`).
pub fn new() -> Box<dyn KMode> {
    Box::new(Actions)
}

/// The quick-note files the console's dashboard config lists; none when there is no config (or
/// no access to it, like the extension).
fn quick_notes(cx: &Cx) -> Vec<String> {
    let Ok(gh) = cx.gh() else { return Vec::new() };
    let Ok(Read::Found { content, .. }) = gh.read(DASHBOARD_CONFIG, None) else {
        return Vec::new();
    };
    serde_json::from_str::<serde_json::Value>(&content)
        .ok()
        .and_then(|config| config.pointer("/files/quickNotes").cloned())
        .and_then(|notes| serde_json::from_value::<Vec<String>>(notes).ok())
        .unwrap_or_default()
}

/// Targets for a note: the default dump, then the quick-note files, each once.
fn note_paths(quick: Vec<String>) -> Vec<String> {
    let mut paths = vec![DUMP.to_string()];
    for p in quick {
        if !paths.contains(&p) {
            paths.push(p);
        }
    }
    paths
}

fn note_step() -> PromptStep {
    PromptStep {
        name: "a0".into(),
        label: "Note".into(),
        kind: StepKind::Text,
        placeholder: None,
        value: None,
        choices: Vec::new(),
        word: None,
    }
}

fn repo_items(settings: &Settings) -> Vec<Item> {
    let current = settings.repo().unwrap_or_default();
    settings
        .known_repos()
        .into_iter()
        .map(|name| {
            let mut item = Item::new(format!("repo:{name}"), &name);
            item.subtitle = Some(if name == current { "current" } else { "" }.into());
            item
        })
        .collect()
}

impl KMode for Actions {
    fn query(&self, _cx: &Cx, req: &Req, _q: &Query) -> Result<(), String> {
        req.items(Vec::new(), false);
        Ok(())
    }

    fn action(&self, cx: &Cx, req: &Req, act: &Act) -> Result<(), String> {
        let item = act.item.as_deref().unwrap_or("");
        match (act.action.as_str(), item.split_once(':')) {
            ("note", _) => {
                let items = note_paths(quick_notes(cx))
                    .into_iter()
                    .map(|path| Item::new(format!("note:{path}"), path))
                    .collect();
                req.items(items, false);
                Ok(())
            }
            ("default", Some(("note", path))) => {
                let steps = match entry_kind_of(path) {
                    Some(kind) => prompt_steps(kind),
                    None => vec![note_step()],
                };
                req.prompt(
                    &format!("Add to {path}"),
                    "note-add",
                    Some(item.into()),
                    steps,
                );
                Ok(())
            }
            ("note-add", Some(("note", path))) => {
                let given = answers(&act.inputs);
                // A widget's file takes an entry the way its widget adds one.
                if let Some(kind) = entry_kind_of(path) {
                    if !is_entry_path(path) {
                        return Err(format!("Refusing to write {path}"));
                    }
                    add_entry(cx, path, kind, &given)?;
                } else {
                    let note = given.first().map(String::as_str).unwrap_or("");
                    if note.trim().is_empty() {
                        return Err("Nothing to add".into());
                    }
                    if !is_note_path(path) {
                        return Err(format!("Refusing to write to {path}"));
                    }
                    let line = format!("- {}", note.trim());
                    super::run_op(cx, |o| ops_files::append_lines(o, path, &line, true))?;
                }
                req.done(Some(format!("Added to {path}")));
                Ok(())
            }
            ("switch-repo", _) => {
                req.items(repo_items(&Settings::load(&cx.env)), false);
                Ok(())
            }
            ("default", Some(("repo", name))) => {
                if !is_repo_name(name) {
                    return Err(format!("{name} is not an owner/name repository"));
                }
                let mut settings = Settings::load(&cx.env);
                settings.use_repo(name, cx.now_ms());
                // Caches name their repo, so they invalidate themselves on the next read.
                settings.save(&cx.env)?;
                req.done(Some(format!("Now using {name}")));
                Ok(())
            }
            ("sync-now", _) => {
                // Not logged in (no token or no repository): nothing to sync, not an error.
                let Ok(gh) = cx.gh() else {
                    req.done(Some("Nothing to sync — log in first".into()));
                    return Ok(());
                };
                gh.can_read_repo()?;
                // Ignore the hourly budget: what is cached is read again on the next query.
                let _ = std::fs::remove_file(cx.env.cache_file("ideas.json"));
                req.done(Some("Synced with GitHub".into()));
                Ok(())
            }
            ("open-console", _) => {
                req.effect(Effect::OpenUrl {
                    url: CONSOLE_URL.into(),
                });
                req.done(Some("Opening the console".into()));
                Ok(())
            }
            ("login", _) => {
                // Waits for the console callback (minutes); the host exempts nothing here, so
                // the first row (the URL) goes out at once and keeps the request alive.
                let toast = crate::auth::login::console_login_req(cx, req)?;
                req.done(Some(toast));
                Ok(())
            }
            _ => Err(format!("unknown action {}", act.action)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_targets_start_with_the_dump_and_have_no_repeats() {
        assert_eq!(note_paths(vec![]), [DUMP]);
        assert_eq!(
            note_paths(vec!["a.todos.md".into(), DUMP.into(), "a.todos.md".into()]),
            [DUMP, "a.todos.md"]
        );
    }

    #[test]
    fn repo_choices_mark_the_current_one() {
        let mut s = Settings::default();
        s.use_repo("o/a", 1);
        s.use_repo("o/b", 2);
        let items = repo_items(&s);
        assert_eq!(items[0].subtitle.as_deref(), Some(""));
        assert_eq!(items[1].subtitle.as_deref(), Some("current"));
        assert_eq!(items[1].id, "repo:o/b");
    }
}
