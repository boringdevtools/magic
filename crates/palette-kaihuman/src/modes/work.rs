//! Mode: work.
//!
//! Owner: T4.8 (docs/plans/palette-3-plan.md). Stub from M0.

use crate::plugin::{KMode, Stub};

/// Dispatch entry (`plugin::modes_table`).
pub fn new() -> Box<dyn KMode> {
    Box::new(Stub("github-work"))
}
