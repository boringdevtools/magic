//! `magic shot` (`ss`): screenshot (grim + slurp), annotate in `magic-palette annotate`,
//! then copy and/or save. Plan: `docs/plans/shot-plan.md`.

pub(super) mod capture;
pub(super) mod config;
pub(super) mod output;
mod state;
mod text;

use anyhow::{Context, Result, bail};
use capture::{Got, Kind};
use clap::{Args, Parser, Subcommand};
use config::Action;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Exit code for Esc in slurp or the editor.
pub(super) const CANCELLED: i32 = 3;

#[derive(Parser)]
#[command(
    name = "magic shot",
    about = "Screenshot, annotate, copy/save (alias: ss). Default: region",
    after_help = "Config: $XDG_CONFIG_HOME/magic/shot.toml (`magic shot config --init`).\nExit: 0 ok, 1 error, 2 usage, 3 cancelled."
)]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Sub>,
    #[command(flatten)]
    take: Take,
}

#[derive(Subcommand)]
enum Sub {
    /// Drag a region (slurp)
    Region,
    /// The active window (--pick: click a window)
    Window {
        #[arg(long)]
        pick: bool,
    },
    /// The focused output (--all: every output)
    Screen {
        #[arg(long)]
        all: bool,
    },
    /// Copy the text or the QR code in a region (tesseract, zbarimg)
    Text,
    /// Copy the last saved screenshot again
    Last,
    /// Open the screenshot folder
    Open,
    /// Show the effective config; --init writes a commented one
    Config {
        #[arg(long)]
        init: bool,
    },
}

#[derive(Args, Clone, Default)]
struct Take {
    /// Skip the editor
    #[arg(long, global = true)]
    no_edit: bool,
    /// Copy only
    #[arg(long, global = true, conflicts_with_all = ["save", "both"])]
    copy: bool,
    /// Save only
    #[arg(long, global = true, conflicts_with = "both")]
    save: bool,
    /// Copy and save
    #[arg(long, global = true)]
    both: bool,
}

impl Take {
    fn action(&self, default: Action) -> Action {
        match (self.copy, self.save, self.both) {
            (true, _, _) => Action::Copy,
            (_, true, _) => Action::Save,
            (_, _, true) => Action::Both,
            _ => default,
        }
    }
}

/// What the editor printed.
#[derive(Debug, PartialEq)]
struct Edited {
    /// `None` = cancelled.
    action: Option<Action>,
    color: Option<u8>,
    tool: Option<String>,
}

/// The last JSON line of the editor's stdout.
fn parse_edited(stdout: &str) -> Option<Edited> {
    let v: serde_json::Value = stdout
        .lines()
        .rev()
        .find_map(|l| serde_json::from_str(l.trim()).ok())?;
    let a = v["action"].as_str()?;
    let action = if a == "cancel" {
        None
    } else {
        Some(Action::parse(a)?)
    };
    Some(Edited {
        action,
        color: v["color"].as_u64().filter(|c| *c <= 9).map(|c| c as u8),
        tool: v["tool"]
            .as_str()
            .filter(|t| matches!(*t, "rect" | "arrow"))
            .map(String::from),
    })
}

/// `magic-palette annotate …` argv (contract in the plan).
fn annotate_args(
    input: &Path,
    out: &Path,
    cfg: &config::Config,
    st: &state::State,
    action: Action,
) -> Vec<String> {
    [
        "annotate",
        "--in",
        &input.display().to_string(),
        "--out",
        &out.display().to_string(),
        "--colors",
        &cfg.colors.join(","),
        "--color",
        &st.color.to_string(),
        "--tool",
        &st.tool,
        "--width",
        &cfg.width.to_string(),
        "--action",
        action.name(),
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

pub(super) struct Env {
    pub(super) cfg: config::Config,
    cfg_path: PathBuf,
    state_path: PathBuf,
    home: PathBuf,
}

impl Env {
    /// A folder of the config.
    pub(super) fn folder(&self, dir: &str) -> PathBuf {
        PathBuf::from(crate::cmd::common::expand_home(
            dir,
            &self.home.to_string_lossy(),
        ))
    }
}

pub(super) fn load_env() -> Result<Env> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .context("HOME is not set")?;
    let cfg_path = config::path(std::env::var("XDG_CONFIG_HOME").ok().as_deref(), &home);
    let cfg = match std::fs::read_to_string(&cfg_path) {
        Ok(t) => {
            let (c, bad) = config::parse(&t);
            for b in bad {
                eprintln!("shot: {b}");
            }
            c
        }
        Err(_) => config::Config::default(),
    };
    let state_path = state::path(std::env::var("XDG_STATE_HOME").ok().as_deref(), &home);
    Ok(Env {
        cfg,
        cfg_path,
        state_path,
        home,
    })
}

fn dir(e: &Env) -> PathBuf {
    e.folder(&e.cfg.dir)
}

/// Copies what stands in a region.
fn read_text(e: &Env) -> Result<i32> {
    let geometry = match capture::region(Kind::Region)? {
        Got::Target(capture::Target::Geometry(g)) => g,
        _ => return Ok(CANCELLED),
    };
    let shot = tempfile::Builder::new()
        .prefix("magic-shot-")
        .suffix(".png")
        .tempfile()?;
    capture::grim(&capture::Target::Geometry(geometry.clone()), shot.path())?;
    let text = text::read(shot.path(), &geometry, &e.cfg.text_languages)?;
    if text.is_empty() {
        bail!("nothing to read there");
    }
    println!("{text}");
    output::copy_as("text/plain;charset=utf-8", text.as_bytes())?;
    if e.cfg.notify {
        let mut start: String = text.chars().take(120).collect();
        if start.len() < text.len() {
            start.push('…');
        }
        crate::cmd::common::notify("copied", &start);
    }
    Ok(0)
}

fn editor() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok();
    super::palette::client::find_binary(
        exe.as_deref().and_then(Path::parent),
        std::env::var("PATH").ok().as_deref(),
    )
}

