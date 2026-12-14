//! `kh status`: the backend and how it was chosen; GitHub: also the token source. Owner: T0.

use palette_kaihuman::error::KhError;

use crate::ctx::{Backend, Ctx};

#[derive(Debug, clap::Args)]
pub struct Args {}

pub fn run(cx: &Ctx, _args: Args) -> Result<(), KhError> {
    let backend = cx.backend()?;
    let mut v = backend.to_json();
    match &backend {
        Backend::Local { .. } => {
            v["commit"] = cx.git_commit().into();
        }
        Backend::Github { .. } => {
            v["api"] = cx.env.api.clone().into();
            v["token"] = super::auth::token_source(cx).into();
        }
    }
    v["dry_run"] = cx.g.dry_run.into();
    cx.out.object(&v);
    Ok(())
}
