//! Mode: braindumps (`d`).
//!
//! Owner: T4.10 (docs/plans/palette-3-plan.md). Stub from M0.

use crate::plugin::{KMode, Stub};

/// Dispatch entry (`plugin::modes_table`).
pub fn new() -> Box<dyn KMode> {
    Box::new(Stub("braindumps"))
}
