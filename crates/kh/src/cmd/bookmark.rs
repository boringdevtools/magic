//! `kh bookmark`: bookmarks (.kh/browser.bookmarks.json): list, find, add, update, pin, rm, used.

use palette_kaihuman::error::KhError;
use palette_kaihuman::ops::bookmarks;

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    /// The bookmarks file (default .kh/browser.bookmarks.json)
    #[arg(long, global = true)]
    file: Option<String>,
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// The bookmarks (newest first unless sorted)
    List {
        #[arg(long)]
        tag: Option<String>,
        /// used (most used first), least (least used first), new (file order)
        #[arg(long)]
        sort: Option<String>,
    },
    /// Search title, url and tags
    Find {
        query: String,
        #[arg(long)]
        tag: Option<String>,
    },
    /// Bookmark a page
    Add {
        url: String,
        #[arg(long)]
        title: Option<String>,
        /// Repeatable
        #[arg(long)]
        tag: Vec<String>,
    },
    /// Rename, relink or retag a bookmark (--tag replaces the tags)
    Update {
        id: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        url: Option<String>,
        #[arg(long)]
        tag: Vec<String>,
        /// Remove every tag
        #[arg(long, conflicts_with = "tag")]
        no_tags: bool,
    },
    /// Keep a bookmark at the top of the start page
    Pin { id: String },
    /// Unpin a bookmark
    Unpin { id: String },
    /// Remove a bookmark
    Rm { id: String },
    /// Count one use of a bookmark
    Used { id: String },
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    let file = args.file.as_deref();
    match args.cmd {
        Verb::List { tag, sort } => cx.out.list(
            &bookmarks::list(&op, file, tag.as_deref(), sort.as_deref())?,
            &["id", "title", "url", "tags", "pinned", "useCount"],
        ),
        Verb::Find { query, tag } => cx.out.list(
            &bookmarks::find(&op, file, &query, tag.as_deref())?,
            &["id", "title", "url", "tags"],
        ),
        Verb::Add { url, title, tag } => {
            cx.out
                .outcome(&bookmarks::add(&op, file, &url, title.as_deref(), &tag)?)
        }
        Verb::Update {
            id,
            title,
            url,
            tag,
            no_tags,
        } => {
            let tags = if no_tags {
                Some(Vec::new())
            } else if tag.is_empty() {
                None
            } else {
                Some(tag)
            };
            cx.out.outcome(&bookmarks::update(
                &op,
                file,
                &id,
                title.as_deref(),
                url.as_deref(),
                tags.as_deref(),
            )?)
        }
        Verb::Pin { id } => cx.out.outcome(&bookmarks::pin(&op, file, &id, true)?),
        Verb::Unpin { id } => cx.out.outcome(&bookmarks::pin(&op, file, &id, false)?),
        Verb::Rm { id } => {
            cx.confirm(&format!("remove bookmark {id}"))?;
            cx.out.outcome(&bookmarks::rm(&op, file, &id)?)
        }
        Verb::Used { id } => cx.out.outcome(&bookmarks::used(&op, file, &id)?),
    }
    Ok(())
}
