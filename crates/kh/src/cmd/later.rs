//! `kh later`: Read it later (`*.readitlater.json`): list, add, read, unread, rm, clear.

use palette_kaihuman::error::KhError;
use palette_kaihuman::ops::read_later;

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    /// The list file (default: the only *.readitlater.json, else .readitlater.json)
    #[arg(long, global = true)]
    file: Option<String>,
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// The saved pages
    List {
        /// Hide the read ones
        #[arg(long)]
        unread: bool,
    },
    /// Save a page (a url already on the list unread is not added twice)
    Add {
        url: String,
        #[arg(long)]
        title: Option<String>,
    },
    /// Mark an item read
    Read { id: String },
    /// Mark an item unread
    Unread { id: String },
    /// Remove an item
    Rm { id: String },
    /// Remove every item (or only the read ones)
    Clear {
        /// Keep the unread ones
        #[arg(long)]
        read: bool,
    },
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    let file = args.file.as_deref();
    match args.cmd {
        Verb::List { unread } => cx.out.list(
            &read_later::list(&op, file, unread)?,
            &["id", "status", "name", "url"],
        ),
        Verb::Add { url, title } => {
            cx.out
                .outcome(&read_later::add(&op, file, &url, title.as_deref())?)
        }
        Verb::Read { id } => cx.out.outcome(&read_later::read(&op, file, &id)?),
        Verb::Unread { id } => cx.out.outcome(&read_later::unread(&op, file, &id)?),
        Verb::Rm { id } => {
            cx.confirm(&format!("remove read-later item {id}"))?;
            cx.out.outcome(&read_later::rm(&op, file, &id)?)
        }
        Verb::Clear { read } => {
            cx.confirm(if read {
                "remove the read items"
            } else {
                "remove every read-later item"
            })?;
            cx.out.outcome(&read_later::clear(&op, file, read)?);
        }
    }
    Ok(())
}
