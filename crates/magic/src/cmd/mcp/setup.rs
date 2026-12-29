//! `magic mcp setup`: gives the server to Claude Code, through `claude mcp add`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use palette_core::claude_conf::{TOML_NAME, load_toml};

use crate::cmd::common::{expand_home, which};

const NAME: &str = "magic";

/// The config directories to set up; `None` is Claude's own place.
fn places(profiles: &[String], home: &str) -> Vec<Option<PathBuf>> {
    let own = Path::new(home).join(".claude");
    let mut all: Vec<Option<PathBuf>> = Vec::new();
    for dir in profiles {
        let dir = PathBuf::from(expand_home(dir, home));
        // With the variable set Claude looks for its settings elsewhere, also for the same directory.
        let one = (dir != own).then_some(dir);
        if !all.contains(&one) {
            all.push(one);
        }
    }
    if all.is_empty() {
        all.push(None);
    }
    all
}

pub fn run() -> Result<()> {
    let magic = std::env::current_exe().context("where is magic?")?;
    let magic = magic.to_str().context("the path of magic is not UTF-8")?;
    let Some(claude) = which("claude") else {
        println!(
            "Claude Code is not installed here. Any MCP client can start the server itself:\n"
        );
        println!(
            "{:#}",
            serde_json::json!({ "mcpServers": { NAME: { "command": magic, "args": ["mcp"] } } })
        );
        return Ok(());
    };
    let home = std::env::var("HOME").context("HOME is not set")?;
    let config = std::env::var("XDG_CONFIG_HOME")
        .ok()
        .filter(|d| d.starts_with('/'))
        .map_or_else(|| Path::new(&home).join(".config"), PathBuf::from);
    let profiles: Vec<String> = match load_toml(&config.join("magic").join(TOML_NAME)) {
        Some(Ok(all)) => all.accounts().into_iter().map(|a| a.1).collect(),
        Some(Err(why)) => bail!("{why}"),
        None => Vec::new(),
    };
    for place in places(&profiles, &home) {
        let mcp = |args: &[&str]| {
            let mut command = Command::new(&claude);
            command.arg("mcp").args(args).stdin(Stdio::null());
            if let Some(dir) = &place {
                command.env("CLAUDE_CONFIG_DIR", dir);
            } else if !profiles.is_empty() {
                command.env_remove("CLAUDE_CONFIG_DIR");
            }
            command.output().context("cannot run claude")
        };
        // It may be there from before, with an old path.
        mcp(&["remove", "--scope", "user", NAME])?;
        let done = mcp(&["add", "--scope", "user", NAME, "--", magic, "mcp"])?;
        let shown = place
            .as_ref()
            .map_or("~/.claude".into(), |p| p.display().to_string());
        if !done.status.success() {
            bail!("{shown}: {}", String::from_utf8_lossy(&done.stderr).trim());
        }
        println!("Claude Code ({shown}) has the tools of magic from its next start on.");
    }
    println!(
        "Try: \"make the gaps between my windows smaller\". `/mcp` in Claude Code shows the tools."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_profile_once() {
        assert_eq!(places(&[], "/h"), [None]);
        let all = [
            "~/.claude".into(),
            "~/.claude-work".into(),
            "/h/.claude-work".into(),
        ];
        assert_eq!(
            places(&all, "/h"),
            [None, Some(PathBuf::from("/h/.claude-work"))]
        );
    }
}
