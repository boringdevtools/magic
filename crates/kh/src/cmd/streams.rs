//! `kh streams`: work streams of the browser extension (.kh/browser.streams.json), read-only.

use palette_kaihuman::error::KhError;
use palette_kaihuman::ops::streams;

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    /// The streams file (default .kh/browser.streams.json)
    #[arg(long, global = true)]
    file: Option<String>,
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// The streams with their item counts
    List,
    /// The items of one stream (id or name)
    Show {
        stream: String,
        /// Hide the done items
        #[arg(long)]
        open: bool,
    },
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    let file = args.file.as_deref();
    match args.cmd {
        Verb::List => cx
            .out
            .list(&streams::list(&op, file)?, &["id", "name", "items", "open"]),
        Verb::Show { stream, open } => cx.out.list(
            &streams::show(&op, file, &stream, open)?,
            &["id", "title", "labels", "done", "url"],
        ),
    }
    Ok(())
}
