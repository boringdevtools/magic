//! The workspace of a search: the window with answer and pages, and Claude beside it. One search
//! at a time; opening another one replaces both windows, and Claude goes on where it was.

use super::config::Config;
use super::results::Stage;
use super::store::{Entry, Store};
use super::{account, claude};
use crate::cmd::common::{have, which};
use anyhow::{Context, Result, bail};
use palette_core::fx::{self, term};
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// On cospace; other desktops take the windows where the user is.
const WORKSPACE: &str = "search";

fn dir() -> PathBuf {
    let run = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty());
    match run {
        Some(d) => PathBuf::from(d).join("magic/search"),
        None => Store::from_env().cache.join("run"),
    }
}

/// The search that the windows show.
pub fn current() -> Option<String> {
    let text = std::fs::read_to_string(dir().join("current")).ok()?;
    Some(text.trim().to_owned())
}

/// Held by a window for as long as it is there. `None` = there is one already.
fn hold(name: &str) -> Result<Option<std::fs::File>> {
    std::fs::create_dir_all(dir())?;
    let f = std::fs::File::create(dir().join(name))?;
    Ok(f.try_lock().is_ok().then_some(f))
}

fn there(name: &str) -> bool {
    matches!(hold(name), Ok(None))
}

fn until(limit: Duration, done: impl Fn() -> bool) -> bool {
    let end = Instant::now() + limit;
    while !done() {
        if Instant::now() > end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    true
}

const PAGES: &str = "pages.lock";
const CLAUDE: &str = "claude.lock";

pub fn hold_pages() -> Result<Option<std::fs::File>> {
    // The one before may still close.
    until(Duration::from_secs(2), || !there(PAGES));
    hold(PAGES)
}

fn magic() -> Result<String> {
    let own = std::env::current_exe().context("cannot find magic")?;
    // After an update the program of this process is gone.
    if own.exists() {
        return Ok(own.display().to_string());
    }
    let new = which("magic").context("cannot find magic")?;
    Ok(new.display().to_string())
}

/// A terminal window that runs `magic search <args>`.
fn terminal(args: &[&str]) -> Result<()> {
    let paths = palette_core::paths::Paths::from_env();
    let configured = std::fs::read_to_string(paths.settings_file())
        .ok()
        .and_then(|t| t.parse::<toml::Table>().ok())
        .and_then(|t| Some(t.get("terminal")?.as_str()?.to_owned()));
    let env = std::env::var("TERMINAL").ok();
    let mut argv = term::terminal_argv(configured.as_deref(), env.as_deref(), &term::on_path)
        .context("no terminal found; set `terminal` in palette.toml or $TERMINAL")?;
    let flags = term::exec_flags(&argv[0]);
    argv.extend(flags.iter().map(|f| (*f).to_owned()));
    argv.extend([magic()?, "search".into()]);
    argv.extend(args.iter().map(|a| (*a).to_owned()));
    fx::spawn_detached(&argv, Some(&fx::home())).map_err(anyhow::Error::msg)
}

pub fn desktop() -> bool {
    ["WAYLAND_DISPLAY", "DISPLAY"]
        .iter()
        .any(|v| std::env::var_os(v).is_some_and(|v| !v.is_empty()))
}

/// Opens the search, or goes to it. `search` = the engines are to be asked first.
pub fn open(slug: &str, search: bool) -> Result<()> {
    if !desktop() {
        bail!("there is no desktop here for the windows\n  see: magic search show {slug}");
    }
    if magic_sys::cospace::detect()
        && let Err(e) = magic_sys::cospace::ctl(&["workspace", WORKSPACE])
    {
        eprintln!("magic search: {e}");
    }
    let same = current().as_deref() == Some(slug);
    if !same {
        std::fs::create_dir_all(dir())?;
        std::fs::write(dir().join("current"), slug)?;
        _ = std::fs::remove_file(dir().join("message"));
        until(Duration::from_secs(3), || !there(PAGES) && !there(CLAUDE));
    }
    if !there(PAGES) {
        let mut args = vec!["show", slug, "--window"];
        if search {
            args.push("--search");
        }
        terminal(&args)?;
        // So that the pages are left and Claude right.
        until(Duration::from_secs(4), || there(PAGES));
    }
    if have("claude") && !there(CLAUDE) {
        terminal(&["claude", slug])?;
    }
    Ok(())
}

/// Whether the windows have gone on to another search.
pub fn replaced(slug: &str) -> bool {
    current().as_deref() != Some(slug)
}

/// Tells Claude something, in its window or in a new one.
pub fn ask(slug: &str, message: &str) -> Result<()> {
    if !have("claude") {
        bail!("Claude Code is not installed");
    }
    std::fs::create_dir_all(dir())?;
    std::fs::write(dir().join("current"), slug)?;
    std::fs::write(dir().join("message"), message)?;
    if !there(CLAUDE) {
        terminal(&["claude", slug])?;
    }
    Ok(())
}

fn take_message() -> Option<String> {
    let file = dir().join("message");
    let text = std::fs::read_to_string(&file).ok()?;
    _ = std::fs::remove_file(file);
    Some(text).filter(|t| !t.trim().is_empty())
}

/// Of this terminal window.
pub fn title(text: &str) {
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    print!("\x1b]2;{text}\x07");
    _ = std::io::stdout().flush();
}

/// The window of Claude: waits for the pages, then runs it and passes messages on.
pub fn claude(store: &Store, e: &Entry, c: &Config) -> Result<()> {
    until(Duration::from_secs(2), || !there(CLAUDE));
    let Some(_lock) = hold(CLAUDE)? else {
        bail!("Claude is there already");
    };
    let slug = e.slug.as_str();
    let cache = store.cache_of(slug);
    let who = account::of(store, e, c).map_err(anyhow::Error::msg);
    let who = match who {
        Ok(w) => w,
        Err(why) => {
            println!("{why}\n\nEnter closes this window.");
            _ = std::io::stdin().read_line(&mut String::new());
            return Ok(());
        }
    };
    let name = if who.name.is_empty() {
        "Claude".to_owned()
    } else {
        format!("Claude ({})", who.name)
    };
    title(&format!("{name}: {}", e.note.question));
    if e.note.answer.is_empty() {
        let mut said = String::new();
        let end = Instant::now() + Duration::from_secs(90);
        while Instant::now() < end && !replaced(slug) {
            let r = store.results(slug);
            if r.stage == Stage::Ready {
                break;
            }
            let line = r.runs_line();
            if line != said {
                // One line that changes.
                let short: String = line.chars().take(60).collect();
                print!("\r\x1b[2K  {short}");
                _ = std::io::stdout().flush();
                said = line;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    print!("\r\x1b[2K");
    _ = std::io::stdout().flush();
    let mut message = take_message();
    loop {
        if replaced(slug) {
            return Ok(());
        }
        let e = store.find(slug)?;
        let (id, old) = claude::session(&cache);
        let mut cmd = claude::answer(store, &e, c, &who);
        cmd.args([if old { "--resume" } else { "--session-id" }, &id]);
        // A finished search is only opened again: Claude waits for a question.
        if let Some(m) = message
            .take()
            .or_else(|| e.note.answer.is_empty().then(|| claude::task(&e)))
        {
            cmd.args(["--", &m]);
        }
        let start = Instant::now();
        let mut child = cmd.spawn().context("cannot run Claude Code")?;
        let ended = loop {
            if let Some(status) = child.try_wait()? {
                break Some(status);
            }
            if !old && start.elapsed() > Duration::from_secs(5) {
                claude::session_began(&cache, &id);
            }
            if replaced(slug) || dir().join("message").exists() {
                let pid = nix::unistd::Pid::from_raw(child.id() as i32);
                _ = nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGTERM);
                if !until(Duration::from_secs(5), || {
                    nix::sys::signal::kill(pid, None).is_err() || zombie(child.id())
                }) {
                    _ = child.kill();
                }
                _ = child.wait();
                clean();
                break None;
            }
            std::thread::sleep(Duration::from_millis(150));
        };
        if let Some(status) = ended {
            // The conversation may be gone, as after a change of the profile.
            if old && !status.success() && start.elapsed() < Duration::from_secs(5) {
                claude::forget_session(&cache);
                continue;
            }
            if !status.success() && start.elapsed() < Duration::from_secs(5) {
                println!("\nClaude Code ended with an error. Enter closes this window.");
                _ = std::io::stdin().read_line(&mut String::new());
            }
            return Ok(());
        }
        message = take_message();
    }
}

fn zombie(pid: u32) -> bool {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    stat.rsplit_once(") ")
        .is_some_and(|(_, s)| s.starts_with('Z'))
}

/// The terminal as it was before a program that did not clean up.
fn clean() {
    _ = std::process::Command::new("stty").arg("sane").status();
    print!("\x1b[?1049l\x1bc");
    _ = std::io::stdout().flush();
}
