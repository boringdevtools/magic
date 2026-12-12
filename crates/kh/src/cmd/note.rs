//! `kh note`: quick notes at the top of `<app>/dump.md`. Owner: C1 (docs/plans/kh-cli-plan.md).

use palette_kaihuman::error::KhError;
use palette_kaihuman::ops::notes;

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// Prepend `- YYYY-MM-DD <text>` to dump.md
    Add {
        #[arg(required = true, num_args = 1..)]
        text: Vec<String>,
    },
    /// The notes, newest first
    List {
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    match args.cmd {
        Verb::Add { text } => {
            let o = notes::add(&cx.op(&*store)?, &text.join(" "))?;
            cx.out.outcome(&o);
        }
        Verb::List { limit } => {
            let items: Vec<_> = notes::list(&*store, limit)?
                .into_iter()
                .map(|n| serde_json::to_value(n).unwrap_or_default())
                .collect();
            cx.out.list(&items, &["line", "date", "text"]);
        }
    }
    Ok(())
}
