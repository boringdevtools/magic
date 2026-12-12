//! Mode: bookmarks.
//!
//! Owner: T4.6 (docs/plans/palette-3-plan.md). Stub from M0.

use crate::plugin::{KMode, Stub};

/// Dispatch entry (`plugin::modes_table`).
pub fn new() -> Box<dyn KMode> {
    Box::new(Stub("bookmarks"))
}
