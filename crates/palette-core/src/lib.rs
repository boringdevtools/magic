//! magic palette core: protocol, manifest, engine, built-in modes, effects and plugin host.
//! UI-free and musl-safe; `magic` links it for `palette query`, marketplace and lint.
//! Plan: docs/plans/palette-3-plan.md. Module list frozen after M0 (plan rule 2).

pub mod claude_conf;
pub mod engine;
pub mod fx;
pub mod github;
pub mod host;
pub mod link;
pub mod manage;
pub mod manifest;
pub mod model;
pub mod modes;
pub mod paths;
pub mod proto;
pub mod settings;
pub mod sock;
pub mod theme;
