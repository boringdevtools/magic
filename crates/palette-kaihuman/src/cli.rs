//! `plugin run kaihuman -- ...` commands.
//!
//! Owner: T4.9 (docs/plans/palette-3-plan.md). Stub from M0.

use crate::plugin::{CliReq, Cx, Req};

/// `cli` request handler.
pub fn run(_cx: &Cx, _req: &Req, cli: &CliReq) -> Result<(), String> {
    Err(format!(
        "kaihuman: {} is not implemented yet",
        cli.argv.first().map(String::as_str).unwrap_or("")
    ))
}

/// Follow-up `action` named `cli-…` (a prompt sent while answering a `cli` request).
pub fn action(_cx: &Cx, _req: &Req, act: &crate::plugin::Act) -> Result<(), String> {
    Err(format!("kaihuman: unknown action {}", act.action))
}
