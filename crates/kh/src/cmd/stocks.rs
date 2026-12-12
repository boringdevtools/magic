//! `kh stocks`: Stocks (*.stocks.csv) per period, add an entry, forecast.

use jiff::civil::DateTime;
use palette_kaihuman::error::KhError;
use palette_kaihuman::formats::stocks::{parse_timestamp, StockPeriod};
use palette_kaihuman::ops::stocks as ops;

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// One row per period: latest value, invested so far, profit, % vs the previous period
    Show {
        /// The *.stocks.csv file
        file: String,
        /// weekly, monthly or yearly
        #[arg(long, default_value = "monthly", value_parser = period)]
        period: StockPeriod,
        /// Print the overall stats (one object) instead of the periods
        #[arg(long)]
        stats: bool,
    },
    /// Add an entry with the current value (and what was invested with it)
    Add {
        /// The *.stocks.csv file (created when missing)
        file: String,
        /// Current value
        #[arg(allow_hyphen_values = true)]
        value: f64,
        /// Amount invested at this entry
        #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
        invest: f64,
        /// When, `YYYY-MM-DD[ HH:MM:SS]` or `DD.MM.YYYY[ HH:MM:SS]` (default now)
        #[arg(long)]
        at: Option<String>,
    },
    /// Projected values for the rest of the year (two years when yearly) and the year-end estimate
    Forecast {
        /// The *.stocks.csv file
        file: String,
        /// weekly, monthly or yearly
        #[arg(long, default_value = "monthly", value_parser = period)]
        period: StockPeriod,
    },
}

fn period(s: &str) -> Result<StockPeriod, String> {
    StockPeriod::parse(s).ok_or_else(|| "expected weekly, monthly or yearly".into())
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    match args.cmd {
        Verb::Show {
            file,
            period,
            stats,
        } => {
            if stats {
                cx.out.object(&ops::stats(&op, &file)?);
            } else {
                let rows = ops::show(&op, &file, period)?;
                cx.out
                    .list(&rows, &["id", "value", "invest", "profit", "profit_pct"]);
            }
        }
        Verb::Add {
            file,
            value,
            invest,
            at,
        } => {
            let at: Option<DateTime> = match at {
                Some(s) => Some(
                    parse_timestamp(&s)
                        .ok_or_else(|| KhError::Usage(format!("{s}: not a date and time")))?,
                ),
                None => None,
            };
            let input = ops::AddInput {
                path: file,
                value,
                invest,
                at,
            };
            cx.out.outcome(&ops::add(&op, &input)?);
        }
        Verb::Forecast { file, period } => {
            cx.out.object(&ops::forecast(&op, &file, period)?);
        }
    }
    Ok(())
}
