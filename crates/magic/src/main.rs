mod cmd;
mod tui;

use clap::{CommandFactory, Parser, Subcommand};
use std::path::Path;

#[derive(Parser)]
#[command(
    name = "magic",
    version,
    about = "Small terminal tools in one binary",
    after_help = OVERVIEW,
    disable_help_subcommand = true
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Cmd>,
}

const OVERVIEW: &str = "First time? Run `magic doctor` to check your setup and see what to install.
Each tool also runs through its short alias (ee, eee, rr, bt, pp, ap, bk, sy, slk, tch, pal, dr, shot, cg, tx, vv, vo, mon, au).
Per-tool help: `magic <tool> --help`. Update: `magic update`.";

#[derive(Subcommand)]
enum Cmd {
    /// ee   switch environments (env files)
    #[command(disable_help_flag = true, visible_alias = "ee")]
    Env(Raw),
    /// eee  switch between repositories
    #[command(disable_help_flag = true, visible_alias = "eee")]
    Repo(Raw),
    /// rr   run per-directory commands
    #[command(disable_help_flag = true, visible_alias = "rr")]
    Run(Raw),
    /// bt   share a tmux terminal in the browser
    #[command(disable_help_flag = true, visible_alias = "bt")]
    Term(Raw),
    /// share a window or screen in the browser (--control: interactive)
    #[command(disable_help_flag = true)]
    Share(Raw),
    /// pp   show or switch the power profile
    #[command(disable_help_flag = true, visible_alias = "pp")]
    Power(Raw),
    /// ap   live per-app CPU and memory view
    #[command(disable_help_flag = true, visible_alias = "ap")]
    Apps(Raw),
    /// bk   encrypted backup of dotfiles, keys, history (restore, list)
    #[command(disable_help_flag = true, visible_alias = "bk")]
    Backup(Raw),
    /// sy   one-way continuous sync (rclone/rsync)
    #[command(disable_help_flag = true, visible_alias = "sy")]
    Sync(Raw),
    /// slk  Slack as your own user: watch threads, reply, react (agent-friendly)
    #[command(disable_help_flag = true, visible_alias = "slk")]
    Slack(Raw),
    /// tch  tool pages for agents (auth, tasks, gotchas)
    #[command(disable_help_flag = true, visible_alias = "tch")]
    Teach(Raw),
    /// pal  command palette (toggle, query, plugins, marketplace)
    #[command(disable_help_flag = true, visible_alias = "pal")]
    Palette(Raw),
    /// dr   encrypted two-way folder sync (rclone bisync)
    #[command(disable_help_flag = true, visible_alias = "dr")]
    Drive(Raw),
    /// shot screenshot, annotate, copy/save
    #[command(disable_help_flag = true, visible_alias = "ss")]
    Shot(Raw),
    /// record the screen as a video or GIF; again: stop
    #[command(disable_help_flag = true)]
    Record(Raw),
    /// tx   local dictation with whisper.cpp (toggle, status)
    #[command(disable_help_flag = true, visible_alias = "tx")]
    Transcribe(Raw),
    /// cg   git changes TUI: files, diff, discard, commit + push, sync
    #[command(disable_help_flag = true, visible_alias = "cg")]
    Changes(Raw),
    /// vv   terminal editor: files, search, highlighting, git
    #[command(disable_help_flag = true)]
    Vv(Raw),
    /// text editor in a window of its own (files, notes, code)
    #[command(disable_help_flag = true)]
    Edit(Raw),
    /// vo   narrations in your own voice (setup, add, say)
    #[command(disable_help_flag = true, visible_alias = "vo")]
    Voice(Raw),
    /// mon  arrange monitors; remembers each set you plug in
    #[command(disable_help_flag = true, visible_alias = "mon")]
    Monitors(Raw),
    /// au   choose speakers and microphone; follows your choice on hotplug
    #[command(disable_help_flag = true, visible_alias = "au")]
    Audio(Raw),
    /// app  web apps as native apps: installed from one list, focused if open
    #[command(disable_help_flag = true)]
    App(Raw),
    /// small everyday jobs for pictures and videos (resize, compress, trim, GIF)
    #[command(disable_help_flag = true)]
    Media(Raw),
    /// your cospace and magic settings in a private repository, on every computer
    #[command(disable_help_flag = true)]
    Config(Raw),
    /// Search the web with several engines and Claude; every search is kept
    #[command(disable_help_flag = true)]
    Search(Raw),
    /// every setting of cospace and magic on one page in the browser
    #[command(disable_help_flag = true)]
    Settings(Raw),
    /// let an AI agent change settings and work the desktop (MCP server; `setup` for Claude Code)
    #[command(disable_help_flag = true)]
    Mcp(Raw),
    /// drop receive files from an iPhone over HTTPS
    #[command(disable_help_flag = true)]
    Drop(Raw),
    /// give a local port a public https address, through your own relay
    #[command(disable_help_flag = true)]
    Tunnel(Raw),
    /// update magic to the latest release
    #[command(disable_help_flag = true)]
    Update(Raw),
    /// check PATH, aliases, shell integration, dependencies
    #[command(disable_help_flag = true)]
    Doctor(Raw),
    /// print shell integration (bash, zsh, fish)
    Init { shell: String },
}

