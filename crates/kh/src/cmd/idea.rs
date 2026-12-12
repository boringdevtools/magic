//! `kh idea`: ideas in .kh/ideas. Owner: C2 (docs/plans/kh-cli-plan.md).

use palette_kaihuman::error::KhError;
use palette_kaihuman::formats::ideas::IdeaStatus;
use palette_kaihuman::ops::ideas::{self, DEFAULT_AUTHOR, Filter, New, Sort};

use super::kb::text_arg;
use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

const BY: &str = "Author of the log entry: `human` or an agent's short name (lowercase)";

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// Open ideas by recent activity
    List {
        /// Only this status (seed, exploring, committed, shipped, parked, dropped)
        #[arg(long)]
        status: Option<String>,
        /// Only this product
        #[arg(long)]
        product: Option<String>,
        /// Closed ideas too
        #[arg(long)]
        all: bool,
        /// activity | created | title
        #[arg(long, default_value = "activity")]
        sort: String,
    },
    /// Ideas matching some words, best first
    Find { words: Vec<String> },
    /// One idea: summary, log, challenges, braindump
    Show { slug: String },
    /// Create an idea (first line = title; more lines are kept as its braindump)
    New {
        text: Vec<String>,
        /// Slug (default: from the title)
        #[arg(long)]
        id: Option<String>,
        #[arg(long)]
        product: Option<String>,
        /// Tag (repeatable)
        #[arg(long = "tag")]
        tags: Vec<String>,
        #[arg(long, default_value = DEFAULT_AUTHOR, help = BY)]
        by: String,
    },
    /// Add a log entry (newest first, never edited)
    Log {
        slug: String,
        text: Vec<String>,
        #[arg(long, default_value = DEFAULT_AUTHOR, help = BY)]
        by: String,
    },
    /// Add an open challenge
    Challenge { slug: String, text: Vec<String> },
    /// Append to the braindump
    Dump { slug: String, text: Vec<String> },
    /// Replace the summary
    Summary { slug: String, text: Vec<String> },
    /// Change the status (logged)
    Status {
        slug: String,
        status: String,
        #[arg(long)]
        reason: Option<String>,
        #[arg(long, default_value = DEFAULT_AUTHOR, help = BY)]
        by: String,
    },
    /// Apply `kh-idea` hand-off blocks from stdin (new ideas and updates)
    Import {
        #[arg(long, default_value = DEFAULT_AUTHOR, help = BY)]
        by: String,
    },
}

fn status_arg(s: &str) -> Result<IdeaStatus, KhError> {
    IdeaStatus::parse(s).ok_or_else(|| {
        KhError::Usage(format!(
            "{s:?} is not an idea status: seed, exploring, committed, shipped, parked, dropped"
        ))
    })
}

const COLS: &[&str] = &["id", "status", "title", "activity", "last_at"];

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    match args.cmd {
        Verb::List {
            status,
            product,
            all,
            sort,
        } => {
            let sort = Sort::parse(&sort).ok_or_else(|| {
                KhError::Usage(format!(
                    "--sort {sort:?}: expected activity, created or title"
                ))
            })?;
            let filter = Filter {
                status: status.as_deref().map(status_arg).transpose()?,
                product,
                all,
                sort,
            };
            cx.out.list(&ideas::list(&op, &filter)?, COLS);
        }
        Verb::Find { words } => {
            if words.is_empty() {
                return Err(KhError::Usage("no words to find".into()));
            }
            cx.out.list(&ideas::find(&op, &words.join(" "))?, COLS);
        }
        Verb::Show { slug } => cx.out.object(&ideas::show(&op, &slug)?),
        Verb::New {
            text,
            id,
            product,
            tags,
            by,
        } => {
            let text = text_arg(cx, &text)?;
            cx.out.outcome(&ideas::new(
                &op,
                &New {
                    text,
                    id,
                    product,
                    tags,
                    by,
                },
            )?);
        }
        Verb::Log { slug, text, by } => {
            cx.out
                .outcome(&ideas::log(&op, &slug, &text_arg(cx, &text)?, &by)?);
        }
        Verb::Challenge { slug, text } => {
            cx.out
                .outcome(&ideas::challenge(&op, &slug, &text_arg(cx, &text)?)?);
        }
        Verb::Dump { slug, text } => {
            cx.out
                .outcome(&ideas::dump(&op, &slug, &text_arg(cx, &text)?)?);
        }
        Verb::Summary { slug, text } => {
            cx.out
                .outcome(&ideas::summary(&op, &slug, &text_arg(cx, &text)?)?);
        }
        Verb::Status {
            slug,
            status,
            reason,
            by,
        } => {
            let s = status_arg(&status)?;
            cx.out
                .outcome(&ideas::status(&op, &slug, s, reason.as_deref(), &by)?);
        }
        Verb::Import { by } => {
            let text = text_arg(cx, &[])?;
            let mut failed = 0;
            for r in ideas::import(&op, &text, &by)? {
                match r {
                    Ok(o) => cx.out.outcome(&o),
                    Err(e) => {
                        cx.out.error(&e);
                        failed += 1;
                    }
                }
            }
            if failed > 0 {
                return Err(KhError::Invalid(format!(
                    "{failed} hand-off block(s) were not applied"
                )));
            }
        }
    }
    Ok(())
}
