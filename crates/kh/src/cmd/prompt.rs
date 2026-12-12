//! `kh prompt`: the prompts library (*.prompts.md). Owner: C2 (docs/plans/kh-cli-plan.md).

use palette_kaihuman::error::KhError;
use palette_kaihuman::ops::prompts;

use super::kb::text_arg;
use crate::ctx::Ctx;

#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    cmd: Verb,
}

#[derive(Debug, clap::Subcommand)]
enum Verb {
    /// Prompts of every *.prompts.md file
    List {
        #[arg(long)]
        tag: Option<String>,
        /// Only this file
        #[arg(long)]
        file: Option<String>,
    },
    /// One prompt with its body
    Show {
        title: String,
        #[arg(long)]
        file: Option<String>,
    },
    /// Add a prompt (body from stdin without arguments)
    Add {
        title: String,
        body: Vec<String>,
        /// Tag (repeatable)
        #[arg(long = "tag")]
        tags: Vec<String>,
        /// File to add to (default: the only prompts file, else prompts.prompts.md)
        #[arg(long)]
        file: Option<String>,
    },
    /// Remove a prompt (needs --yes without a terminal)
    Rm {
        title: String,
        #[arg(long)]
        file: Option<String>,
    },
}

pub fn run(cx: &Ctx, args: Args) -> Result<(), KhError> {
    let store = cx.store()?;
    let op = cx.op(&*store)?;
    match args.cmd {
        Verb::List { tag, file } => {
            cx.out.list(
                &prompts::list(&op, tag.as_deref(), file.as_deref())?,
                &["path", "title", "tags"],
            );
        }
        Verb::Show { title, file } => cx.out.object(&prompts::show(&op, &title, file.as_deref())?),
        Verb::Add {
            title,
            body,
            tags,
            file,
        } => {
            let body = text_arg(cx, &body)?;
            cx.out
                .outcome(&prompts::add(&op, &title, &tags, &body, file.as_deref())?);
        }
        Verb::Rm { title, file } => {
            let found = prompts::show(&op, &title, file.as_deref())?;
            cx.confirm(&format!(
                "remove prompt {}",
                found["title"].as_str().unwrap_or(&title)
            ))?;
            cx.out.outcome(&prompts::rm(&op, &title, file.as_deref())?);
        }
    }
    Ok(())
}
