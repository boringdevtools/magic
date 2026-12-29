//! `magic settings`: every setting of cospace and magic on one page, served to this computer only.

pub(crate) mod docs;
pub(crate) mod edit;
pub(crate) mod session;

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context, Result};
use clap::Parser;

use crate::cmd::page::{self, Api, Files, No, Server};
use docs::Places;
use serde_json::Value as Json;
use session::Session;

/// The page says every 30 seconds that it is there; a browser may let that wait for a minute.
const IDLE: Duration = Duration::from_secs(5 * 60);

pub(crate) const PAGE: Files = &[
    (
        "/",
        "text/html; charset=utf-8",
        include_str!("settings/page/index.html"),
    ),
    (
        "/app.css",
        "text/css; charset=utf-8",
        include_str!("settings/page/app.css"),
    ),
    (
        "/app.js",
        "text/javascript; charset=utf-8",
        include_str!("settings/page/app.js"),
    ),
    (
        "/icon.svg",
        "image/svg+xml",
        include_str!("settings/page/icon.svg"),
    ),
];

pub(crate) struct Settings(Mutex<Session>);

impl Settings {
    pub(crate) fn new(session: Session) -> Settings {
        Settings(Mutex::new(session))
    }
}

impl Api for Settings {
    fn call(&self, path: &str, body: Json, _: &dyn Fn() -> bool) -> Option<Result<Json, No>> {
        let mut session = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        Some(match path {
            "/api/all" => Ok(session.all()),
            "/api/edit" => match serde_json::from_value(body) {
                Ok(edit) => session.edit(&edit),
                Err(e) => Err(No::Bad(e.to_string())),
            },
            "/api/undo" => session.undo(body["id"].as_u64().unwrap_or_default()),
            "/api/open" => session.open(
                body["doc"].as_str().unwrap_or_default(),
                body["file"].as_u64().unwrap_or(u64::MAX) as usize,
            ),
            _ => return None,
        })
    }
}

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
    let places = Places::from_env(page::cospace());
    let server = Server::bind(Settings::new(Session::new(places)), PAGE, cli.port)
        .with_context(|| format!("port {}", cli.port))?;
    let url = server.door().url(&cli.words.join(" "));
    if cli.no_open || !page::open(&url) {
        println!("{url}");
    }
    let idle = (!cli.stay).then_some(IDLE);
    server.run(idle).context("the server stopped")
}
