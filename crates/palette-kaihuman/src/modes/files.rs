//! Mode `f`: the repository's todo lists, action logs, events, prompts and commands; open one in
//! the console or add an entry, as its widget does.
//!
//! Port of REF `palette/entries.ts` + `fileChoices` / `entryFileItems` (`actions.ts`) and the
//! backend's `entries.rs` / `list_entry_files` / `read_entry_file` / `write_entry_file`.
//!
//! Items: `files:file:<path>` (children: open / add), `files:open:<path>`, `files:add:<path>`.
//! Enter on a file shows the two choices; Enter on `add` asks the prompts, then the action
//! `add` (item `files:add:<path>`, answers in `inputs` as `a0`, `a1`, …) writes the entry.

use std::collections::BTreeMap;

use palette_core::proto::{Item, PromptStep, StepKind};

use crate::error::KhError;
use crate::formats::dates::today;
use crate::gh::client::TreeEntry;
use crate::gh::paths::{ENTRY_SUFFIXES, console_file_url, is_entry_path};
use crate::ops::{
    Ctx as OpCtx, Outcome, commands as ops_commands, events as ops_events, log as ops_log,
    prompts as ops_prompts, todos as ops_todos,
};
use crate::plugin::{Act, Cx, KMode, Query, Req, item_id};

const MODE: &str = "files";

/// One prompt: its label and an optional initial value.
pub type PromptSpec = (&'static str, Option<fn() -> String>);

/// What one kind of file asks and how it adds the answers (REF `EntryKind`).
pub struct EntryKind {
    pub suffix: &'static str,
    /// “a todo”, “an event”: as the Add action names it.
    pub entry: &'static str,
    /// `(label, initial value)`; asked in order.
    pub prompts: &'static [PromptSpec],
    /// Adds the answers to the file through the `kh` op for that kind (`Err` is shown).
    pub add: fn(&OpCtx, &str, &[String]) -> Result<Outcome, KhError>,
}

fn general() -> String {
    "general".into()
}

fn answer(answers: &[String], i: usize) -> &str {
    answers.get(i).map(String::as_str).unwrap_or("")
}

fn some(s: &str) -> Option<&str> {
    Some(s).filter(|s| !s.trim().is_empty())
}

/// The files the palette can add to (same order as REF `ENTRY_KINDS`).
pub static ENTRY_KINDS: [EntryKind; 5] = [
    EntryKind {
        suffix: ".todos.md",
        entry: "a todo",
        prompts: &[("What needs to be done? #tags", None)],
        add: |cx, path, a| {
            ops_todos::add(
                cx,
                &ops_todos::AddInput {
                    text: answer(a, 0).into(),
                    list: Some(path.into()),
                    ..Default::default()
                },
            )
        },
    },
    EntryKind {
        suffix: ".actionlog.md",
        entry: "an action",
        prompts: &[("What happened? #tags", None)],
        add: |cx, path, a| ops_log::add(cx, answer(a, 0), &[], Some(path), None),
    },
    EntryKind {
        suffix: ".events.csv",
        entry: "an event",
        prompts: &[
            ("Name", None),
            ("Type — general or birthday", Some(general)),
            ("Start date (YYYY-MM-DD)", Some(today)),
            ("End date (YYYY-MM-DD) — empty for one day", None),
        ],
        add: |cx, path, a| {
            ops_events::add(
                cx,
                path,
                &ops_events::NewEvent {
                    name: answer(a, 0),
                    r#type: some(answer(a, 1)),
                    start: answer(a, 2),
                    end: some(answer(a, 3)),
                },
            )
        },
    },
    EntryKind {
        suffix: ".prompts.md",
        entry: "a prompt",
        prompts: &[("Title #tags", None), ("Prompt", None)],
        add: |cx, path, a| ops_prompts::add(cx, answer(a, 0), &[], answer(a, 1), Some(path)),
    },
    EntryKind {
        suffix: ".commands.md",
        entry: "a command",
        prompts: &[
            ("Title #tags", None),
            ("Command — {{name}} for a parameter", None),
        ],
        add: |cx, path, a| ops_commands::add(cx, answer(a, 0), &[], answer(a, 1), "", Some(path)),
    },
];

/// The kind a path's name says it is, if the palette can add to it.
pub fn entry_kind_of(path: &str) -> Option<&'static EntryKind> {
    let lower = path.to_lowercase();
    ENTRY_KINDS.iter().find(|k| lower.ends_with(k.suffix))
}

/// The prompt of an Add action: steps `a0`, `a1`, … (initial values evaluated now).
pub fn prompt_steps(kind: &EntryKind) -> Vec<PromptStep> {
    kind.prompts
        .iter()
        .enumerate()
        .map(|(i, (label, initial))| PromptStep {
            name: format!("a{i}"),
            label: (*label).into(),
            kind: StepKind::Text,
            placeholder: None,
            value: initial.map(|f| f()),
            choices: Vec::new(),
            word: None,
        })
        .collect()
}

