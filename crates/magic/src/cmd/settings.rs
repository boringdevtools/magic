//! `magic settings`: every setting of cospace and magic on one page, served to this computer only.

pub(crate) mod docs;
pub(crate) mod edit;
mod server;
pub(crate) mod session;

use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result};
use clap::Parser;

use crate::cmd::common::which;
use docs::Places;
use server::Server;
use session::Session;

/// The page says every 30 seconds that it is there; a browser may let that wait for a minute.
const IDLE: Duration = Duration::from_secs(5 * 60);

#[derive(Parser)]
#[command(
    name = "magic settings",
    about = "Every setting of cospace and magic on one page: search, change, take back",
    after_help = "It serves the page to this computer only and ends five minutes after the page is closed. \
The files stay what counts: comments and order in them are kept, and what cospace or magic would not take is not saved. \
WORDS are what the page looks for first, such as `magic settings blur`."
)]
struct Cli {
    /// What to look for
    words: Vec<String>,
    /// Port on 127.0.0.1 [default: any free one]
    #[arg(long, default_value_t = 0, hide_default_value = true)]
    port: u16,
    /// Only print the address, which works once
    #[arg(long)]
    no_open: bool,
    /// Go on until Ctrl+C
    #[arg(long)]
    stay: bool,
}

pub fn run(args: Vec<String>) -> Result<()> {
    let cli = Cli::parse_from(std::iter::once("magic settings".to_owned()).chain(args));
    let places = Places::from_env(cospace());
    let server = Server::bind(Session::new(places), cli.port)
        .with_context(|| format!("port {}", cli.port))?;
    let url = server.url(&cli.words.join(" "));
    if cli.no_open || !open(&url) {
        println!("{url}");
    }
    let idle = (!cli.stay).then_some(IDLE);
    server.run(idle).context("the server stopped")
}

/// `~/.local/bin` too: a shortcut may run without it in PATH.
pub(crate) fn cospace() -> Option<PathBuf> {
    let local = || {
        let file = PathBuf::from(std::env::var_os("HOME")?).join(".local/bin/cospace");
        file.is_file().then_some(file)
    };
    which("cospace").or_else(local)
}

/// In a window of its own if there is a browser that can do that.
fn open(url: &str) -> bool {
    let app = format!("--app={url}");
    let mut ways: Vec<(PathBuf, Vec<&str>)> = Vec::new();
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d == "cospace");
    ways.extend(
        cospace()
            .filter(|_| desktop)
            .map(|p| (p, vec!["browser", &app])),
    );
    for name in [
        "google-chrome",
        "google-chrome-stable",
        "chromium",
        "chromium-browser",
    ] {
        ways.extend(which(name).map(|p| (p, vec![app.as_str()])));
    }
    for name in ["xdg-open", "open"] {
        ways.extend(which(name).map(|p| (p, vec![url])));
    }
    ways.into_iter().any(|(program, args)| {
        Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .is_ok()
    })
}
