//! Engine: prefix grammar, keys, mode stack, prompt flow, ranking, window, recents, help.
//!
//! Owner: T1.1 (docs/plans/palette-3-plan.md). Module list frozen after M0.

pub mod help;
pub mod keys;
pub mod prefix;
pub mod rank;
pub mod recents;
pub mod state;
pub mod window;
// Plan palette-7: lane 0 seams (`state.rs` declares `seam_a`, `seam_b` as its children so they
// see its private fields); the modules below are owned by lane A (alias .. root) and lane B
// (panel, preview), empty until those lanes land.
pub mod alias;
pub mod fallback;
pub mod frecency;
pub mod idmap;
pub mod panel;
pub mod pins;
pub mod preview;
pub mod root;