/// The answers of a finished prompt, in step order (`a0`, `a1`, … up to the first gap).
pub fn answers(inputs: &BTreeMap<String, String>) -> Vec<String> {
    (0..)
        .map_while(|i| inputs.get(&format!("a{i}")).cloned())
        .collect()
}

/// Adds the entry through the `kh` op of its kind, over the version in the repository: a change
/// made in the console meanwhile is re-applied or fails, never overwritten. A file not there yet
/// is created.
pub fn add_entry(cx: &Cx, path: &str, kind: &EntryKind, answers: &[String]) -> Result<(), String> {
    super::run_op(cx, |o| (kind.add)(o, path, answers)).map(|_| ())
}

/// Every such blob of a tree listing, sorted by path.
pub fn entry_file_paths(tree: &[TreeEntry]) -> Vec<String> {
    let mut paths: Vec<String> = tree
        .iter()
        .filter(|e| {
            e.kind == "blob"
                && ENTRY_SUFFIXES
                    .iter()
                    .any(|s| e.path.to_lowercase().ends_with(s))
        })
        .map(|e| e.path.clone())
        .collect();
    paths.sort();
    paths.dedup();
    paths
}

fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// What can be done with an entry file: open it in the console, or add an entry as its widget
/// does (REF `fileChoices`). Empty for any other file.
pub fn file_choices(path: &str, repo: &str) -> Vec<Item> {
    let Some(kind) = entry_kind_of(path) else {
        return Vec::new();
    };
    let mut open = Item::new(
        item_id(MODE, &format!("open:{path}")),
        format!("Open {} in Kaihuman", name_of(path)),
    );
    open.subtitle = Some(path.into());
    open.url = Some(console_file_url(path, repo));
    let mut add = Item::new(
        item_id(MODE, &format!("add:{path}")),
        format!("Add {}…", kind.entry),
    );
    add.subtitle = Some(path.into());
    vec![open, add]
}

pub struct Files;

/// Dispatch entry (`plugin::modes_table`).
pub fn new() -> Box<dyn KMode> {
    Box::new(Files)
}

impl KMode for Files {
    fn query(&self, cx: &Cx, req: &Req, _q: &Query) -> Result<(), String> {
        let gh = cx.gh()?;
        let paths = entry_file_paths(&gh.tree()?);
        if paths.is_empty() {
            return Err("No todo lists, action logs, events, prompts or commands yet".into());
        }
        let items = paths
            .iter()
            .map(|path| {
                let mut item = Item::new(item_id(MODE, &format!("file:{path}")), name_of(path));
                item.subtitle = Some(path.clone());
                item.children = true;
                item
            })
            .collect();
        req.items(items, false);
        Ok(())
    }

    fn children(&self, cx: &Cx, req: &Req, item: &str) -> Result<(), String> {
        let path = item
            .strip_prefix("file:")
            .ok_or_else(|| format!("nothing below {item}"))?;
        req.items(file_choices(path, &cx.repo()?), false);
        Ok(())
    }

    fn action(&self, cx: &Cx, req: &Req, act: &Act) -> Result<(), String> {
        let item = act.item.as_deref().unwrap_or("");
        match (act.action.as_str(), item.split_once(':')) {
            ("default", Some(("file", path))) => {
                req.items(file_choices(path, &cx.repo()?), false);
                Ok(())
            }
            ("default", Some(("add", path))) => {
                let kind = writable(path)?;
                req.prompt(
                    &format!("Add {} to {}", kind.entry, name_of(path)),
                    "add",
                    Some(item_id(MODE, item)),
                    prompt_steps(kind),
                );
                Ok(())
            }
            ("add", Some(("add", path))) => {
                let kind = writable(path)?;
                add_entry(cx, path, kind, &answers(&act.inputs))?;
                req.done(Some(format!("Added {} to {path}", kind.entry)));
                Ok(())
            }
            _ => Err(format!("unknown action {} on {item}", act.action)),
        }
    }
}

