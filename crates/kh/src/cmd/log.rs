//! `kh log`: action log entries (*.actionlog.md). Owner: C2 (docs/plans/kh-cli-plan.md).

use palette_kaihuman::error::KhError;
use palette_kaihuman::ops::log::{self, Filter, Scope};

use super::kb::text_arg;
use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// Entries of the action logs
    List {
        /// Only this log file
        #[arg(long)]
        file: Option<String>,
        #[arg(long)]
        tag: Option<String>,
        /// Entries from this day on (YYYY-MM-DD)
        #[arg(long)]
        since: Option<String>,
        /// all | business | personal
        #[arg(long, default_value = "all")]
        scope: String,
    },
    /// Add an entry stamped now (text from stdin without arguments)
    Add {
        text: Vec<String>,
        /// Tag (repeatable), written as #tag
        #[arg(long = "tag")]
        tags: Vec<String>,
        /// Log file (default: the only personal log, else log.actionlog.md)
        #[arg(long)]
        file: Option<String>,
        /// Log of this client (business)
        #[arg(long)]
        client: Option<String>,
    },
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    match args.cmd {
        Verb::List {
            file,
            tag,
            since,
            scope,
        } => {
            let scope = Scope::parse(&scope).ok_or_else(|| {
                KhError::Usage(format!(
                    "--scope {scope:?}: expected all, business or personal"
                ))
            })?;
            let l = log::list(
                &op,
                &Filter {
                    file,
                    tag,
                    since,
                    scope,
                },
            )?;
            cx.out.list(&l, &["timestamp", "description", "path"]);
        }
        Verb::Add {
            text,
            tags,
            file,
            client,
        } => {
            let text = text_arg(cx, &text)?;
            cx.out.outcome(&log::add(
                &op,
                &text,
                &tags,
                file.as_deref(),
                client.as_deref(),
            )?);
        }
    }
    Ok(())
}
