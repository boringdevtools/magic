//! Use cases of `kh` and the palette: one function per UI action,
//! `(&Ctx, input) -> Result<Outcome, KhError>` (kh plan section 1.1). Content changes go through
//! `Store::edit` / `edit_many` as pure `old -> new` functions, so a conflict re-applies them.
//! Frozen after T0: `Ctx`, `Outcome` and the module list (owners: kh-cli-plan section 7).

pub mod bookmarks;
pub mod business_base;
pub mod business_docs;
pub mod commands;
pub mod consumption;
pub mod csv;
pub mod dashboard;
pub mod dumps;
pub mod events;
pub mod files;
pub mod habits;
pub mod ideas;
pub mod kb;
pub mod log;
pub mod notes;
pub mod prompts;
pub mod read_later;
pub mod rss;
pub mod settings;
pub mod share;
pub mod sheet;
pub mod stocks;
pub mod streams;
pub mod time;
pub mod timezones;
pub mod todos;
pub mod travel;
pub mod vacation;
pub mod wiki;

use serde::Serialize;

use crate::store::{Commit, Store};

/// What every op gets: the store, the moment it runs, the `--message` override.
pub struct Ctx<'a> {
    pub store: &'a dyn Store,
    /// Now, in the zone dates are read in (`today()` and due dates use it).
    pub now: jiff::Zoned,
    /// `--message`: replaces the op's own commit message.
    pub message: Option<String>,
}

impl<'a> Ctx<'a> {
    pub fn new(store: &'a dyn Store, now: jiff::Zoned) -> Self {
        Ctx {
            store,
            now,
            message: None,
        }
    }

    pub fn today(&self) -> jiff::civil::Date {
        self.now.date()
    }

    /// The commit message: `--message` if given, else `default`.
    pub fn message(&self, default: impl Into<String>) -> String {
        self.message.clone().unwrap_or_else(|| default.into())
    }
}

/// The result object of a write (`{"ok":true,"action":…,"path":…,"id":…,"commit":…}`) or of a
/// read that answers one object; `data` holds op-specific fields, flattened.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Outcome {
    pub ok: bool,
    /// `<noun>.<verb>`, e.g. `todo.add`.
    pub action: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Commit sha; absent when nothing was committed (local without `--commit`, dry run, no-op).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// Every path the write touched (several for moves).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    #[serde(flatten)]
    pub data: serde_json::Map<String, serde_json::Value>,
}

impl Outcome {
    pub fn new(action: impl Into<String>) -> Self {
        Outcome {
            ok: true,
            action: action.into(),
            ..Self::default()
        }
    }

    /// Takes sha and paths from a commit (first path = `path` unless set).
    pub fn committed(mut self, c: &Commit) -> Self {
        self.commit = c.sha.clone();
        self.paths = c.paths.clone();
        if self.path.is_none() {
            self.path = c.paths.first().cloned();
        }
        self
    }

    pub fn path(mut self, p: impl Into<String>) -> Self {
        self.path = Some(p.into());
        self
    }

    pub fn id(mut self, id: impl Into<String>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn with(mut self, key: &str, value: impl Into<serde_json::Value>) -> Self {
        self.data.insert(key.into(), value.into());
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outcome_serializes_flat_and_skips_empty() {
        let c = Commit {
            sha: Some("abc".into()),
            paths: vec!["a.md".into(), "b.md".into()],
        };
        let o = Outcome::new("todo.move")
            .committed(&c)
            .id("t1")
            .with("n", 2);
        assert_eq!(
            serde_json::to_string(&o).unwrap(),
            r#"{"ok":true,"action":"todo.move","path":"a.md","id":"t1","commit":"abc","paths":["a.md","b.md"],"n":2}"#
        );
        let none = Outcome::new("x").committed(&Commit::default());
        assert_eq!(
            serde_json::to_string(&none).unwrap(),
            r#"{"ok":true,"action":"x"}"#
        );
    }

    #[test]
    fn message_override() {
        let s = crate::store::mem::MemStore::new();
        let mut cx = Ctx::new(&s, jiff::Zoned::now());
        assert_eq!(cx.message("a"), "a");
        cx.message = Some("b".into());
        assert_eq!(cx.message("a"), "b");
    }
}
