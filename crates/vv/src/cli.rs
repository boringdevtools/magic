//! Command line entry, shared by the `vv` binary and `magic vv`.

use ratatui::crossterm::event::{
    self, DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
    EnableFocusChange, EnableMouseCapture, Event, KeyEventKind,
};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

#[cfg(unix)]
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};

use crate::app::{App, default_dir};

const HELP: &str = "vv: tiny terminal file viewer/editor\n\nusage: vv [path]   (default: .)\n\nTree: j k h l, Enter open, R refresh, . hidden, Tab switch focus, Space e toggle tree, q quit\nEditor: vim-like keys, Ctrl-s save, Ctrl-q quit, Ctrl-n/p complete (insert)\n\
Find: Space f files, Space / grep, Space s/S symbols, gd definition, gr references, Space R replace\n\
Run: Space r task, :!cmd\n\nF1 lists all keys.";

/// Restores the terminal on drop (the panic hook from `ratatui::init` covers panics).
struct Restore;
impl Drop for Restore {
    fn drop(&mut self) {
        let _ = ratatui::crossterm::execute!(
            std::io::stdout(),
            DisableMouseCapture,
            DisableFocusChange,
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
    app.set_clipboard(crate::app::system_clipboard());
    let env = std::env::var_os;
    if let Some(dir) = default_dir(env("XDG_STATE_HOME"), env("HOME")) {
        app.enable_session(dir);
    }
    // A signal ends the loop, so the job is killed and the session saved like on quit.
    let stop = Arc::new(AtomicBool::new(false));
    #[cfg(unix)]
    for signal in [SIGHUP, SIGINT, SIGTERM] {
        signal_hook::flag::register(signal, stop.clone())?;
    }
    let mut term = ratatui::try_init()?;
    let guard = Restore;
    ratatui::crossterm::execute!(
        std::io::stdout(),
        EnableBracketedPaste,
        EnableFocusChange,
        EnableMouseCapture
    )?;
    let done = events(&mut app, &mut term, &stop);
    let signalled = stop.load(Ordering::Relaxed);
    if signalled || done.is_err() {
        app.shutdown();
    }
    // Kill the job before restoring, which may fail loudly on a terminal that is gone.
    app.stop_job();
    drop(guard);
    app.wait_git(|| {
        let _ = writeln!(std::io::stderr(), "vv: waiting for git…");
    });
    // Drawing to a terminal that is gone fails; that is no error after a signal.
    if signalled { Ok(()) } else { done }
}

fn events(
    app: &mut App,
    term: &mut ratatui::DefaultTerminal,
    stop: &AtomicBool,
) -> std::io::Result<()> {
    // Read on a thread: on a closed terminal `read` spins and never returns.
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        loop {
            let e = event::read();
            let failed = e.is_err();
            if tx.send(e).is_err() || failed {
                break;
            }
        }
    });
    while !app.quit && !stop.load(Ordering::Relaxed) {
        term.draw(|f| app.draw(f))?;
        if let Some(seq) = app.take_escape() {
            let mut out = std::io::stdout();
            out.write_all(seq.as_bytes())?;
            out.flush()?;
        }
        let e = match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(e) => e?,
            Err(RecvTimeoutError::Timeout) => {
                app.tick();
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Err(std::io::Error::other("terminal input ended"));
            }
        };
        match e {
            Event::Key(k) if k.kind != KeyEventKind::Release => app.key(k),
            Event::Paste(s) => app.paste(&s),
            Event::FocusGained => app.set_terminal_focus(true),
            Event::FocusLost => app.set_terminal_focus(false),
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
