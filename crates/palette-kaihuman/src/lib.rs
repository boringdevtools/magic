//! kaihuman plugin for the magic palette: GitHub-backed notes, bookmarks, ideas, braindumps.
//! Runs as `magic-palette --plugin kaihuman` (protocol v1 over stdio, palette_core::proto).
//! Plan: docs/plans/palette-3-plan.md section 4 M4. Module list frozen after M0; kh T0 added
//! `error`, `ops`, `search`, `store` (docs/plans/kh-cli-plan.md), frozen again.

pub mod auth;
pub mod braindump;
pub mod cache;
pub mod cli;
pub mod config;
pub mod error;
pub mod formats;
pub mod gh;
pub mod modes;
pub mod native_host;
pub mod ops;
pub mod plugin;
pub mod search;
pub mod store;
