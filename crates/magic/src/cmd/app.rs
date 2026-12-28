//! `magic app`: web apps from one list (`apps.toml`). `sync` hands the list to Chrome, which
//! installs them; `open` goes to an app's window, or starts the app if it has none.

mod chrome;
pub(super) mod config;
mod desktop;

use crate::cmd::common::{self, usage_error, which};
use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use config::App;
use desktop::Desktop;
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// A second key press while the app starts must not open it twice.
const STARTING: Duration = Duration::from_secs(2);

const EXAMPLE: &str = "\
[[app]]
name = \"WhatsApp\"
url = \"https://web.whatsapp.com/\"
profile = \"Work\"   # Chrome profile, by its name or folder; leave it out for the usual one";

#[derive(Parser)]
#[command(
    name = "magic app",
    about = "Web apps as native apps, in Chrome. Without a command: list them",
    after_help = "The list is ~/.config/magic/apps.toml, one [[app]] with name, url and profile each. \
`magic app sync` gives it to Chrome (with sudo, only if it changed); Chrome then installs the \
apps by itself and removes the ones you took off the list. NAME is an app's name or a part of it.\n\
Exit: 0 ok, 1 error, 2 usage."
)]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Sub>,
}

#[derive(Subcommand)]
enum Sub {
    /// Show the apps, and which are installed
    #[command(visible_alias = "ls")]
    List {
        #[arg(long)]
        json: bool,
    },
    /// Go to the app's window, or start the app
    Open {
        #[arg(required = true)]
        name: Vec<String>,
    },
    /// Let Chrome install the apps of the list
    Sync {
        /// Only print the file that Chrome would get
        #[arg(long)]
        print: bool,
    },
}

pub fn run(args: Vec<String>) -> Result<()> {
    let cli = Cli::parse_from(std::iter::once("magic app".to_string()).chain(args));
    match cli.cmd.unwrap_or(Sub::List { json: false }) {
        Sub::List { json } => list(json),
        Sub::Open { name } => open(&name.join(" ")),
        Sub::Sync { print } => sync(print),
    }
}

fn config_home() -> PathBuf {
    match std::env::var("XDG_CONFIG_HOME") {
        Ok(x) if !x.is_empty() => PathBuf::from(x),
        _ => PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".config"),
    }
}

pub(crate) fn config_file() -> PathBuf {
    config_home().join("magic/apps.toml")
}

/// `usual` is the Chrome profile of apps without one.
fn load(usual: impl FnOnce() -> Option<String>) -> Result<Vec<App>> {
    let file = config_file();
    let text = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            bail!(
                "no apps yet: write {}, for example\n\n{EXAMPLE}",
                file.display()
            )
        }
        Err(e) => return Err(e).with_context(|| file.display().to_string()),
    };
    let mut apps = config::parse(&text).with_context(|| file.display().to_string())?;
    let known = std::fs::read_to_string(config_home().join("google-chrome/Local State"))
        .map(|t| palette_core::claude_conf::chrome_profiles(&t))
        .unwrap_or_default();
    if apps.iter().any(|a| a.profile.is_empty()) {
        let usual = usual().unwrap_or_else(|| "Default".into());
        for a in apps.iter_mut().filter(|a| a.profile.is_empty()) {
            a.profile.clone_from(&usual);
        }
    }
    for a in &mut apps {
        a.profile = chrome::profile_dir(&known, &a.profile);
    }
    Ok(apps)
}

fn list(json: bool) -> Result<()> {
    let apps = load(chrome_profile)?;
    let entries = chrome::installed();
    let ready = |a: &App| chrome::entry(&entries, &apps, a).is_some();
    if json {
        let v: Vec<_> = apps
            .iter()
            .map(|a| {
                serde_json::json!({
                    "name": a.name, "url": a.url, "profile": a.profile, "installed": ready(a),
                })
            })
            .collect();
        println!("{}", serde_json::json!({ "apps": v }));
        return Ok(());
    }
    let width = apps.iter().map(|a| a.name.chars().count()).max();
    for a in &apps {
        let mark = if ready(a) {
            "installed    "
        } else {
            "not installed"
        };
        println!("{:w$}  {mark}  {}", a.name, a.url, w = width.unwrap_or(0));
    }
    if !apps.iter().all(ready) {
        println!("\nChrome installs the missing ones after `magic app sync`, while it runs.");
    }
    Ok(())
}

