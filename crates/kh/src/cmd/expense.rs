//! `kh expense`: expenses and receipts. Owner: D2.

use palette_kaihuman::error::KhError;
use palette_kaihuman::formats::business::paths::ATTACHMENT_MAX_BYTES;
use palette_kaihuman::ops::business_docs as ops;

use super::draft::read_input;
use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// Expenses, newest first
    List {
        #[arg(long)]
        year: Option<String>,
    },
    /// One expense
    Show { id: String },
    /// Create or replace an expense from yaml: date supplier description category net [vat]
    /// [vat_rate] [client] [project] [id]; amounts like 12.50 (gross = net + vat)
    Save {
        #[arg(long, conflicts_with = "stdin")]
        from: Option<String>,
        #[arg(long)]
        stdin: bool,
        /// receipt file (pdf, jpg, png, webp, heic; 10 MB), stored with the expense
        #[arg(long)]
        receipt: Option<String>,
    },
    /// Delete an expense and its receipt
    Rm { id: String },
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    match args.cmd {
        Verb::List { year } => cx.out.list(
            &ops::expense_list(&op, year.as_deref())?,
            &[
                "id", "date", "supplier", "category", "net", "vat", "gross", "client", "receipt",
            ],
        ),
        Verb::Show { id } => cx.out.object(&ops::expense_show(&op, &id)?),
        Verb::Save {
            from,
            stdin,
            receipt,
        } => {
            let text = read_input(cx, from.as_deref(), stdin)?;
            let file = match receipt {
                Some(r) => {
                    let p = cx.cwd.join(&r);
                    let len = std::fs::metadata(&p)
                        .map_err(|e| KhError::Usage(format!("{r}: {e}")))?
                        .len();
                    if len > ATTACHMENT_MAX_BYTES as u64 {
                        return Err(KhError::Invalid(
                            "receipt: Receipts can be up to 10 MB.".into(),
                        ));
                    }
                    let bytes =
                        std::fs::read(&p).map_err(|e| KhError::Usage(format!("{r}: {e}")))?;
                    Some((r, bytes))
                }
                None => None,
            };
            cx.out.outcome(&ops::expense_save(
                &op,
                &text,
                file.as_ref().map(|(n, b)| (n.as_str(), b.as_slice())),
            )?);
        }
        Verb::Rm { id } => {
            cx.confirm(&format!("Delete expense {id}"))?;
            cx.out.outcome(&ops::expense_rm(&op, &id)?);
        }
    }
    Ok(())
}
