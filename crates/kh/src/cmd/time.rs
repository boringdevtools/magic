//! `kh time`: Time tracking (*.timetracking.csv): show, start, stop, pause, status.

use palette_kaihuman::error::KhError;
use palette_kaihuman::ops::time;

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// The days of a file, newest first
    Show {
        file: String,
        /// Only this week (Monday to Sunday), with the total
        #[arg(long)]
        week: bool,
    },
    /// Start a timer today (creates the file)
    Start { file: String },
    /// Stop today's running timer
    Stop { file: String },
    /// Cut a pause of MINUTES out of today's latest long enough interval
    Pause { file: String, minutes: i64 },
    /// Is a timer running, and today's total
    Status { file: String },
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    match args.cmd {
        Verb::Show { file, week } => cx.out.list(
            &time::show(&op, &file, week)?,
            &["id", "duration", "minutes", "intervals", "running"],
        ),
        Verb::Start { file } => cx.out.outcome(&time::start(&op, &file)?),
        Verb::Stop { file } => cx.out.outcome(&time::stop(&op, &file)?),
        Verb::Pause { file, minutes } => cx.out.outcome(&time::pause(&op, &file, minutes)?),
        Verb::Status { file } => cx.out.object(&time::status(&op, &file)?),
    }
    Ok(())
}
