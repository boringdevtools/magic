//! Token setup and identity (session A).
use anyhow::{Result, bail};
use clap::Args;

#[derive(Args)]
pub struct AuthArgs {
    /// login | status | manifest | logout
    pub action: String,
}

pub fn run(_a: AuthArgs) -> Result<()> {
    bail!("slack auth: not implemented yet")
}
