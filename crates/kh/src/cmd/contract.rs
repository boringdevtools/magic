//! `kh contract`: contracts and their PDF. Owner: D2.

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
    /// Contracts, newest start first
    List {
        #[arg(long)]
        client: Option<String>,
    },
    /// One contract
    Show { id: String },
    /// Create or replace a contract from yaml: kind title start [end] [notice_period_days]
    /// [renewal_date] [id]
    Save {
        client: String,
        #[arg(long, conflicts_with = "stdin")]
        from: Option<String>,
        #[arg(long)]
        stdin: bool,
        /// the signed pdf (10 MB), stored with the contract
        #[arg(long)]
        pdf: Option<String>,
    },
    /// Delete a contract and its pdf
    Rm { id: String },
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    match args.cmd {
        Verb::List { client } => cx.out.list(
            &ops::contract_list(&op, client.as_deref())?,
            &[
                "id",
                "client",
                "contract_kind",
                "title",
                "start",
                "end",
                "renewal_date",
                "file",
            ],
        ),
        Verb::Show { id } => cx.out.object(&ops::contract_show(&op, &id)?),
        Verb::Save {
            client,
            from,
            stdin,
            pdf,
        } => {
            let text = read_input(cx, from.as_deref(), stdin)?;
            let bytes = match pdf {
                Some(r) => {
                    let p = cx.cwd.join(&r);
                    let len = std::fs::metadata(&p)
                        .map_err(|e| KhError::Usage(format!("{r}: {e}")))?
                        .len();
                    if len > ATTACHMENT_MAX_BYTES as u64 {
                        return Err(KhError::Invalid(
                            "file: Contract files can be up to 10 MB.".into(),
                        ));
                    }
                    Some(std::fs::read(&p).map_err(|e| KhError::Usage(format!("{r}: {e}")))?)
                }
                None => None,
            };
            cx.out
                .outcome(&ops::contract_save(&op, &client, &text, bytes.as_deref())?);
        }
        Verb::Rm { id } => {
            cx.confirm(&format!("Delete contract {id}"))?;
            cx.out.outcome(&ops::contract_rm(&op, &id)?);
        }
    }
    Ok(())
}
