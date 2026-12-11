//! `magic drive` (`dr`): encrypted two-way folder sync over rclone bisync.
//! Plan: docs/plans/drive-3-plan.md (decisions: drive-2-eval.md). Exit codes: 0 ok, 1 error,
//! 2 usage / invalid config / refused, 3 ee key locked, 4 drive blocked, held or needs resync.
mod args;
mod config;
mod key;
mod lease;
mod plan;
mod state;
mod status;

use std::fmt;
use std::path::PathBuf;

use anyhow::Result;

use self::args::{Action, USAGE};
use self::config::Config;

/// An error with its own exit code; `run_code` prints `drive: <msg>` (when not empty).
#[derive(Debug)]
pub struct Coded {
    pub code: i32,
    pub msg: String,
}

impl fmt::Display for Coded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.msg)
    }
}

impl std::error::Error for Coded {}

pub fn coded(code: i32, msg: impl Into<String>) -> Coded {
    Coded {
        code,
        msg: msg.into(),
    }
}

/// Entry for `main.rs`: exits the process with the code of the action.
pub fn run(args: Vec<String>) -> Result<()> {
    let code = run_code(&args);
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

/// Runs `args` and returns the exit code.
pub fn run_code(argv: &[String]) -> i32 {
    match dispatch(argv) {
        Ok(()) => 0,
        Err(c) => {
            if !c.msg.is_empty() {
                eprintln!("drive: {c}");
            }
            c.code
        }
    }
}

/// `$XDG_CONFIG_HOME/magic/drive.toml`, fallback `~/.config/magic/drive.toml`.
pub fn config_path() -> PathBuf {
    let base = match std::env::var_os("XDG_CONFIG_HOME") {
        Some(x) if !x.is_empty() => PathBuf::from(x),
        _ => home().join(".config"),
    };
    base.join("magic").join("drive.toml")
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// Reads the config; a missing file is an empty config, a bad one exit 2.
pub fn load_config() -> Result<Config, Coded> {
    let path = config_path();
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(coded(1, format!("{}: {e}", path.display()))),
    };
    config::parse(&text, &home()).map_err(|m| coded(2, format!("{}: {m}", path.display())))
}

fn dispatch(argv: &[String]) -> Result<(), Coded> {
    let action = match args::parse(argv) {
        Ok(a) => a,
        Err(m) => {
            eprintln!("drive: {m}");
            eprint!("{USAGE}");
            return Err(coded(2, ""));
        }
    };
    if action == Action::Help {
        print!("{USAGE}");
        return Ok(());
    }
    if action == Action::Config {
        return cmd_config();
    }
    let cfg = load_config()?;
    match action {
        Action::Help | Action::Config => Ok(()),
        a @ Action::Init { .. } => cmd_init(&cfg, a),
        a @ Action::Once { .. } => cmd_once(&cfg, a),
        a @ Action::Status { .. } => cmd_status(&cfg, a),
        a @ Action::Resync { .. } => cmd_resync(&cfg, a),
        a @ Action::KeyExport { .. } => cmd_key_export(&cfg, a),
        a @ Action::KeyImport { .. } => cmd_key_import(&cfg, a),
        a @ Action::Run { .. } => cmd_run(&cfg, a),
        a @ Action::Install { .. } => cmd_install(&cfg, a),
        a @ Action::Uninstall { .. } => cmd_uninstall(&cfg, a),
        a @ Action::Trash { .. } => cmd_trash(&cfg, a),
        a @ Action::Check { .. } => cmd_check(&cfg, a),
    }
}

fn not_implemented(what: &str) -> Result<(), Coded> {
    Err(coded(2, format!("{what}: not implemented")))
}

fn cmd_config() -> Result<(), Coded> {
    println!("{}", config_path().display());
    Ok(())
}

fn cmd_init(_cfg: &Config, _a: Action) -> Result<(), Coded> {
    not_implemented("init")
}

fn cmd_once(_cfg: &Config, _a: Action) -> Result<(), Coded> {
    not_implemented("once")
}

fn cmd_status(_cfg: &Config, _a: Action) -> Result<(), Coded> {
    not_implemented("status")
}

fn cmd_resync(_cfg: &Config, _a: Action) -> Result<(), Coded> {
    not_implemented("resync")
}

fn cmd_key_export(_cfg: &Config, _a: Action) -> Result<(), Coded> {
    not_implemented("key export")
}

fn cmd_key_import(_cfg: &Config, _a: Action) -> Result<(), Coded> {
    not_implemented("key import")
}

fn cmd_run(_cfg: &Config, _a: Action) -> Result<(), Coded> {
    not_implemented("run")
}

fn cmd_install(_cfg: &Config, _a: Action) -> Result<(), Coded> {
    not_implemented("install")
}

fn cmd_uninstall(_cfg: &Config, _a: Action) -> Result<(), Coded> {
    not_implemented("uninstall")
}

fn cmd_trash(_cfg: &Config, _a: Action) -> Result<(), Coded> {
    not_implemented("trash")
}

fn cmd_check(_cfg: &Config, _a: Action) -> Result<(), Coded> {
    not_implemented("check")
}
