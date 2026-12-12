//! `kh habit`: Habits (*.habit.csv): list, show, check, uncheck.

use palette_kaihuman::error::KhError;
use palette_kaihuman::ops::habits;

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// Every *.habit.csv with streaks
    List,
    /// One habit: streaks, totals and the reached days
    Show { file: String },
    /// Mark a day reached (default today)
    Check {
        file: String,
        /// The day, YYYY-MM-DD
        #[arg(long)]
        date: Option<String>,
    },
    /// Remove a day (default today)
    Uncheck {
        file: String,
        /// The day, YYYY-MM-DD
        #[arg(long)]
        date: Option<String>,
    },
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    match args.cmd {
        Verb::List => cx.out.list(
            &habits::list(&op)?,
            &[
                "path",
                "current_streak",
                "week_streak",
                "total",
                "checked_today",
            ],
        ),
        Verb::Show { file } => cx.out.object(&habits::show(&op, &file)?),
        Verb::Check { file, date } => cx.out.outcome(&habits::check(&op, &file, date.as_deref())?),
        Verb::Uncheck { file, date } => {
            cx.out
                .outcome(&habits::uncheck_day(&op, &file, date.as_deref())?)
        }
    }
    Ok(())
}
