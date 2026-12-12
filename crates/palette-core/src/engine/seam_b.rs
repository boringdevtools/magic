//! Lane B hooks (docs/plans/palette-7-plan.md section 2 task 7): actions panel and split
//! preview. `state.rs` calls them (call sites frozen by lane 0); lane B1 fills the bodies and
//! [`BState`]. Every body here is a no-op, so the engine behaves as before. A signature change =
//! a one-line request to the parent session.
//!
//! A child module of `state` (declared there with `#[path]`), so it sees the engine's private
//! fields.

use std::time::Instant;

use super::Engine;
use crate::engine::keys::Command;
use crate::proto::PluginMsg;

/// Lane B engine state (panel, pending preview); lane B adds fields.
#[derive(Debug, Default)]
pub(super) struct BState {}

impl Engine {
    /// First look at every key (the open panel eats keys). `Some(used)` ends the key.
    pub(super) fn b_key(&mut self, c: Command) -> Option<bool> {
        let _ = c;
        None
    }

    /// The palette hides: close the panel, drop the pending preview.
    pub(super) fn b_reset(&mut self) {}

    /// After every rebuild of the visible window (selection may have moved).
    pub(super) fn b_selection_changed(&mut self) {}

    /// A `preview` answer (`msg` is `PluginMsg::Preview` with this `id`).
    pub(super) fn b_preview_answer(&mut self, id: u64, msg: PluginMsg) {
        let _ = (id, msg);
    }

    /// When lane B next needs `b_poll` (preview settle timer); never while hidden.
    pub(super) fn b_deadline(&self) -> Option<Instant> {
        None
    }

    /// Called from `poll_at` before the answers are pumped.
    pub(super) fn b_poll(&mut self, now: Instant) {
        let _ = now;
    }
}
