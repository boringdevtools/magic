//! `kh offer`: offers, decisions, conversion to an invoice draft. Owner: D1.

use palette_kaihuman::error::KhError;
use palette_kaihuman::ops::business_base as ops;

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// Offers, newest first
    List {
        /// issued, sent, accepted, declined, expired or superseded
        #[arg(long)]
        status: Option<String>,
    },
    /// One offer with its status and events
    Show { number: String },
    /// Record the decision (one per offer; accepting makes a lead active)
    Decide {
        number: String,
        /// accepted or declined
        decision: String,
    },
    /// Make an invoice draft from the offer
    Convert { number: String },
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    match args.cmd {
        Verb::List { status } => cx.out.list(
            &ops::offer_list(&op, status.as_deref())?,
            &[
                "id",
                "client",
                "issue_date",
                "valid_until",
                "gross",
                "status",
            ],
        ),
        Verb::Show { number } => cx.out.object(&ops::offer_show(&op, &number)?),
        Verb::Decide { number, decision } => {
            cx.out.outcome(&ops::offer_decide(&op, &number, &decision)?)
        }
        Verb::Convert { number } => cx.out.outcome(&ops::offer_convert(&op, &number)?),
    }
    Ok(())
}
