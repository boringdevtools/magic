//! `kh draft`: drafts and issuing. Owner: D2.

use std::io::Read;

use palette_kaihuman::error::KhError;
use palette_kaihuman::ops::business_docs as ops;

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// Drafts of invoices, credit notes and offers
    List,
    /// One draft with its totals
    Show { id: String },
    /// Create or replace a draft from its record as yaml (minor units; `id` and `kind` optional)
    Save {
        /// yaml file
        #[arg(long, conflicts_with = "stdin")]
        from: Option<String>,
        /// read the yaml from stdin
        #[arg(long)]
        stdin: bool,
    },
    /// Delete a draft
    Rm { id: String },
    /// Invoice draft from unbilled time
    FromTime {
        client: String,
        #[arg(long)]
        project: Option<String>,
        /// only time of this month (YYYY-MM)
        #[arg(long)]
        month: Option<String>,
    },
    /// Invoice draft for the next retainer period (`client/project` or the project slug)
    FromRetainer { project: String },
    /// Invoice draft from an offer
    FromOffer { number: String },
    /// Credit note draft for an issued invoice
    Credit { invoice: String },
    /// Issue a draft: next number, frozen file, one commit. Warnings need --yes; --dry-run previews
    Issue {
        id: String,
        /// issue date YYYY-MM-DD (default: today)
        #[arg(long)]
        date: Option<String>,
    },
}

/// The text of `--from <file>` (relative to the cwd) or of stdin.
pub(crate) fn read_input(cx: &Ctx, from: Option<&str>, stdin: bool) -> Result<String, KhError> {
    match (from, stdin) {
        (Some(f), _) => {
            std::fs::read_to_string(cx.cwd.join(f)).map_err(|e| KhError::Usage(format!("{f}: {e}")))
        }
        (None, true) => {
            let mut s = String::new();
            std::io::stdin().read_to_string(&mut s)?;
            Ok(s)
        }
        (None, false) => Err(KhError::Usage("pass --from <file.yaml> or --stdin".into())),
    }
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    match args.cmd {
        Verb::List => cx.out.list(
            &ops::draft_list(&op)?,
            &[
                "id", "doc", "client", "project", "lines", "gross", "currency",
            ],
        ),
        Verb::Show { id } => cx.out.object(&ops::draft_show(&op, &id)?),
        Verb::Save { from, stdin } => {
            let text = read_input(cx, from.as_deref(), stdin)?;
            cx.out.outcome(&ops::draft_save(&op, &text)?);
        }
        Verb::Rm { id } => {
            cx.confirm(&format!("Delete draft {id}"))?;
            cx.out.outcome(&ops::draft_rm(&op, &id)?);
        }
        Verb::FromTime {
            client,
            project,
            month,
        } => cx.out.outcome(&ops::draft_from_time(
            &op,
            &client,
            project.as_deref(),
            month.as_deref(),
        )?),
        Verb::FromRetainer { project } => {
            cx.out.outcome(&ops::draft_from_retainer_of(&op, &project)?)
        }
        Verb::FromOffer { number } => cx.out.outcome(&ops::draft_from_offer(&op, &number)?),
        Verb::Credit { invoice } => cx.out.outcome(&ops::draft_credit(&op, &invoice)?),
        Verb::Issue { id, date } => {
            cx.out
                .outcome(&ops::draft_issue(&op, &id, date.as_deref(), &|m| {
                    cx.confirm(m)
                })?)
        }
    }
    Ok(())
}
