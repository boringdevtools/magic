//! `magic changes` (`cg`): git changes TUI. Plan: `docs/plans/changes-plan.md`.
#![allow(dead_code)] // parent: remove once main.rs and the git layer are wired

pub mod app;
pub mod repo;
pub mod view;

use app::App;
use repo::Repo;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

const USAGE: &str = "usage: magic changes [-h|--help]\n\nTUI for the changes of the git repo in the current directory:\nfile list on the left, diff on the right.\nPress ? inside for the keys.\n";

pub fn run(args: Vec<String>) -> anyhow::Result<()> {
    match args.first().map(String::as_str) {
        None => {}
        Some("-h" | "--help") => {
            eprint!("{USAGE}");
            return Ok(());
        }
        Some(a) => {
            eprint!("changes: unknown argument '{a}'\n{USAGE}");
            std::process::exit(2);
        }
    }
    let out = Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let root = match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).trim().to_string(),
        _ => anyhow::bail!("changes: not a git repository"),
    };
    let _root = std::path::PathBuf::from(root);
    // parent: run_tui(&git::Git { root }, &root)
    anyhow::bail!("changes: git layer not wired yet")
}

/// Run `$VISUAL`/`$EDITOR`/vi on `root/path` with stdio on the tty.
fn edit(root: &Path, path: &str) -> anyhow::Result<()> {
    let ed = ["VISUAL", "EDITOR"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.trim().is_empty()))
        .unwrap_or_else(|| "vi".into());
    let tty = || {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/tty")
    };
    let mut parts = ed.split_whitespace();
    let mut cmd = Command::new(parts.next().unwrap_or("vi"));
    cmd.args(parts)
        .arg(root.join(path))
        .stdin(tty()?)
        .stdout(tty()?)
        .stderr(tty()?)
        .status()?;
    Ok(())
}

type Term = ratatui::Terminal<ratatui::backend::CrosstermBackend<std::fs::File>>;

fn enter(term: &mut Term) -> anyhow::Result<()> {
    use ratatui::crossterm::{cursor::Hide, execute, terminal::*};
    enable_raw_mode()?;
    execute!(term.backend_mut(), EnterAlternateScreen, Hide)?;
    // Full repaint without `Terminal::clear` (it would query the cursor via stdout).
    let a = term.get_frame().area();
    term.resize(ratatui::layout::Rect::new(0, 0, 0, 0))?;
    term.resize(a)?;
    Ok(())
}

fn leave(term: &mut Term) {
    use ratatui::crossterm::{cursor::Show, execute, terminal::*};
    let _ = execute!(term.backend_mut(), LeaveAlternateScreen, Show);
    let _ = disable_raw_mode();
}

#[allow(dead_code)]
pub fn run_tui(repo: &dyn Repo, root: &Path) -> anyhow::Result<()> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")?;
    let mut term = ratatui::Terminal::new(ratatui::backend::CrosstermBackend::new(file))?;
    enter(&mut term)?;
    let r = event_loop(&mut term, repo, root);
    leave(&mut term);
    r
}

fn event_loop(term: &mut Term, repo: &dyn Repo, root: &Path) -> anyhow::Result<()> {
    use ratatui::crossterm::event::{self, Event, KeyEventKind};
    let pal = crate::tui::Palette::from_env();
    let mut app = App::new();
    app.refresh(repo);
    while !app.quit {
        term.draw(|f| view::draw(f, &app, &pal))?;
        if event::poll(Duration::from_secs(2))? {
            if let Event::Key(k) = event::read()?
                && k.kind == KeyEventKind::Press
            {
                app.key(k, repo);
            }
        } else if app.mode == app::Mode::Normal || app.mode == app::Mode::Conflict {
            app.refresh(repo);
        }
        if let Some(p) = app.need_editor.take() {
            leave(term);
            if let Err(e) = edit(root, &p) {
                app.msg = format!("editor: {e}");
            }
            enter(term)?;
            app.refresh(repo);
        }
    }
    Ok(())
}
