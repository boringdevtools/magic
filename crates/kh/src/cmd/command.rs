//! `kh command`: the commands library (*.commands.md). Prints, never runs. Owner: C2.

use std::collections::HashMap;

use palette_kaihuman::error::KhError;
use palette_kaihuman::ops::commands;

use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// Commands of every *.commands.md file
    List {
        #[arg(long)]
        tag: Option<String>,
        #[arg(long)]
        file: Option<String>,
    },
    /// One command with its note and {{parameters}}
    Show {
        title: String,
        #[arg(long)]
        file: Option<String>,
    },
    /// Print a command with its {{parameters}} filled in (never runs it)
    Fill {
        title: String,
        /// name=value for each parameter
        values: Vec<String>,
        #[arg(long)]
        file: Option<String>,
    },
    /// Add a command
    Add {
        title: String,
        /// The command line ({{name}} marks a parameter)
        command: Vec<String>,
        #[arg(long = "tag")]
        tags: Vec<String>,
        /// What it does, shown above the command
        #[arg(long, default_value = "")]
        note: String,
        /// File to add to (default: the only commands file, else commands.commands.md)
        #[arg(long)]
        file: Option<String>,
    },
    /// Remove a command (needs --yes without a terminal)
    Rm {
        title: String,
        #[arg(long)]
        file: Option<String>,
    },
}

fn pairs(values: &[String]) -> Result<HashMap<String, String>, KhError> {
    values
        .iter()
        .map(|v| {
            v.split_once('=')
                .filter(|(k, _)| !k.is_empty())
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .ok_or_else(|| KhError::Usage(format!("{v:?}: expected name=value")))
        })
        .collect()
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    match args.cmd {
        Verb::List { tag, file } => {
            cx.out.list(
                &commands::list(&op, tag.as_deref(), file.as_deref())?,
                &["path", "title", "command", "tags"],
            );
        }
        Verb::Show { title, file } => cx
            .out
            .object(&commands::show(&op, &title, file.as_deref())?),
        Verb::Fill {
            title,
            values,
            file,
        } => {
            cx.out.object(&commands::fill(
                &op,
                &title,
                &pairs(&values)?,
                file.as_deref(),
            )?);
        }
        Verb::Add {
            title,
            command,
            tags,
            note,
            file,
        } => {
            if command.is_empty() {
                return Err(KhError::Usage("no command given".into()));
            }
            cx.out.outcome(&commands::add(
                &op,
                &title,
                &tags,
                &command.join(" "),
                &note,
                file.as_deref(),
            )?);
        }
        Verb::Rm { title, file } => {
            let found = commands::show(&op, &title, file.as_deref())?;
            cx.confirm(&format!(
                "remove command {}",
                found["title"].as_str().unwrap_or(&title)
            ))?;
            cx.out.outcome(&commands::rm(&op, &title, file.as_deref())?);
        }
    }
    Ok(())
}
