//! `kh payment`: payments of invoices. Owner: D1.

use palette_kaihuman::error::KhError;
use palette_kaihuman::ops::business_base::{self as ops, PaymentForm};

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// Record a payment: AMOUNT is 1200, 1200.50, 1.200,50 or `open` (what is left)
    Add {
        invoice: String,
        amount: String,
        /// YYYY-MM-DD (default: today)
        #[arg(long)]
        date: Option<String>,
        #[arg(long, default_value = "")]
        method: String,
        #[arg(long = "ref", default_value = "")]
        reference: String,
    },
    /// Payments by date
    List {
        #[arg(long)]
        invoice: Option<String>,
    },
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    match args.cmd {
        Verb::Add {
            invoice,
            amount,
            date,
            method,
            reference,
        } => {
            let form = PaymentForm {
                amount,
                date: date.unwrap_or_else(|| op.today().to_string()),
                method,
                reference,
            };
            // an overpayment is destructive: --yes or a tty answer
            cx.out
                .outcome(&ops::payment_add(&op, &invoice, &form, &|m| cx.confirm(m))?);
        }
        Verb::List { invoice } => cx.out.list(
            &ops::payment_list(&op, invoice.as_deref())?,
            &["id", "date", "invoice", "amount", "method", "ref"],
        ),
    }
    Ok(())
}