/// The kind of a path the plugin may write (the allowlist `is_entry_path`).
fn writable(path: &str) -> Result<&'static EntryKind, String> {
    if !is_entry_path(path) {
        return Err(format!("Refusing to write {path}"));
    }
    entry_kind_of(path).ok_or_else(|| format!("Refusing to write {path}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::entries::{
        ActionLogEntryInput, EventInput, TodoEntry, add_action_log_entry, add_command_entry,
        add_event_entry, add_prompt_entry, add_todo_entry,
    };
    use crate::store::mem::MemStore;

    fn blob(path: &str, kind: &str) -> TreeEntry {
        TreeEntry {
            path: path.into(),
            kind: kind.into(),
            sha: None,
        }
    }

    #[test]
    fn lists_only_files_the_palette_adds_to_sorted() {
        let tree = [
            blob("work/Inbox.TODOS.md", "blob"),
            blob("a.events.csv", "blob"),
            blob("notes.md", "blob"),
            blob("folder.todos.md", "tree"),
        ];
        assert_eq!(
            entry_file_paths(&tree),
            ["a.events.csv", "work/Inbox.TODOS.md"]
        );
    }

    #[test]
    fn the_kind_is_read_from_the_name_ignoring_case() {
        for (path, entry) in [
            ("a/X.TODOS.md", "a todo"),
            ("l.actionlog.md", "an action"),
            ("e.events.csv", "an event"),
            ("p.prompts.md", "a prompt"),
            ("c.commands.md", "a command"),
        ] {
            assert_eq!(entry_kind_of(path).map(|k| k.entry), Some(entry), "{path}");
        }
        assert!(entry_kind_of("notes.md").is_none());
    }

    #[test]
    fn answers_stop_at_the_first_gap() {
        let inputs: BTreeMap<String, String> = [("a0", "x"), ("a1", ""), ("a3", "z")]
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .into();
        assert_eq!(answers(&inputs), ["x", ""]);
    }

    fn ctx(store: &MemStore) -> OpCtx<'_> {
        OpCtx::new(store, "2026-03-04T10:20:30+00:00[UTC]".parse().unwrap())
    }

    const NOW_MS: i64 = 1_772_619_630_000; // 2026-03-04T10:20:30Z

    fn add(store: &MemStore, path: &str, a: &[&str]) -> Result<Outcome, KhError> {
        let a: Vec<String> = a.iter().map(|s| s.to_string()).collect();
        (entry_kind_of(path).unwrap().add)(&ctx(store), path, &a)
    }

    /// The palette writes the bytes `kh` writes: the ops are the truth, and the formats the
    /// palette used before give the same file.
    #[test]
    fn entries_are_the_bytes_of_the_old_writers() {
        // An existing list is picked by path; the file starts empty as the entry files do.
        let s = MemStore::with(&[("a.todos.md", "")]);
        add(&s, "a.todos.md", &["Buy milk #home"]).unwrap();
        let entry = TodoEntry {
            text: "Buy milk #home".into(),
            ..TodoEntry::default()
        };
        let no_id = |t: String| t.split("::id::").next().unwrap().to_string();
        assert_eq!(
            no_id(s.text("a.todos.md").unwrap()),
            no_id(add_todo_entry("", &entry, NOW_MS).unwrap())
        );
        add(&s, "l.actionlog.md", &["Did it #x"]).unwrap();
        let entry = ActionLogEntryInput {
            description: "Did it #x".into(),
            ..ActionLogEntryInput::default()
        };
        assert_eq!(
            s.text("l.actionlog.md").unwrap(),
            add_action_log_entry("", &entry, NOW_MS).unwrap()
        );
        add(&s, "e.events.csv", &["Party", "general", "2026-05-01", ""]).unwrap();
        let ev = EventInput {
            name: "Party".into(),
            r#type: "general".into(),
            start_date: "2026-05-01".into(),
            end_date: Some(String::new()),
        };
        assert_eq!(
            s.text("e.events.csv").unwrap(),
            add_event_entry("", &ev).unwrap()
        );
        add(&s, "p.prompts.md", &["Title #t", "Body"]).unwrap();
        assert_eq!(
            s.text("p.prompts.md").unwrap(),
            add_prompt_entry("", "Title #t", &[], "Body").unwrap()
        );
        add(&s, "c.commands.md", &["Run #t", "ls {{dir}}"]).unwrap();
        assert_eq!(
            s.text("c.commands.md").unwrap(),
            add_command_entry("", "Run #t", &[], "ls {{dir}}", None).unwrap()
        );
    }

    #[test]
    fn missing_answers_are_refused() {
        let s = MemStore::new();
        for (path, a) in [
            ("e.events.csv", &[][..]),
            ("p.prompts.md", &[]),
            ("c.commands.md", &["t"]),
            ("a.todos.md", &[]),
            ("l.actionlog.md", &[]),
        ] {
            assert!(add(&s, path, a).is_err(), "{path}");
        }
        assert!(s.text("e.events.csv").is_none());
    }

    #[test]
    fn prompt_steps_are_named_in_order_with_initial_values() {
        let steps = prompt_steps(entry_kind_of("e.events.csv").unwrap());
        let names: Vec<_> = steps.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["a0", "a1", "a2", "a3"]);
        assert_eq!(steps[1].value.as_deref(), Some("general"));
        assert!(steps[0].value.is_none());
    }

    #[test]
    fn choices_exist_only_for_entry_files() {
        assert!(file_choices("notes.md", "o/r").is_empty());
        let c = file_choices("w/a.todos.md", "o/r");
        assert_eq!(c[0].id, "files:open:w/a.todos.md");
        assert_eq!(c[1].title, "Add a todo…");
    }
}
