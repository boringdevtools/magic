//! `magic slack` (`slk`): Slack as your own user (xoxp), built for agents.
//! Plan: docs/plans/slack-1-plan.md. Ownership: session A = api/auth/post/read, session B = watch/cursor.

mod api;
pub(super) mod auth;
mod post;
mod types;
mod watch;

use anyhow::Result;
use clap::{Args, Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "slk",
    about = "Slack as your own user: watch threads, reply, react"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// token setup and identity (login, status, manifest, logout)
    Auth(auth::AuthArgs),
    /// reply in a thread (text from --text, or stdin with `-`)
    Reply(post::ReplyArgs),
    /// add an emoji reaction to a message
    React(post::ReactArgs),
    /// print messages of a channel or thread (agent context)
    Read(post::ReadArgs),
    /// poll channels/threads and emit new messages
    Watch(watch::WatchArgs),
}

/// Output format shared by read/watch: jsonl when stdout is not a tty.
#[derive(Args, Clone, Debug)]
pub struct Fmt {
    /// pretty | jsonl (default: jsonl unless stdout is a terminal)
    #[arg(long)]
    pub format: Option<String>,
}

pub fn run(args: Vec<String>) -> Result<()> {
    let cli = match Cli::try_parse_from(std::iter::once("slk".to_string()).chain(args)) {
        Ok(c) => c,
        Err(e) => {
            let code = if e.use_stderr() { 2 } else { 0 };
            let _ = e.print();
            std::process::exit(code);
        }
    };
    let res = match cli.cmd {
        Cmd::Auth(a) => auth::run(a),
        Cmd::Reply(a) => post::reply(a),
        Cmd::React(a) => post::react(a),
        Cmd::Read(a) => post::read(a),
        Cmd::Watch(a) => watch::run(a),
    };
    // Typed exit codes (2 usage, 3 auth, 4 rate limit): exit here, other errors go to main (1).
    if let Err(e) = &res
        && let Some(c) = e.downcast_ref::<api::Coded>()
    {
        eprintln!("slk: {c}");
        std::process::exit(c.code);
    }
    res
}
