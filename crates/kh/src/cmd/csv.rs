//! `kh csv`: any CSV: show (filter, sort, page), add rows.

use palette_kaihuman::error::KhError;
use palette_kaihuman::ops::csv::{self, ShowInput};

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// Rows as objects (50 per page)
    Show {
        file: String,
        /// COLUMN=TEXT: cell contains TEXT, case-insensitive; repeatable. COLUMN = header or 1-based number
        #[arg(long)]
        filter: Vec<String>,
        /// COLUMN or COLUMN:desc (numbers sort numerically)
        #[arg(long)]
        sort: Option<String>,
        /// 1-based page (clamped)
        #[arg(long)]
        page: Option<usize>,
    },
    /// Append a row (one value per column, missing = empty)
    Add {
        file: String,
        #[arg(required = true)]
        cells: Vec<String>,
    },
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    match args.cmd {
        Verb::Show {
            file,
            filter,
            sort,
            page,
        } => {
            let input = ShowInput {
                filters: filter,
                sort,
                page,
            };
            cx.out
                .list(&csv::show(&op, &file, &input)?, &["row", "id", "values"]);
        }
        Verb::Add { file, cells } => cx.out.outcome(&csv::add(&op, &file, &cells)?),
    }
    Ok(())
}
