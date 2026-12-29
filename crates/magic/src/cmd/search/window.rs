//! The workspace of a search: the page with answer and sources (`serve.rs`; a terminal window where there is no
//! browser), and Claude beside it. One search
//! at a time; opening another one replaces both windows, and Claude goes on where it was.

use super::config::Config;
use super::results::Stage;
use super::store::{Entry, Store};
use super::{account, claude};
use crate::cmd::common::{have, which};
use crate::cmd::page;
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
    // What the holder has written stays.
    let mut how = std::fs::OpenOptions::new();
    let f = how
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir().join(name))?;
    Ok(f.try_lock().is_ok().then_some(f))
}

fn there(name: &str) -> bool {
    matches!(hold(name), Ok(None))
}

fn until(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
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
const ORDER: &str = "open.json";
/// Held by the server while somebody has the page open.
const WATCHED: &str = "watched.lock";
/// In the title of the page.
const TITLE: &str = " · magic search";

pub fn hold_watched() -> Option<std::fs::File> {
    hold(WATCHED).ok().flatten()
}

/// Whether Claude is there for this search; the one of the search before may still end.
pub fn claude_is(slug: &str) -> bool {
    let of = std::fs::read_to_string(dir().join(CLAUDE)).unwrap_or_default();
    of == slug && there(CLAUDE)
}

/// Leaves a message for the Claude of this search, which may have to be started.
pub fn tell(slug: &str, message: &str) -> Result<()> {
    if !have("claude") {
        bail!("Claude Code is not installed");
    }
    show(slug)?;
    std::fs::write(dir().join("message"), message)?;
    Ok(())
}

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

/// What the server of the page is to do next.
#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct Order {
    pub name: String,
    /// The engines are to be asked first.
    pub search: bool,
}

pub fn order() -> Option<Order> {
    let text = std::fs::read_to_string(dir().join(ORDER)).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn order_taken() {
    _ = std::fs::remove_file(dir().join(ORDER));
}

/// What the windows show from now on; nothing = the page with all searches, and no Claude.
pub fn show(slug: &str) -> Result<()> {
    if current().as_deref() != Some(slug) {
        std::fs::create_dir_all(dir())?;
        crate::cmd::teach::store::write_atomic(&dir().join("current"), slug.as_bytes(), None)?;
        _ = std::fs::remove_file(dir().join("message"));
    }
    Ok(())
}

/// Opens the search, or goes to it. `search` = the engines are to be asked first.
pub fn open(slug: &str, search: bool) -> Result<()> {
    if !desktop() {
        bail!("there is no desktop here for the windows\n  see: magic search show {slug}");
    }
    let cospace = magic_sys::cospace::detect();
    if cospace && let Err(e) = magic_sys::cospace::ctl(&["workspace", WORKSPACE]) {
        eprintln!("magic search: {e}");
    }
    let page = page::can_open();
    let same = current().as_deref() == Some(slug);
    show(slug)?;
    if page {
        let order = Order {
            name: slug.into(),
            search,
        };
        let order = serde_json::to_vec(&order)?;
        crate::cmd::teach::store::write_atomic(&dir().join(ORDER), &order, None)?;
        if !there(PAGES) {
            serve()?;
        }
        // The page is left and Claude right; the browser may take a while to start.
        until(Duration::from_secs(10), || {
            !dir().join(ORDER).exists() && there(WATCHED)
        });
    } else {
        if !same {
            until(Duration::from_secs(3), || !there(PAGES));
        }
        if !there(PAGES) && !slug.is_empty() {
            let mut args = vec!["show", slug, "--window"];
            if search {
                args.push("--search");
            }
            terminal(&args)?;
            until(Duration::from_secs(4), || there(PAGES));
        }
    }
    until(Duration::from_secs(6), || !there(CLAUDE) || claude_is(slug));
    if !slug.is_empty() && have("claude") && !there(CLAUDE) {
        terminal(&["claude", slug])?;
        until(Duration::from_secs(4), || there(CLAUDE));
    }
    if cospace && page {
        focus_page();
    }
    Ok(())
}

/// The keyboard belongs to the page, not to the window that came last.
fn focus_page() {
    let window = || {
        let all = magic_sys::cospace::state().ok()?.windows;
        all.into_iter().find(|w| w.title.contains(TITLE))
    };
    // The terminal of Claude takes the focus when it is drawn first.
    std::thread::sleep(Duration::from_millis(300));
    if let Some(w) = window() {
        _ = magic_sys::cospace::ctl(&["focus-window", &w.id.to_string()]);
    }
}

/// Starts the server in a process of its own.
fn serve() -> Result<()> {
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;
    let log = std::fs::File::create(dir().join("serve.log"))?;
    let mut c = std::process::Command::new(magic()?);
    c.args(["search", "serve"])
        .current_dir(fx::home())
        // It serves other searches too; each of them knows its account.
        .env_remove("CLAUDE_CONFIG_DIR")
        .env("MAGIC_EE_NO_TTY", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        .process_group(0);
    let mut child = c.spawn().context("cannot start the page")?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Whether the windows have gone on to another search.
pub fn replaced(slug: &str) -> bool {
    current().as_deref() != Some(slug)
}

/// Tells Claude something, in its window or in a new one.
pub fn ask(slug: &str, message: &str) -> Result<()> {
    tell(slug, message)?;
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
    // Somebody who only looks holds it for a moment too.
    let mut lock = None;
    until(Duration::from_secs(3), || !there(CLAUDE));
    until(Duration::from_secs(1), || {
        lock = hold(CLAUDE).ok().flatten();
        lock.is_some()
    });
    let Some(mut lock) = lock else {
        bail!("Claude is there already");
    };
    let slug = e.slug.as_str();
    lock.set_len(0)?;
    lock.write_all(slug.as_bytes())?;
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