#[derive(clap::Args)]
struct Raw {
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    args: Vec<String>,
}

type Handler = fn(Vec<String>) -> anyhow::Result<()>;

/// Map argv[0] basename to a subcommand handler.
fn alias(name: &str) -> Option<Handler> {
    match name {
        "ee" => Some(cmd::env::run),
        "eee" => Some(cmd::repo::run),
        "rr" => Some(cmd::run::run),
        "bt" => Some(cmd::term::run),
        "pp" => Some(cmd::power::run),
        "ap" => Some(cmd::apps::run),
        "bk" => Some(cmd::backup::run),
        "sy" => Some(cmd::sync::run),
        "slk" => Some(cmd::slack::run),
        "tch" => Some(cmd::teach::run),
        "pal" => Some(cmd::palette::run),
        "dr" => Some(cmd::drive::run),
        "shot" => Some(cmd::shot::run),
        "cg" => Some(cmd::changes::run),
        "tx" => Some(cmd::transcribe::run),
        "vv" => Some(cmd::vv::run),
        "vo" => Some(cmd::voice::run),
        "mon" => Some(cmd::monitors::run),
        "au" => Some(cmd::audio::run),
        _ => None,
    }
}

fn main() {
    if let Err(e) = real_main() {
        eprintln!("magic: {e:#}");
        std::process::exit(1);
    }
}

