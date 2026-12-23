//! `magic changes` (`cg`): git changes TUI. Plan: `docs/plans/changes-plan.md`.

pub mod app;
pub mod git;
pub mod parse;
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
    let root = std::path::PathBuf::from(root);
    let git = git::Git::open(&root).map_err(|e| anyhow::anyhow!("changes: {e}"))?;
    run_tui(&git, &root)
}

/// `$VISUAL`, else `$EDITOR`; `None` = use vv.
fn editor(var: impl Fn(&str) -> Option<String>) -> Option<String> {
    ["VISUAL", "EDITOR"]
        .iter()
        .find_map(|k| var(k).filter(|v| !v.trim().is_empty()))
}

/// Run the editor on `root/path` with stdio on the tty.
///
/// Without an editor set, this binary runs again as `vv` (argv0 alias of
/// `magic`; the `vv` binary ignores it), so vv draws on the tty even when
/// our stdout is not one.
fn edit(root: &Path, path: &str) -> anyhow::Result<()> {
    let tty = || {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/tty")
    };
    let mut cmd = match editor(|k| std::env::var(k).ok()) {
        Some(ed) => {
            let mut parts = ed.split_whitespace();
            let mut cmd = Command::new(parts.next().unwrap_or("vi"));
            cmd.args(parts);
            cmd
        }
        None => {
            #[allow(unused_mut)]
            let mut cmd = Command::new(std::env::current_exe()?);
            #[cfg(unix)]
            std::os::unix::process::CommandExt::arg0(&mut cmd, "vv");
            cmd
        }
    };
    cmd.arg(root.join(path))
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
    let pal = crate::app::Styles::from_env();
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

#[cfg(test)]
mod tests {
    use super::editor;

    #[test]
    fn editor_prefers_visual_and_skips_blank() {
        let env = |v: &'static str, e: &'static str| {
            move |k: &str| Some(if k == "VISUAL" { v } else { e }.to_string())
        };
        assert_eq!(editor(env("a", "b")).as_deref(), Some("a"));
        assert_eq!(editor(env(" ", "b -w")).as_deref(), Some("b -w"));
        assert_eq!(editor(env("", "")), None);
        assert_eq!(editor(|_| None), None);
    }
}
