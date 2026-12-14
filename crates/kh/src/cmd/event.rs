//! `kh event`: Events (*.events.csv): list, add, rm.

use palette_kaihuman::error::KhError;
use palette_kaihuman::ops::events::{self, NewEvent};

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// Events of a file (default: every *.events.csv)
    List {
        file: Option<String>,
        /// Only the next N events from today on (birthdays yearly)
        #[arg(long, value_name = "N")]
        upcoming: Option<usize>,
    },
    /// Append an event (creates the file)
    Add {
        file: String,
        name: String,
        /// First day, YYYY-MM-DD
        #[arg(long)]
        start: String,
        /// Last day (default: the start)
        #[arg(long)]
        end: Option<String>,
        /// `general` (default), `birthday` or any lower-case word
        #[arg(long = "type")]
        kind: Option<String>,
    },
    /// Remove the event with this name
    Rm {
        file: String,
        name: String,
        /// Pick one of several events with the same name
        #[arg(long)]
        start: Option<String>,
    },
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    match args.cmd {
        Verb::List { file, upcoming } => {
            let items = events::list(&op, file.as_deref(), upcoming)?;
            cx.out.list(
                &items,
                &["path", "name", "type", "start", "end", "days_until"],
            );
        }
        Verb::Add {
            file,
            name,
            start,
            end,
            kind,
        } => {
            let ev = NewEvent {
                name: &name,
                start: &start,
                end: end.as_deref(),
                r#type: kind.as_deref(),
            };
            cx.out.outcome(&events::add(&op, &file, &ev)?);
        }
        Verb::Rm { file, name, start } => {
            cx.confirm(&format!("remove event {name} from {file}"))?;
            cx.out
                .outcome(&events::rm(&op, &file, &name, start.as_deref())?);
        }
    }
    Ok(())
}
