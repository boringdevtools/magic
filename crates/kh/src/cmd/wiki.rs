//! `kh wiki`: pages of .kh/wiki, wikilinks, backlinks. Owner: C2 (docs/plans/kh-cli-plan.md).

use palette_kaihuman::error::KhError;
use palette_kaihuman::ops;

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// List wiki pages with title, type and tags
    List {
        /// Only pages with this tag
        #[arg(long)]
        tag: Option<String>,
        /// Only pages of this type (source, entity, concept, topic, question)
        #[arg(long = "type")]
        kind: Option<String>,
    },
    /// Print a page (title, filename or path)
    Show { page: String },
    /// The pages a page links to, resolved (path null = dead link)
    Links { page: String },
    /// The wiki pages that link to a page
    Backlinks { page: String },
    /// Which page a `[[target]]` points at (exit 5 when none)
    Resolve {
        target: String,
        /// The linking page (a page next to it wins)
        #[arg(long, default_value = "")]
        from: String,
    },
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    match args.cmd {
        Verb::List { tag, kind } => {
            let l = ops::wiki::list(&op, tag.as_deref(), kind.as_deref())?;
            cx.out.list(&l, &["path", "title", "type", "tags"]);
        }
        Verb::Show { page } => {
            let (path, content) = ops::wiki::show(&op, &page)?;
            cx.out.object(
                &serde_json::json!({"kind": "wiki.page", "path": path, "content": content}),
            );
        }
        Verb::Links { page } => {
            cx.out
                .list(&ops::wiki::links(&op, &page)?, &["target", "path"]);
        }
        Verb::Backlinks { page } => {
            cx.out
                .list(&ops::wiki::backlinks(&op, &page)?, &["path", "title"]);
        }
        Verb::Resolve { target, from } => {
            cx.out.object(&ops::wiki::resolve(&op, &target, &from)?);
        }
    }
    Ok(())
}
