//! Lane A hooks (docs/plans/palette-7-plan.md section 2 task 7): frecency, root search, aliases,
//! fallbacks, confirm, pins. `state.rs` calls them (call sites frozen by lane 0); lane A fills
//! the bodies and [`AState`]. Every body here is a no-op, so the engine behaves as before.
//! A signature change = a one-line request to the parent session.
//!
//! A child module of `state` (declared there with `#[path]`), so it sees the engine's private
//! fields and `Entry` / `Target`.

use super::{Engine, Entry, PromptState};
use crate::engine::keys::Command;
use crate::engine::recents::Recent;
use crate::proto::Item;

/// Lane A engine state (usage store, pins, alias table, ...); lane A adds fields.
#[derive(Debug, Default)]
pub(super) struct AState {}

/// Replaces the typed text before prefix parsing at the root (alias expansion, `=`). The cursor
/// goes to the end of `text`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Rewrite {
    pub text: String,
}

impl Engine {
    /// A `Command::Shortcut` key no item action used (Alt+1..9, pin key). `Some(true)` = used.
    pub(super) fn a_key(&mut self, c: Command) -> Option<bool> {
        let _ = c;
        None
    }

    /// Called on every text change at the root, before prefix parsing.
    pub(super) fn a_rewrite(&self, text: &str) -> Option<Rewrite> {
        let _ = text;
        None
    }

    /// Usage bonus of one item of mode `mode` (index into the engine's modes), added inside its
    /// rank tier (`Ranker::rank_bonus`). 0 = none.
    pub(super) fn a_bonus(&self, mode: usize, item: &Item) -> f32 {
        let _ = (mode, item);
        0.0
    }

    /// Rows leading the root while nothing is typed (pins, frecency order); they carry their own
    /// `row.section`.
    pub(super) fn a_root_empty(&mut self, rows: &mut Vec<Entry>) {
        let _ = rows;
    }

    /// Root rows for a typed query (modes, global actions, quicklinks), after Recent.
    pub(super) fn a_root_rows(&mut self, query: &str, rows: &mut Vec<Entry>) {
        let _ = (query, rows);
    }

    /// The fallback section (web search slot + offers). `None` = today's rows.
    pub(super) fn a_fallback(&mut self, query: &str) -> Option<Vec<Entry>> {
        let _ = query;
        None
    }

    /// Before Enter on `item` runs `action`; `true` = a confirm prompt was opened, stop here.
    pub(super) fn a_confirm(&mut self, mode: usize, item: &Item, action: &str) -> bool {
        let _ = (mode, item, action);
        false
    }

    /// `item` of `mode` was chosen (recorded unless `item.ephemeral`).
    pub(super) fn a_chosen(&mut self, mode: usize, item: &Item) {
        let _ = (mode, item);
    }

    /// The last step of a prompt was entered (`p` is already taken out of `self.prompt`).
    /// `true` = lane A handled it (its own confirm prompt): no `action` is sent and lane A
    /// resets the text and selection itself.
    pub(super) fn a_prompt_done(&mut self, p: &PromptState) -> bool {
        let _ = p;
        false
    }

    /// The text changed inside a prompt (plain digits in a choice prompt). `true` = handled,
    /// lane A rebuilt the rows itself.
    pub(super) fn a_prompt_text(&mut self) -> bool {
        false
    }

    /// Enter on a global Recent row, before it is replayed: record usage; `true` = a confirm
    /// prompt was opened, stop here.
    pub(super) fn a_recent(&mut self, r: &Recent) -> bool {
        let _ = r;
        false
    }

    /// The palette hides: write the usage file if it changed.
    pub(super) fn a_flush(&mut self) {}
}