fn real_main() -> anyhow::Result<()> {
    let mut argv = std::env::args();
    let name = argv
        .next()
        .and_then(|a| {
            Path::new(&a)
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
        })
        .unwrap_or_default();
    if let Some(h) = alias(&name) {
        return h(argv.collect());
    }
    let cli = Cli::parse();
    let Some(command) = cli.command else {
        let _ = Cli::command().print_help();
        eprintln!();
        cmd::update::maybe_hint();
        return Ok(());
    };
    if matches!(command, Cmd::Share(_) | Cmd::Term(_)) {
        cmd::update::maybe_hint();
    }
    match command {
        Cmd::Env(r) => cmd::env::run(r.args),
        Cmd::Repo(r) => cmd::repo::run(r.args),
        Cmd::Run(r) => cmd::run::run(r.args),
        Cmd::Term(r) => cmd::term::run(r.args),
        Cmd::Share(r) => cmd::share::run(r.args),
        Cmd::Power(r) => cmd::power::run(r.args),
        Cmd::Apps(r) => cmd::apps::run(r.args),
        Cmd::Backup(r) => cmd::backup::run(r.args),
        Cmd::Sync(r) => cmd::sync::run(r.args),
        Cmd::Slack(r) => cmd::slack::run(r.args),
        Cmd::Teach(r) => cmd::teach::run(r.args),
        Cmd::Palette(r) => cmd::palette::run(r.args),
        Cmd::Drive(r) => cmd::drive::run(r.args),
        Cmd::Shot(r) => cmd::shot::run(r.args),
        Cmd::Record(r) => cmd::record::run(r.args),
        Cmd::Transcribe(r) => cmd::transcribe::run(r.args),
        Cmd::Changes(r) => cmd::changes::run(r.args),
        Cmd::Vv(r) => cmd::vv::run(r.args),
        Cmd::Edit(r) => cmd::edit::run(r.args),
        Cmd::Voice(r) => cmd::voice::run(r.args),
        Cmd::Monitors(r) => cmd::monitors::run(r.args),
        Cmd::Audio(r) => cmd::audio::run(r.args),
        Cmd::App(r) => cmd::app::run(r.args),
        Cmd::Media(r) => cmd::media::run(r.args),
        Cmd::Config(r) => cmd::config::run(r.args),
        Cmd::Search(r) => cmd::search::run(r.args),
        Cmd::Settings(r) => cmd::settings::run(r.args),
        Cmd::Mcp(r) => cmd::mcp::run(r.args),
        Cmd::Drop(r) => cmd::drop::run(r.args),
        Cmd::Tunnel(r) => cmd::tunnel::run(r.args),
        Cmd::Update(r) => cmd::update::run(r.args),
        Cmd::Doctor(r) => cmd::doctor::run(r.args),
        Cmd::Init { shell } => cmd::init::run(vec![shell]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aliases() {
        assert!(alias("ee").is_some());
        assert!(alias("bt").is_some());
        assert!(alias("dr").is_some());
        assert!(alias("magic").is_none());
        for a in cmd::update::ALIASES {
            assert!(alias(a).is_some(), "{a}");
        }
    }

    #[test]
    fn overview_lists_the_installed_aliases() {
        assert!(
            OVERVIEW.contains(&format!("({})", cmd::update::ALIASES.join(", "))),
            "OVERVIEW and update::ALIASES differ"
        );
    }

    /// Every tool has a tile on the landing page, a docs section with a working anchor, a row in
    /// the docs overview table and a mention in the README.
    #[test]
    fn every_tool_is_on_the_site() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let read = |p: &str| std::fs::read_to_string(root.join(p)).unwrap();
        let (landing, docs, readme) = (
            read("site/pages/index.html"),
            read("site/pages/docs.md"),
            read("README.md"),
        );
        let table = docs
            .lines()
            .find(|l| l.starts_with("structured-list Alias,Subcommand,"))
            .expect("docs overview table");
        let mut missing = Vec::new();
        for c in Cli::command().get_subcommands() {
            let name = c.get_name();
            let full = format!("magic {name}");
            if !table.contains(&format!(",{full},")) && !table.contains(&format!(",{full} <")) {
                missing.push(format!("{full}: no row in the docs overview table"));
            }
            // Setup commands, not tools: described under Install and Shell integration.
            if matches!(name, "update" | "doctor" | "init") {
                continue;
            }
            if !readme.contains(&format!("`{full}`")) {
                missing.push(format!("{full}: not in README.md"));
            }
            let Some(tile) = landing
                .lines()
                .find(|l| l.contains(&format!("\"cmd\": \"{full}\"")))
            else {
                missing.push(format!("{full}: no tile in site/pages/index.html"));
                continue;
            };
            let doc = tile
                .split_once("\"doc\": \"")
                .and_then(|(_, r)| r.split_once('"'))
                .map_or("", |(d, _)| d);
            if !docs.contains(&format!("<a id=\"{doc}\"></a>\n\n## {doc}: ")) {
                missing.push(format!("{full}: no docs section behind /docs/#{doc}"));
            }
        }
        assert!(missing.is_empty(), "{}", missing.join("\n"));
    }
}
