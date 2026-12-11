//! reply / react / read (session A).
use std::io::{IsTerminal, Read};

use anyhow::Result;
use clap::Args;

use super::Fmt;
use super::api::{Client, coded};
use super::auth::{config, parse_target};
use super::types::{Source, Target};

#[derive(Args)]
pub struct ReplyArgs {
    /// thread target: C123:<ts>, #alias:<ts> or a message permalink
    pub target: String,
    /// `-` reads the text from stdin
    pub stdin: Option<String>,
    /// message text (`-` reads stdin)
    #[arg(long)]
    pub text: Option<String>,
}

#[derive(Args)]
pub struct ReactArgs {
    /// message target: C123:<ts>, #alias:<ts> or a message permalink
    pub target: String,
    /// emoji name, with or without colons
    pub emoji: String,
}

#[derive(Args)]
pub struct ReadArgs {
    /// channel or thread target
    pub target: String,
    /// newest N messages (default 50), printed oldest first
    #[arg(long, default_value_t = 50)]
    pub limit: usize,
    #[command(flatten)]
    pub fmt: Fmt,
}

fn target_with_ts(s: &str, what: &str) -> Result<(String, String)> {
    let t: Target = parse_target(s, &config()?)?;
    match t.thread_ts {
        Some(ts) => Ok((t.channel, ts)),
        None => Err(coded(
            2,
            format!("{what} needs a message ts: C123:<ts> or a permalink"),
        )),
    }
}

pub fn reply(a: ReplyArgs) -> Result<()> {
    let (ch, ts) = target_with_ts(&a.target, "reply")?;
    let text = match (a.text, a.stdin.as_deref()) {
        (Some(t), None) if t != "-" => t,
        (Some(_), None) | (None, Some("-")) => {
            let mut s = String::new();
            std::io::stdin().read_to_string(&mut s)?;
            s.trim_end_matches(['\n', '\r']).to_string()
        }
        _ => {
            return Err(coded(
                2,
                "reply needs exactly one of --text <T> or `-` (stdin)",
            ));
        }
    };
    if text.trim().is_empty() {
        return Err(coded(2, "reply text is empty"));
    }
    let new_ts = Client::from_env()?.post_message(&ch, Some(&ts), &text)?;
    println!("{}", serde_json::json!({"channel": ch, "ts": new_ts}));
    Ok(())
}

pub fn react(a: ReactArgs) -> Result<()> {
    let (ch, ts) = target_with_ts(&a.target, "react")?;
    Client::from_env()?.add_reaction(&ch, &ts, &a.emoji)
}

pub fn read(a: ReadArgs) -> Result<()> {
    let pretty = match a.fmt.format.as_deref() {
        Some("pretty") => true,
        Some("jsonl") => false,
        Some(o) => return Err(coded(2, format!("unknown format {o:?} (pretty | jsonl)"))),
        None => std::io::stdout().is_terminal(),
    };
    let t = parse_target(&a.target, &config()?)?;
    let c = Client::from_env()?;
    let mut msgs = match t.thread_ts.as_deref() {
        Some(ts) => c.replies(&t.channel, ts, None)?,
        None => c.history(&t.channel, None, a.limit)?,
    };
    if msgs.len() > a.limit {
        msgs.drain(..msgs.len() - a.limit);
    }
    for m in msgs {
        if pretty {
            let who = m.user.as_deref().or(m.bot_id.as_deref()).unwrap_or("?");
            println!("{} <{}> {}", m.ts, who, m.text.replace('\n', "\n    "));
        } else {
            println!("{}", serde_json::to_string(&m)?);
        }
    }
    Ok(())
}
