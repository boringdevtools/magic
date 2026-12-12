//! `kh business`: Business: status, attention, reminders, profile, enable, check, csv, export. Owner: D1 (docs/plans/kh-cli-plan.md). Stub until then.

use palette_kaihuman::error::KhError;

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[arg(trailing_var_arg = true, allow_hyphen_values = true, hide = true)]
    pub rest: Vec<String>,
}

pub fn run(_cx: &Ctx, _args: Args) -> Result<(), KhError> {
    Err(super::not_implemented("business"))
}
