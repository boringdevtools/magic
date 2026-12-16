//! `magic changes` (`cg`): git changes TUI. Plan: `docs/plans/changes-plan.md`.
#![allow(dead_code)]

pub mod git;
pub mod parse;
pub mod repo;

pub fn run(_args: Vec<String>) -> anyhow::Result<()> {
    anyhow::bail!("changes: not implemented yet")
}
