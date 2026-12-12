//! `kh settings`: Palette settings: engines, assistants, tools (`.kh/command-palette.settings.json`).

use palette_kaihuman::error::KhError;
use palette_kaihuman::formats::settings::LinkParam;
use palette_kaihuman::ops::settings as ops;
use palette_kaihuman::ops::settings::{Edit, NewEntry, Section};

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// The file's settings and the problems that leave entries out
    Show,
    /// Print the problems; exit 6 when there are any
    Check,
    /// Search engines (`>` palette)
    Engine {
        #[command(subcommand)]
        cmd: LinkVerb,
    },
    /// Assistants
    Assistant {
        #[command(subcommand)]
        cmd: LinkVerb,
    },
    /// Tools: a link behind a prefix (`>j term`)
    Tool {
        #[command(subcommand)]
        cmd: ToolVerb,
    },
}

#[derive(Debug, clap::Subcommand)]
enum LinkVerb {
    /// Add one; the URL may hold `{query}`
    Add {
        name: String,
        url: String,
        /// Query parameter `key=value` (value may hold `{query}`); repeatable
        #[arg(long = "param", value_parser = param)]
        params: Vec<LinkParam>,
    },
    /// Remove the entry called NAME
    Rm { name: String },
    /// Move the entry to position TO (0 = first)
    Move { name: String, to: usize },
}

#[derive(Debug, clap::Subcommand)]
enum ToolVerb {
    /// Add one; the prefix is lowercase letters or digits and not one of the palette's own
    Add {
        prefix: String,
        name: String,
        url: String,
        #[arg(long)]
        description: Option<String>,
        /// Query parameter `key=value` (value may hold `{query}`); repeatable
        #[arg(long = "param", value_parser = param)]
        params: Vec<LinkParam>,
    },
    /// Remove the tool with this prefix
    Rm { prefix: String },
    /// Move the tool to position TO (0 = first)
    Move { prefix: String, to: usize },
}

fn param(s: &str) -> Result<LinkParam, String> {
    let (key, value) = s.split_once('=').ok_or("expected key=value")?;
    Ok(LinkParam {
        key: key.to_string(),
        value: value.to_string(),
        empty: None,
    })
}

fn link_edit(cmd: LinkVerb) -> Edit {
    match cmd {
        LinkVerb::Add { name, url, params } => Edit::Add(NewEntry {
            name,
            url,
            params,
            ..NewEntry::default()
        }),
        LinkVerb::Rm { name } => Edit::Rm(name),
        LinkVerb::Move { name, to } => Edit::Move(name, to),
    }
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    let (section, edit) = match args.cmd {
        Verb::Show => {
            cx.out.object(&ops::show(&op)?);
            return Ok(());
        }
        Verb::Check => {
            let report = ops::check(&op)?;
            cx.out.object(&report);
            return match report["problems"].as_array().map_or(0, Vec::len) {
                0 => Ok(()),
                n => Err(KhError::Invalid(format!("{n} problem(s) in the settings"))),
            };
        }
        Verb::Engine { cmd } => (Section::Engine, link_edit(cmd)),
        Verb::Assistant { cmd } => (Section::Assistant, link_edit(cmd)),
        Verb::Tool { cmd } => (
            Section::Tool,
            match cmd {
                ToolVerb::Add {
                    prefix,
                    name,
                    url,
                    description,
                    params,
                } => Edit::Add(NewEntry {
                    prefix,
                    name,
                    description,
                    url,
                    params,
                }),
                ToolVerb::Rm { prefix } => Edit::Rm(prefix),
                ToolVerb::Move { prefix, to } => Edit::Move(prefix, to),
            },
        ),
    };
    cx.out.outcome(&ops::edit(&op, section, edit)?);
    Ok(())
}
