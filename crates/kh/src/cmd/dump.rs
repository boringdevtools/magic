//! `kh dump`: braindumps in .kh/braindumps. Owner: C2 (docs/plans/kh-cli-plan.md).

use palette_kaihuman::error::KhError;
use palette_kaihuman::ops::dumps;
use palette_kaihuman::ops::ideas::DEFAULT_AUTHOR;

use super::kb::text_arg;
use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// Braindumps, newest first
    List,
    /// One braindump with its text
    Show { id: String },
    /// Save a new braindump (text from stdin without arguments)
    New { text: Vec<String> },
    /// Delete a braindump (needs --yes without a terminal)
    Rm { id: String },
    /// Make an idea from a braindump (the dump stays)
    Promote {
        id: String,
        /// Author of the idea's first log entry
        #[arg(long, default_value = DEFAULT_AUTHOR)]
        by: String,
    },
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    match args.cmd {
        Verb::List => cx.out.list(&dumps::list(&op)?, &["id", "title", "lines"]),
        Verb::Show { id } => cx.out.object(&dumps::show(&op, &id)?),
        Verb::New { text } => cx.out.outcome(&dumps::new(&op, &text_arg(cx, &text)?)?),
        Verb::Rm { id } => {
            dumps::show(&op, &id)?;
            cx.confirm(&format!("delete braindump {id}"))?;
            cx.out.outcome(&dumps::rm(&op, &id)?);
        }
        Verb::Promote { id, by } => cx.out.outcome(&dumps::promote(&op, &id, &by)?),
    }
    Ok(())
}
