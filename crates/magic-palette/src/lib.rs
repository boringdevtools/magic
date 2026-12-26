//! magic-palette: the palette daemon (layer-shell / winit shells, Blitz views). The binary in
//! `main.rs` is a thin argv switch; everything lives here so `tests/*.rs` can reach it.
//! Plan: docs/plans/palette-3-plan.md. Module list frozen after M0.

pub mod annotate;
pub mod app;
pub mod daemon;
pub mod editor_host;
pub mod mock;
pub mod query;
pub mod share_pick;
pub mod shell;
pub mod textedit;
pub mod theme_live;
pub mod ui;