/// Returns the exit code (0 or [`CANCELLED`]).
fn take(e: &Env, kind: Kind, t: &Take) -> Result<i32> {
    let target = match capture::resolve(kind)? {
        Got::Cancelled => return Ok(CANCELLED),
        Got::Target(t) => t,
    };
    let shot = tempfile::Builder::new()
        .prefix("magic-shot-")
        .suffix(".png")
        .tempfile()?;
    capture::grim(&target, shot.path())?;
    let mut st = state::load(&e.state_path);
    let mut action = t.action(e.cfg.action);
    let edited = tempfile::Builder::new()
        .prefix("magic-shot-")
        .suffix(".png")
        .tempfile()?;
    let mut png = shot.path();
    match (t.no_edit, editor()) {
        (true, _) => {}
        (false, None) => {
            eprintln!("shot: magic-palette not found, skipping the editor (--no-edit)")
        }
        (false, Some(bin)) => {
            let out = Command::new(&bin)
                .args(annotate_args(
                    shot.path(),
                    edited.path(),
                    &e.cfg,
                    &st,
                    action,
                ))
                .stdin(std::process::Stdio::null())
                .output()
                .with_context(|| format!("run {}", bin.display()))?;
            if !out.status.success() {
                bail!(
                    "editor failed: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                );
            }
            let r = parse_edited(&String::from_utf8_lossy(&out.stdout))
                .context("editor printed no result line")?;
            st.color = r.color.unwrap_or(st.color);
            st.tool = r.tool.unwrap_or(st.tool);
            let Some(a) = r.action else {
                let _ = state::save(&e.state_path, &st);
                return Ok(CANCELLED);
            };
            if std::fs::metadata(edited.path()).map_or(0, |m| m.len()) == 0 {
                bail!("editor wrote no image to {}", edited.path().display());
            }
            action = a;
            png = edited.path();
        }
    }
    // Save first: a missing clipboard tool must not lose the capture.
    let mut msg = Vec::new();
    if action.saves() {
        let to = output::save(png, &dir(e), &output::stamp(&e.cfg.name))?;
        println!("{}", to.display());
        msg.push(format!("saved {}", to.display()));
        st.last = Some(to.display().to_string());
    }
    let copied = if action.copies() {
        output::copy(png)
    } else {
        Ok(())
    };
    if action.copies() && copied.is_ok() {
        msg.insert(0, "copied".to_string());
    }
    if let Err(err) = state::save(&e.state_path, &st) {
        eprintln!("shot: state: {err:#}");
    }
    if e.cfg.notify && !msg.is_empty() {
        crate::cmd::common::notify("shot", &msg.join(", "));
    }
    copied?;
    Ok(0)
}

fn do_config(e: &Env, init: bool) -> Result<()> {
    if init {
        if e.cfg_path.exists() {
            bail!("{} exists, not overwriting", e.cfg_path.display());
        }
        if let Some(d) = e.cfg_path.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(&e.cfg_path, config::TEMPLATE)?;
        eprintln!("shot: wrote {}", e.cfg_path.display());
        return Ok(());
    }
    let c = &e.cfg;
    println!("# {}", e.cfg_path.display());
    println!("dir = {:?}\nname = {:?}", c.dir, c.name);
    println!("colors = {:?}", c.colors);
    println!(
        "record_dir = {:?}\nrecord_sound = {:?}\ntext_languages = {:?}",
        c.record_dir,
        c.record_sound.name(),
        c.text_languages
    );
    println!(
        "width = {}\naction = {:?}\nnotify = {}",
        c.width,
        c.action.name(),
        c.notify
    );
    Ok(())
}

pub fn run(args: Vec<String>) -> Result<()> {
    let cli = match Cli::try_parse_from(std::iter::once("shot".to_string()).chain(args)) {
        Ok(c) => c,
        Err(err) => {
            use clap::error::ErrorKind::{DisplayHelp, DisplayVersion};
            let ok = matches!(err.kind(), DisplayHelp | DisplayVersion);
            err.print()?;
            if ok {
                return Ok(());
            }
            std::process::exit(2);
        }
    };
    let e = load_env()?;
    let kind = match cli.cmd {
        None | Some(Sub::Region) => Kind::Region,
        Some(Sub::Window { pick }) => Kind::Window { pick },
        Some(Sub::Screen { all }) => {
            if all {
                Kind::All
            } else {
                Kind::Screen
            }
        }
        Some(Sub::Config { init }) => return do_config(&e, init),
        Some(Sub::Text) => {
            let code = read_text(&e).inspect_err(|err| {
                // From a key nobody sees stderr.
                if !std::io::IsTerminal::is_terminal(&std::io::stderr()) {
                    crate::cmd::common::notify("shot", &format!("{err:#}"));
                }
            })?;
            if code != 0 {
                std::process::exit(code);
            }
            return Ok(());
        }
        Some(Sub::Last) => {
            let st = state::load(&e.state_path);
            let last = st.last.context("no saved screenshot yet")?;
            output::copy(Path::new(&last))?;
            println!("{last}");
            return Ok(());
        }
        Some(Sub::Open) => {
            let d = dir(&e);
            std::fs::create_dir_all(&d)?;
            let opener = if cfg!(target_os = "macos") {
                "open"
            } else {
                "xdg-open"
            };
            Command::new(opener)
                .arg(&d)
                .spawn()
                .with_context(|| format!("run {opener}"))?;
            return Ok(());
        }
    };
    let code = take(&e, kind, &cli.take)?;
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(a: &[&str]) -> Cli {
        Cli::try_parse_from(std::iter::once("shot").chain(a.iter().copied())).unwrap()
    }

    #[test]
    fn cli_shapes() {
        assert!(parse(&[]).cmd.is_none());
        assert!(parse(&["--no-edit", "--copy"]).take.no_edit);
        let c = parse(&["window", "--pick", "--save"]);
        assert!(matches!(c.cmd, Some(Sub::Window { pick: true })) && c.take.save);
        let c = parse(&["--no-edit", "window"]);
        assert!(c.take.no_edit && matches!(c.cmd, Some(Sub::Window { pick: false })));
        assert!(matches!(
            parse(&["screen", "--all"]).cmd,
            Some(Sub::Screen { all: true, .. })
        ));
        assert!(Cli::try_parse_from(["shot", "--copy", "--save"]).is_err());
        assert!(Cli::try_parse_from(["shot", "nope"]).is_err());
    }

    #[test]
    fn action_from_flags_or_config() {
        let t = Take::default();
        assert_eq!(t.action(Action::Save), Action::Save);
        let t = Take {
            copy: true,
            ..Take::default()
        };
        assert_eq!(t.action(Action::Both), Action::Copy);
    }

    #[test]
    fn edited_line() {
        assert_eq!(
            parse_edited("log\n{\"action\":\"copy\",\"color\":3,\"tool\":\"arrow\"}\n"),
            Some(Edited {
                action: Some(Action::Copy),
                color: Some(3),
                tool: Some("arrow".into())
            })
        );
        assert_eq!(
            parse_edited("{\"action\":\"cancel\",\"color\":12,\"tool\":\"pen\"}"),
            Some(Edited {
                action: None,
                color: None,
                tool: None
            })
        );
        assert_eq!(parse_edited("{\"action\":\"print\"}"), None);
        assert_eq!(parse_edited(""), None);
    }

    #[test]
    fn annotate_argv() {
        let cfg = config::Config::default();
        let st = state::State {
            color: 2,
            tool: "arrow".into(),
            ..state::State::default()
        };
        let a = annotate_args(
            Path::new("/i.png"),
            Path::new("/o.png"),
            &cfg,
            &st,
            Action::Copy,
        );
        assert_eq!(
            a,
            [
                "annotate",
                "--in",
                "/i.png",
                "--out",
                "/o.png",
                "--colors",
                &cfg.colors.join(","),
                "--color",
                "2",
                "--tool",
                "arrow",
                "--width",
                "4",
                "--action",
                "copy"
            ]
        );
    }
}
