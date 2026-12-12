//! `kh search`: file names and contents of every kind. Owner: C1 (docs/plans/kh-cli-plan.md).

use palette_kaihuman::error::KhError;
use palette_kaihuman::search::{self, Filter};
use palette_kaihuman::store::cache::BlobCache;

use crate::ctx::{Backend, Ctx};

#[derive(Debug, clap::Args)]
pub struct Args {
    /// What to look for (several words = one phrase)
    #[arg(required = true, num_args = 1..)]
    query: Vec<String>,
    /// Only files of this kind (`kh file kinds`; also idea, wiki, raw, business)
    #[arg(long)]
    kind: Option<String>,
    /// File names only: nothing is read
    #[arg(long)]
    name: bool,
    /// The query is a regular expression
    #[arg(long)]
    regex: bool,
    /// Most hits (0 = all)
    #[arg(long, default_value_t = 50)]
    limit: usize,
    /// GitHub code search instead of the local scan (paths only)
    #[arg(long, conflicts_with_all = ["name", "regex"])]
    remote: bool,
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let query = args.query.join(" ");
    let hits = if args.remote {
        let Backend::Github { repo, .. } = cx.backend()? else {
            return Err(KhError::Usage("--remote needs a GitHub repository".into()));
        };
        search::remote(&cx.client(&repo)?, &query, args.limit)?
    } else {
        let cache = BlobCache::disk(cx.env.cache_dir().join("kh/blobs"));
        let filter = Filter {
            kind: args.kind,
            name_only: args.name,
            regex: args.regex,
            limit: args.limit,
            cache,
        };
        search::scan(&*cx.store()?, &query, &filter)?
    };
    let items: Vec<_> = hits
        .into_iter()
        .map(|h| serde_json::to_value(h).unwrap_or_default())
        .collect();
    cx.out.list(&items, &["kind", "path", "line", "text"]);
    Ok(())
}