/// The Chrome profile that belongs to the desktop as it is now.
fn chrome_profile() -> Option<String> {
    Desktop::detect()?.chrome_profile()
}

fn open(name: &str) -> Result<()> {
    let apps = load(chrome_profile)?;
    let app = config::find(&apps, name).unwrap_or_else(|e| usage_error("app", &e));
    let entries = chrome::installed();
    let entry = chrome::entry(&entries, &apps, app);
    let mut ids = vec![chrome::page_class(app)];
    // The installed app first: it is the one `open` starts from now on.
    ids.extend(entry.map(|e| e.class.clone()));
    ids.reverse();
    if let Some(desktop) = Desktop::detect() {
        match desktop.windows() {
            Ok(windows) => {
                let hit = ids.iter().find_map(|i| windows.iter().find(|w| w.1 == *i));
                if let Some((id, _)) = hit {
                    return desktop.focus(id);
                }
            }
            // An app that opens twice is better than none.
            Err(e) => eprintln!("app: cannot look for its window: {e:#}"),
        }
    }
    if just_started(app) {
        return Ok(());
    }
    let chrome = ["google-chrome", "google-chrome-stable"]
        .iter()
        .find_map(|b| which(b))
        .context("google-chrome is not installed")?;
    Command::new(chrome)
        .arg(format!("--profile-directory={}", app.profile))
        .arg(chrome::start_flag(app, entry))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .context("cannot start Chrome")?;
    Ok(())
}

/// Whether the last start is less than `STARTING` ago; notes this one if not.
fn just_started(app: &App) -> bool {
    let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()) else {
        return false;
    };
    let dir = PathBuf::from(dir).join("magic");
    let file = dir.join(format!("app-{}", config::slug(&app.name)));
    let age = std::fs::metadata(&file)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok());
    if age.is_some_and(|a| a < STARTING) {
        return true;
    }
    let _ = std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&file, ""));
    false
}

fn sync(print: bool) -> Result<()> {
    let apps = load(|| None)?;
    let want = chrome::policy(&apps);
    if print {
        print!("{want}");
        return Ok(());
    }
    let file = chrome::policy_file();
    for other in chrome::other_lists(&file) {
        eprintln!(
            "app: {} has a list of apps too, and Chrome uses only one of them; delete it",
            other.display()
        );
    }
    let have = std::fs::read_to_string(&file).unwrap_or_default();
    if have == want {
        println!("Chrome has the list already ({} apps)", apps.len());
        return Ok(());
    }
    let (old, new) = (chrome::names(&have), chrome::names(&want));
    for n in new.iter().filter(|n| !old.contains(n)) {
        println!("+ {n}");
    }
    for n in old.iter().filter(|n| !new.contains(n)) {
        println!("- {n}");
    }
    write_as_root(&file, &want)?;
    println!("Chrome installs or removes them while it runs, in each of its profiles.");
    Ok(())
}

fn write_as_root(file: &Path, text: &str) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new()?;
    tmp.write_all(text.as_bytes())?;
    if !common::have("sudo") {
        bail!("sudo is needed to write {}", file.display());
    }
    println!("sudo writes {}", file.display());
    let ok = Command::new("sudo")
        .args(["install", "-D", "-m", "644"])
        .arg(tmp.path())
        .arg(file)
        .status()?
        .success();
    if !ok {
        bail!("{} was not written", file.display());
    }
    Ok(())
}

/// For `magic doctor`: what is wrong and how to fix it; `None` without a list.
pub(crate) fn check() -> Option<Result<usize, (String, String)>> {
    if !config_file().exists() {
        return None;
    }
    let apps = match load(|| None) {
        Ok(a) => a,
        Err(e) => return Some(Err((format!("{e:#}"), "fix apps.toml".into()))),
    };
    let have = std::fs::read_to_string(chrome::policy_file()).unwrap_or_default();
    Some(if have == chrome::policy(&apps) {
        Ok(apps.len())
    } else {
        Err((
            "Chrome does not have the current apps.toml".into(),
            "magic app sync".into(),
        ))
    })
}
