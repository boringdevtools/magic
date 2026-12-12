//! `kh sheet`: Spreadsheets (*.sheet.csv). Owner: E3 (docs/plans/kh-cli-plan.md).

use palette_kaihuman::error::KhError;
use palette_kaihuman::ops::sheet::{self, FormatInput};

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// Print the non-empty cells (raw input; `--eval` adds computed value and display)
    Show {
        /// Path of the `*.sheet.csv` file
        path: String,
        /// A1 cell or range (`B2`, `A1:C9`); default the used range
        #[arg(long)]
        range: Option<String>,
        /// Evaluate formulas
        #[arg(long)]
        eval: bool,
        /// BCP 47 locale for display (`--eval`)
        #[arg(long, default_value = "en-US")]
        locale: String,
    },
    /// Set one cell to a value or a formula (`=SUM(A1:A3)`); creates the file when missing
    Set {
        path: String,
        /// A1 address
        cell: String,
        /// Canonical input: `.` decimal, ISO dates, `,` between arguments
        value: String,
    },
    /// Insert or delete rows
    Row {
        #[command(subcommand)]
        cmd: RowVerb,
    },
    /// Insert or delete columns
    Col {
        #[command(subcommand)]
        cmd: ColVerb,
    },
    /// Column or cell format (stored in the `.sheet.json` sidecar)
    Format {
        path: String,
        /// Column letters (`B`) or a cell (`B3`)
        target: String,
        /// number, integer, currency, percent, date or text
        #[arg(long = "as")]
        format: Option<String>,
        /// ISO 4217 code for `currency` (default EUR)
        #[arg(long)]
        currency: Option<String>,
        /// Column width (columns only)
        #[arg(long)]
        width: Option<f64>,
        /// Remove the format
        #[arg(long)]
        clear: bool,
    },
}

#[derive(Debug, clap::Subcommand)]
enum RowVerb {
    /// Insert empty rows before row `--at` (1-based; default: after the last row)
    Add {
        path: String,
        #[arg(long)]
        at: Option<usize>,
        #[arg(long, default_value_t = 1)]
        count: usize,
    },
    /// Delete rows starting at `row` (1-based); formulas are rewritten
    Rm {
        path: String,
        row: usize,
        #[arg(long, default_value_t = 1)]
        count: usize,
    },
}

#[derive(Debug, clap::Subcommand)]
enum ColVerb {
    /// Insert empty columns before `--at` (letters; default: after the last column)
    Add {
        path: String,
        #[arg(long)]
        at: Option<String>,
        #[arg(long, default_value_t = 1)]
        count: usize,
    },
    /// Delete columns starting at `col` (letters); formulas are rewritten
    Rm {
        path: String,
        col: String,
        #[arg(long, default_value_t = 1)]
        count: usize,
    },
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    let o = match args.cmd {
        Verb::Show {
            path,
            range,
            eval,
            locale,
        } => {
            let cells = sheet::show(&op, &path, range.as_deref(), eval, &locale)?;
            let cols: &[&str] = if eval {
                &["cell", "input", "value", "display"]
            } else {
                &["cell", "input"]
            };
            cx.out.list(&cells, cols);
            return Ok(());
        }
        Verb::Set { path, cell, value } => sheet::set(&op, &path, &cell, &value)?,
        Verb::Row {
            cmd: RowVerb::Add { path, at, count },
        } => sheet::row_add(&op, &path, at, count)?,
        Verb::Row {
            cmd: RowVerb::Rm { path, row, count },
        } => {
            cx.confirm(&format!("delete {count} row(s) from {row} in {path}"))?;
            sheet::row_rm(&op, &path, row, count)?
        }
        Verb::Col {
            cmd: ColVerb::Add { path, at, count },
        } => sheet::col_add(&op, &path, at.as_deref(), count)?,
        Verb::Col {
            cmd: ColVerb::Rm { path, col, count },
        } => {
            cx.confirm(&format!("delete {count} column(s) from {col} in {path}"))?;
            sheet::col_rm(&op, &path, &col, count)?
        }
        Verb::Format {
            path,
            target,
            format,
            currency,
            width,
            clear,
        } => sheet::format(
            &op,
            &path,
            &target,
            &FormatInput {
                format,
                currency,
                width,
                clear,
            },
        )?,
    };
    cx.out.outcome(&o);
    Ok(())
}
