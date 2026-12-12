//! `kh invoice`: issued invoices and credit notes, e-invoice XML. Owner: D2.

use std::io::Write;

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
    /// Invoices and credit notes, newest first
    List {
        #[arg(long)]
        year: Option<String>,
        /// issued, sent, part-paid, paid, overdue, credited or open
        #[arg(long)]
        status: Option<String>,
    },
    /// One invoice with status, payments and events
    Show { number: String },
    /// XRechnung / EN 16931 XML on stdout (or `-o file`)
    Xml {
        number: String,
        /// ubl or cii
        #[arg(long)]
        format: String,
        /// cii only: xrechnung (default) or en16931
        #[arg(long)]
        guideline: Option<String>,
        #[arg(long, short = 'o')]
        output: Option<String>,
    },
    /// What the XRechnung rules still miss on an invoice
    Gaps { number: String },
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    match args.cmd {
        Verb::List { year, status } => cx.out.list(
            &ops::invoice_list(&op, year.as_deref(), status.as_deref())?,
            &[
                "id",
                "kind",
                "client",
                "issue_date",
                "due_date",
                "gross",
                "state",
                "open",
            ],
        ),
        Verb::Show { number } => cx.out.object(&ops::invoice_show(&op, &number)?),
        Verb::Xml {
            number,
            format,
            guideline,
            output,
        } => {
            let xml = ops::invoice_xml(&op, &number, &format, guideline.as_deref())?;
            match output {
                Some(f) => {
                    let target = cx.cwd.join(&f);
                    let dry = cx.g.dry_run;
                    if !dry {
                        if target.exists() && !cx.g.yes {
                            return Err(KhError::Usage(format!(
                                "{f} exists: pass --yes to overwrite"
                            )));
                        }
                        std::fs::write(&target, &xml)?;
                    }
                    cx.out.object(&serde_json::json!({
                        "ok": true, "action": "invoice.xml", "id": number,
                        "file": f, "bytes": xml.len(), "dry_run": dry,
                    }));
                }
                None => {
                    let mut o = std::io::stdout().lock();
                    let _ = o.write_all(xml.as_bytes());
                }
            }
        }
        Verb::Gaps { number } => {
            let items = ops::invoice_gap_items(&op, &number)?;
            cx.out.list(&items, &["id", "gap"]);
        }
    }
    Ok(())
}
