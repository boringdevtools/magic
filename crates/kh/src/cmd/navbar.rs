//! `kh navbar`: Console navbar items (key `navbar` of `.kh/.dashboard.config.json`).

use palette_kaihuman::error::KhError;
use palette_kaihuman::formats::dashboard::NAVBAR_IDS;
use palette_kaihuman::ops::dashboard as ops;

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Option<Verb>,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// The items shown (the default set when the file has no `navbar`); the default verb
    Show,
    /// Set the items, in order
    Set {
        /// dashboard files board tasks shortcuts wiki knowledge actionLog ideas business graph commits
        #[arg(required = true, value_parser = clap::builder::PossibleValuesParser::new(NAVBAR_IDS))]
        ids: Vec<String>,
    },
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    match args.cmd.unwrap_or(Verb::Show) {
        Verb::Show => cx.out.object(&ops::navbar_show(&op)?),
        Verb::Set { ids } => cx.out.outcome(&ops::navbar_set(&op, &ids)?),
    }
    Ok(())
}
