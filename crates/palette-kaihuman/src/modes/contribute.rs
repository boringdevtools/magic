//! Mode: contribute.
//!
//! Owner: T4.6 (docs/plans/palette-3-plan.md). Stub from M0.

use palette_core::proto::Contribute;

use crate::plugin::Cx;

/// `ready.contribute` (link tools from `.kh/command-palette.settings.json`).
pub fn ready(_cx: &Cx) -> Option<Contribute> {
    None
}
