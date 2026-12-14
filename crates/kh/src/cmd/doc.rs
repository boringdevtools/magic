//! `kh doc`: printable documents `documents/<slug>.md`. Owner: D2.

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
    /// Documents of the business folder
    List,
    /// A starting file (frontmatter + body); never overwrites
    New {
        slug: String,
        /// offer (default), invoice or offer-whole-product
        #[arg(long)]
        template: Option<String>,
        /// client slug for the frontmatter
        #[arg(long)]
        client: Option<String>,
    },
    /// Frontmatter, template and client resolve (exit 6 otherwise)
    Check { slug: String },
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    match args.cmd {
        Verb::List => cx.out.list(&ops::doc_list(&op)?, &["id", "path"]),
        Verb::New {
            slug,
            template,
            client,
        } => cx.out.outcome(&ops::doc_new(
            &op,
            &slug,
            template.as_deref(),
            client.as_deref(),
        )?),
        Verb::Check { slug } => cx.out.object(&ops::doc_check(&op, &slug)?),
    }
    Ok(())
}
