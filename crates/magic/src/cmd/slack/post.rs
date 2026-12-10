//! reply / react / read (session A).
use anyhow::{Result, bail};
use clap::Args;

#[derive(Args)]
pub struct ReplyArgs {}
#[derive(Args)]
pub struct ReactArgs {}
#[derive(Args)]
pub struct ReadArgs {}

pub fn reply(_a: ReplyArgs) -> Result<()> {
    bail!("slack reply: not implemented yet")
}
pub fn react(_a: ReactArgs) -> Result<()> {
    bail!("slack react: not implemented yet")
}
pub fn read(_a: ReadArgs) -> Result<()> {
    bail!("slack read: not implemented yet")
}
