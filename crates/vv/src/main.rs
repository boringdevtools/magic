use ratatui::crossterm::event::{self, Event, KeyEventKind};
use std::path::PathBuf;
use std::process::ExitCode;
use vv::app::App;

const HELP: &str = "vv: tiny terminal file viewer/editor\n\nusage: vv [path]   (default: .)\n\nTree: j k h l, Enter open, R refresh, . hidden, Tab switch focus, Space e toggle tree, q quit\nEditor: arrows, Ctrl-s save, Ctrl-q quit";

/// Restores the terminal on drop (the panic hook from `ratatui::init` covers panics).
struct Restore;
impl Drop for Restore {
    fn drop(&mut self) {
        ratatui::restore();
    }
}

fn main() -> ExitCode {
    let mut path = PathBuf::from(".");
    for a in std::env::args().skip(1) {
        match a.as_str() {
            "-h" | "--help" => {
                println!("{HELP}");
                return ExitCode::SUCCESS;
            }
            s if s.starts_with('-') && s != "-" => {
                eprintln!("vv: unknown option {s}");
                return ExitCode::from(2);
            }
            _ => path = PathBuf::from(a),
        }
    }
    match run(&path) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("vv: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(path: &std::path::Path) -> std::io::Result<()> {
    let mut app = App::new(path)
        .map_err(|e| std::io::Error::new(e.kind(), format!("{}: {e}", path.display())))?;
    let mut term = ratatui::try_init()?;
    let _guard = Restore;
    while !app.quit {
        term.draw(|f| app.draw(f))?;
        if !event::poll(std::time::Duration::from_millis(50))? {
            app.tick();
            continue;
        }
        if let Event::Key(k) = event::read()?
            && k.kind != KeyEventKind::Release
        {
            app.key(k);
        }
        app.tick();
    }
    Ok(())
}
