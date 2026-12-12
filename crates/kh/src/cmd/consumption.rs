//! `kh consumption`: Consumption (*.consumption.csv) per year or month, readings, columns.

use palette_kaihuman::error::KhError;
use palette_kaihuman::formats::consumption::ColumnSpec;
use palette_kaihuman::ops::consumption as ops;

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// Totals and average per day per column: one row per year, or per month with --year
    Show {
        /// The *.consumption.csv file
        file: String,
        /// Months of this year
        #[arg(long)]
        year: Option<i32>,
    },
    /// Record the meter readings of a day
    Add {
        /// The *.consumption.csv file
        file: String,
        /// `column=reading`, e.g. Gas=1234.5
        #[arg(required = true, value_name = "COL=VAL")]
        readings: Vec<String>,
        /// Day, `YYYY-MM-DD` (default today)
        #[arg(long)]
        date: Option<String>,
    },
    /// Add or remove a column
    Col {
        #[command(subcommand)]
        cmd: ColVerb,
    },
}

#[derive(Debug, clap::Subcommand)]
enum ColVerb {
    /// Add a column (empty for the days so far)
    Add {
        file: String,
        /// Column key (the header name)
        key: String,
        /// Display title (default: the key)
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        unit: Option<String>,
        /// Yearly target (0 = none)
        #[arg(long, default_value_t = 0.0)]
        target: f64,
        /// A higher reading is better (default: lower is better)
        #[arg(long)]
        higher_is_better: bool,
    },
    /// Remove a column and all its readings
    Rm { file: String, key: String },
}

fn reading(s: &str) -> Result<(String, f64), KhError> {
    let bad = || KhError::Usage(format!("{s}: expected column=number"));
    let (k, v) = s.split_once('=').ok_or_else(bad)?;
    let v: f64 = v.trim().replacen(',', ".", 1).parse().map_err(|_| bad())?;
    if k.trim().is_empty() {
        return Err(bad());
    }
    Ok((k.trim().to_string(), v))
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    match args.cmd {
        Verb::Show { file, year } => {
            let rows = ops::show(&op, &file, year)?;
            cx.out.list(&rows, &["id", "days", "total", "avg_per_day"]);
        }
        Verb::Add {
            file,
            readings,
            date,
        } => {
            let readings = readings
                .iter()
                .map(|s| reading(s))
                .collect::<Result<Vec<_>, _>>()?;
            let input = ops::AddInput {
                path: file,
                date,
                readings,
            };
            cx.out.outcome(&ops::add(&op, &input)?);
        }
        Verb::Col {
            cmd:
                ColVerb::Add {
                    file,
                    key,
                    title,
                    unit,
                    target,
                    higher_is_better,
                },
        } => {
            let spec = ColumnSpec {
                key,
                title: title.unwrap_or_default(),
                unit: unit.unwrap_or_default(),
                yearly_target: target,
                higher_is_better,
            };
            let input = ops::ColumnAddInput { path: file, spec };
            cx.out.outcome(&ops::col_add(&op, &input)?);
        }
        Verb::Col {
            cmd: ColVerb::Rm { file, key },
        } => {
            cx.confirm(&format!("remove column {key} from {file}"))?;
            cx.out.outcome(&ops::col_rm(&op, &file, &key)?);
        }
    }
    Ok(())
}
