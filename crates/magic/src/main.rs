mod cmd;
mod tui;

use clap::{Parser, Subcommand};
use std::path::Path;

#[derive(Parser)]
#[command(name = "magic", version, about = "ee/eee/rr/bt/share in one binary")]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// env switcher (ee)
    #[command(disable_help_flag = true)]
    Env(Raw),
    /// repo switcher (eee)
    #[command(disable_help_flag = true)]
    Repo(Raw),
    /// run (rr)
    #[command(disable_help_flag = true)]
    Run(Raw),
    /// terminal tools (bt)
    #[command(disable_help_flag = true)]
    Term(Raw),
    /// share
    #[command(disable_help_flag = true)]
    Share(Raw),
    /// power profile switcher (pp)
    #[command(disable_help_flag = true)]
    Power(Raw),
    /// live per-app resource view (ap)
    #[command(disable_help_flag = true)]
    Apps(Raw),
    /// update magic in place
    #[command(disable_help_flag = true)]
    Update(Raw),
    /// check dependencies and setup
    #[command(disable_help_flag = true)]
    Doctor(Raw),
    /// print shell integration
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
        _ => None,
    }
}

fn main() -> anyhow::Result<()> {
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
    match Cli::parse().command {
        Cmd::Env(r) => cmd::env::run(r.args),
        Cmd::Repo(r) => cmd::repo::run(r.args),
        Cmd::Run(r) => cmd::run::run(r.args),
        Cmd::Term(r) => cmd::term::run(r.args),
        Cmd::Share(r) => cmd::share::run(r.args),
        Cmd::Power(r) => cmd::power::run(r.args),
        Cmd::Apps(r) => cmd::apps::run(r.args),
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
        assert!(alias("magic").is_none());
    }
}
