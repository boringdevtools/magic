//! Polling engine and cursors (session B).
use anyhow::{Result, bail};
use clap::Args;

#[derive(Args)]
pub struct WatchArgs {}

pub fn run(_a: WatchArgs) -> Result<()> {
    bail!("slack watch: not implemented yet")
}
