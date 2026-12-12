//! `kh rss`: RSS feeds (*.rss.json): list, add, rm, fetch, read.

use palette_kaihuman::error::KhError;
use palette_kaihuman::ops::rss;

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// The feeds of a file
    List { file: String },
    /// Add a feed
    Add { file: String, url: String },
    /// Remove a feed by id or url
    Rm { file: String, feed: String },
    /// Download the feeds and list their items (network)
    Fetch {
        file: String,
        /// Hide the items already read
        #[arg(long)]
        unread: bool,
        /// Only this feed (id or url)
        #[arg(long)]
        feed: Option<String>,
    },
    /// Mark an item read (its id from `fetch`: guid, else link)
    Read {
        file: String,
        key: String,
        /// The feed (id or url); optional when the file has one feed
        #[arg(long)]
        feed: Option<String>,
    },
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    match args.cmd {
        Verb::List { file } => cx.out.list(&rss::list(&op, &file)?, &["id", "url", "read"]),
        Verb::Add { file, url } => cx.out.outcome(&rss::add(&op, &file, &url)?),
        Verb::Rm { file, feed } => {
            cx.confirm(&format!("remove feed {feed} from {file}"))?;
            cx.out.outcome(&rss::rm(&op, &file, &feed)?)
        }
        Verb::Fetch { file, unread, feed } => cx.out.list(
            &rss::fetch(&op, &file, unread, feed.as_deref())?,
            &["feed_title", "title", "date", "read", "link"],
        ),
        Verb::Read { file, key, feed } => {
            cx.out
                .outcome(&rss::read(&op, &file, &key, feed.as_deref())?)
        }
    }
    Ok(())
}
