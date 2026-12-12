//! kaihuman modes (one file each; dispatch table in `plugin.rs`). Module list frozen after M0.

pub mod actions;
pub mod bookmarks;
pub mod braindumps;
pub mod business;
pub mod capture;
pub mod commands;
pub mod contribute;
pub mod files;
pub mod github;
pub mod ideas;
pub mod prompts;
pub mod repos;
pub mod usage;
pub mod work;

use crate::error::KhError;
use crate::ops::Ctx as OpCtx;
use crate::plugin::Cx;
use crate::store::gh::GhStore;

/// Now as the ops read it: the plugin clock in the system zone.
pub(crate) fn now_zoned(cx: &Cx) -> jiff::Zoned {
    jiff::Timestamp::from_millisecond(cx.now_ms() as i64)
        .unwrap_or_default()
        .to_zoned(jiff::tz::TimeZone::system())
}

/// Runs a `kh` op against the repository on GitHub, as the palette (the writes `kh` makes).
pub(crate) fn run_op<T>(
    cx: &Cx,
    f: impl FnOnce(&OpCtx) -> Result<T, KhError>,
) -> Result<T, String> {
    let store = GhStore::new(cx.gh()?);
    f(&OpCtx::new(&store, now_zoned(cx))).map_err(|e| e.to_string())
}
