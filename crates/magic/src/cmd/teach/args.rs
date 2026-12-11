//! Raw args → [`Action`] (own parser, no clap) and the usage text. Pure.

use std::path::PathBuf;

use super::types::Section;

pub const USAGE: &str = "usage: magic teach <tool>[@market] [--section vars|auth|tasks|gotchas|output|commands|endpoints]
       magic teach list | search <q> | lint [file] | trust [--revoke] | agent | -h|--help
       magic teach marketplace add <git-url|owner/repo> [--name N] [--ref R] [--yes] | list | remove <name>
       magic teach install <tool>[@market][#<sha40>] [--yes] | update [tool] [--yes] | remove <tool>[@market]
       magic teach index [dir]
       magic teach new <tool> --from-help [--depth 1|2] | --from-openapi <file|-> [--tag T]
";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Show {
        tool: String,
        market: Option<String>,
        section: Option<Section>,
    },
    List,
    Search(String),
    Lint(Option<PathBuf>),
    Trust {
        revoke: bool,
    },
    Agent,
    Help,
    MarketAdd {
        url: String,
        name: Option<String>,
        git_ref: Option<String>,
        yes: bool,
    },
    MarketList,
    MarketRemove(String),
    Install {
        spec: String,
        yes: bool,
    },
    Update {
        tool: Option<String>,
        yes: bool,
    },
    Remove(String),
    Index(Option<PathBuf>),
    NewFromHelp {
        tool: String,
        depth: u8,
    },
    NewFromOpenapi {
        tool: String,
        file: String,
        tag: Option<String>,
    },
}

/// `Err(msg)` = usage error (exit 2). An empty `args` is an error too (bare `teach`).
pub fn parse(_args: &[String]) -> Result<Action, String> {
    Err("todo".into())
}
