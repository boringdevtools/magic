//! `kh btime`: billable time and the timer. Owner: D1.

use palette_kaihuman::error::KhError;
use palette_kaihuman::ops::business_base::{self as ops, TimeFilter, TimeForm};

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// Log time: DURATION is 1.5, 1:30 or 90m
    Add {
        client: String,
        duration: String,
        #[arg(long, default_value = "")]
        project: String,
        /// YYYY-MM-DD (default: today)
        #[arg(long)]
        date: Option<String>,
        /// What you did (required)
        #[arg(long, default_value = "")]
        note: String,
    },
    /// Logged time by date
    List {
        #[arg(long)]
        client: Option<String>,
        /// Only entries not on an invoice
        #[arg(long)]
        unbilled: bool,
        /// YYYY-MM
        #[arg(long)]
        month: Option<String>,
    },
    /// The running timer
    Timer {
        #[command(subcommand)]
        cmd: Timer,
    },
}

#[derive(Debug, clap::Subcommand)]
enum Timer {
    /// Start the timer for a client
    Start {
        client: String,
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        note: Option<String>,
    },
    /// Stop: the entry is appended and running.yaml deleted in one commit
    Stop {
        /// Overrides the timer's note (an entry needs one)
        #[arg(long)]
        note: Option<String>,
    },
    /// Drop the running timer without an entry
    Cancel,
    /// Is a timer running, and for how long
    Status,
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    match args.cmd {
        Verb::Add {
            client,
            duration,
            project,
            date,
            note,
        } => {
            let form = TimeForm {
                client,
                project,
                date: date.unwrap_or_else(|| op.today().to_string()),
                hours: duration,
                note,
            };
            cx.out.outcome(&ops::btime_add(&op, &form)?);
        }
        Verb::List {
            client,
            unbilled,
            month,
        } => cx.out.list(
            &ops::btime_list(
                &op,
                &TimeFilter {
                    client,
                    unbilled,
                    month,
                },
            )?,
            &[
                "id", "date", "minutes", "client", "project", "note", "invoice",
            ],
        ),
        Verb::Timer { cmd } => match cmd {
            Timer::Start {
                client,
                project,
                note,
            } => cx.out.outcome(&ops::timer_start(
                &op,
                &client,
                project.as_deref(),
                note.as_deref(),
            )?),
            Timer::Stop { note } => cx.out.outcome(&ops::timer_stop(&op, note.as_deref())?),
            Timer::Cancel => cx.out.outcome(&ops::timer_cancel(&op)?),
            Timer::Status => cx.out.object(&ops::timer_status(&op)?),
        },
    }
    Ok(())
}
