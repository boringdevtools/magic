//! `kh vat`: VAT summary of a period. Owner: D2.

use palette_kaihuman::error::KhError;
use palette_kaihuman::ops::business_docs as ops;

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    /// YYYY-Qn, YYYY-MM or YYYY (default: the current quarter)
    #[arg(long)]
    period: Option<String>,
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    cx.out
        .object(&ops::vat_report(&op, args.period.as_deref())?);
    Ok(())
}
