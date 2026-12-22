//! Command line entry, shared by the `vv` binary and `magic vv`.

use ratatui::crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event, KeyEventKind,
};
use std::path::PathBuf;

use crate::app::{App, default_dir};

const HELP: &str = "vv: tiny terminal file viewer/editor\n\nusage: vv [path]   (default: .)\n\nTree: j k h l, Enter open, R refresh, . hidden, Tab switch focus, Space e toggle tree, q quit\nEditor: arrows, Ctrl-s save, Ctrl-q quit";

/// Restores the terminal on drop (the panic hook from `ratatui::init` covers panics).
struct Restore;
impl Drop for Restore {
    fn drop(&mut self) {
        let _ = ratatui::crossterm::execute!(
            std::io::stdout(),
            DisableMouseCapture,
            DisableBracketedPaste
        );
        ratatui::restore();
    }
}

/// Run with the arguments after the program name; returns the exit code (0, 1 error, 2 usage).
pub fn run(args: impl Iterator<Item = String>) -> u8 {
    let mut path = PathBuf::from(".");
    for a in args {
        match a.as_str() {
            "-h" | "--help" => {
                println!("{HELP}");
                return 0;
            }
            s if s.starts_with('-') && s != "-" => {
                eprintln!("vv: unknown option {s}");
                return 2;
            }
            _ => path = PathBuf::from(a),
        }
    }
    match tui(&path) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("vv: {e}");
            1
        }
    }
}

fn tui(path: &std::path::Path) -> std::io::Result<()> {
    let mut app = App::new(path)
        .map_err(|e| std::io::Error::new(e.kind(), format!("{}: {e}", path.display())))?;
    let env = std::env::var_os;
    if let Some(dir) = default_dir(env("XDG_STATE_HOME"), env("HOME")) {
        app.enable_session(dir);
    }
    let mut term = ratatui::try_init()?;
    let _guard = Restore;
    ratatui::crossterm::execute!(std::io::stdout(), EnableBracketedPaste, EnableMouseCapture)?;
    while !app.quit {
        term.draw(|f| app.draw(f))?;
        if !event::poll(std::time::Duration::from_millis(50))? {
            app.tick();
            continue;
        }
        match event::read()? {
            Event::Key(k) if k.kind != KeyEventKind::Release => app.key(k),
            Event::Paste(s) => app.paste(&s),
            Event::Mouse(m) => app.mouse(m),
            Event::Resize(..) => {
                term.autoresize()?;
                continue; // redraw at once
            }
            _ => {}
        }
        app.tick();
    }
    Ok(())
}
