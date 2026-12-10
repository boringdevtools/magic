//! `--exec` hook runner.
use crate::cmd::slack::types::Message;
use anyhow::{Result, bail};
use std::io::Write;
use std::process::{Command, Stdio};

/// Run `sh -c cmd` with the JSON line on stdin and `SLACK_*` env. An `Err` is only warned about by
/// the caller: delivery is at-most-once, the cursor advances regardless.
pub fn run_exec(
    cmd: &str,
    channel: &str,
    thread_ts: Option<&str>,
    m: &Message,
    json: &str,
) -> Result<()> {
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(cmd)
        .env("SLACK_CHANNEL", channel)
        .env("SLACK_THREAD_TS", thread_ts.unwrap_or(""))
        .env("SLACK_TS", &m.ts)
        .env(
            "SLACK_USER",
            m.user.as_deref().or(m.bot_id.as_deref()).unwrap_or(""),
        )
        .env("SLACK_TEXT", &m.text)
        .stdin(Stdio::piped())
        .spawn()?;
    if let Some(mut si) = child.stdin.take() {
        // The command may not read stdin; a broken pipe is fine.
        let _ = writeln!(si, "{json}");
    }
    let st = child.wait()?;
    if !st.success() {
        bail!("--exec exited with {st}");
    }
    Ok(())
}
