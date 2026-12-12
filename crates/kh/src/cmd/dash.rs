//! `kh dash`: Dashboards, tiles, recent files. Config: `.kh/.dashboard.config.json`.

use palette_kaihuman::error::KhError;
use palette_kaihuman::ops::dashboard as ops;

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// The dashboards in order, each with the tiles (files) on it
    List {
        /// Leave out tiles hidden on mobile
        #[arg(long)]
        mobile: bool,
    },
    /// Add a dashboard (id `d<millis>`)
    Add { name: String },
    /// Rename a dashboard (id, or its name)
    Rename { dashboard: String, name: String },
    /// Delete a dashboard and the placement of its tiles (the files stay); needs --yes off a tty
    Rm { dashboard: String },
    /// Move a dashboard to position TO (0 = first)
    Move { dashboard: String, to: usize },
    /// Tiles: files shown on a dashboard
    Tile {
        #[command(subcommand)]
        cmd: TileVerb,
    },
    /// Recently opened files, newest first
    Recent,
}

#[derive(Debug, clap::Subcommand)]
enum TileVerb {
    /// Show an existing file on a dashboard
    Add { dashboard: String, file: String },
    /// Take a tile off a dashboard (the file stays)
    Rm { dashboard: String, file: String },
    /// Move a tile to the end of another dashboard
    Move {
        dashboard: String,
        file: String,
        /// The target dashboard (id or name)
        to: String,
    },
    /// Hide a tile on mobile
    Mobile { dashboard: String, file: String },
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    match args.cmd {
        Verb::List { mobile } => {
            cx.out
                .list(&ops::list(&op, mobile)?, &["index", "id", "name", "tiles"]);
        }
        Verb::Add { name } => cx.out.outcome(&ops::add(&op, &name)?),
        Verb::Rename { dashboard, name } => cx.out.outcome(&ops::rename(&op, &dashboard, &name)?),
        Verb::Rm { dashboard } => {
            cx.confirm(&format!("delete dashboard {dashboard}"))?;
            cx.out.outcome(&ops::rm(&op, &dashboard)?);
        }
        Verb::Move { dashboard, to } => cx.out.outcome(&ops::mv(&op, &dashboard, to)?),
        Verb::Tile { cmd } => cx.out.outcome(&match cmd {
            TileVerb::Add { dashboard, file } => ops::tile_add(&op, &dashboard, &file)?,
            TileVerb::Rm { dashboard, file } => ops::tile_rm(&op, &dashboard, &file)?,
            TileVerb::Move {
                dashboard,
                file,
                to,
            } => ops::tile_move(&op, &dashboard, &file, &to)?,
            TileVerb::Mobile { dashboard, file } => ops::tile_mobile(&op, &dashboard, &file)?,
        }),
        Verb::Recent => cx.out.list(&ops::recent(&op)?, &["path"]),
    }
    Ok(())
}
