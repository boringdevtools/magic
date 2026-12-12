//! `kh todo`: Todos: lists, views, add, update, due, done, move, rm. Owner: A2 (docs/plans/kh-cli-plan.md). Stub until then.

use palette_kaihuman::error::KhError;

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[arg(trailing_var_arg = true, allow_hyphen_values = true, hide = true)]
    pub rest: Vec<String>,
}

pub fn run(_cx: &Ctx, _args: Args) -> Result<(), KhError> {
    Err(super::not_implemented("todo"))
}
