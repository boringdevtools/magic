//! `magic env` (ee): fuzzy-pick a file in `~/.config/envvars` and print
//! `source <path>` on stdout for the shell wrapper to eval. The TUI draws on
//! /dev/tty only.

mod cli;
mod crypt;
mod diag;
mod edit;
mod emit;
mod exec;
mod key;
mod keycmd;
mod keyring;
mod manage;
mod mask;
mod migrate;
#[cfg(feature = "onepassword")]
mod op;
mod rotate;
mod store;
#[cfg(feature = "onepassword")]
mod sync;
mod unlock;

use std::fs;
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use anyhow::Result;
use ratatui::crossterm::event::KeyCode;
use ratatui::text::Line;

use crate::tui::util::{
    filter_by_substring, home, increment_count, load_counts, load_history, mru_order, record_usage,
    usage_entries,
};
use crate::tui::{
    ListNav, Screen, Tty, body_height, is_ctrl, read_key, report_screen, row_line, scroll_key,
    tty_message,
};

const HISTORY_FILE: &str = ".ee_history";
const COUNTS_FILE: &str = ".ee_counts";
const ENVVARS_DIR: &str = ".config/envvars";

/// Discover files in the envvars directory, MRU first then alphabetical.
fn discover_files(dir: &Path, history: &[String]) -> Vec<String> {
    let mut names: Vec<String> = match fs::read_dir(dir) {
        Ok(rd) => rd
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.file_type().map(|ft| ft.is_file()).unwrap_or(false)
                    && e.file_name() != HISTORY_FILE
                    && e.file_name() != COUNTS_FILE
            })
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect(),
        Err(_) => vec![],
    };
    names.sort();
    mru_order(&names, history)
}

fn filter_files<'a>(files: &'a [String], query: &str) -> Vec<&'a String> {
    filter_by_substring(files, query, |f| f.as_str())
}

fn load_file_lines(path: &Path) -> Vec<String> {
    match fs::File::open(path) {
        Ok(f) => BufReader::new(f)
            .lines()
            .map(|l| l.unwrap_or_else(|e| format!("(error reading line: {e})")))
            .collect(),
        Err(e) => vec![format!("(error reading file: {e})")],
    }
}

enum Mode {
    List,
    /// Lines of the previewed file; `Rc` keeps per-frame clones O(1).
    Preview(Rc<Vec<String>>),
    Report,
}

struct App {
    files: Vec<String>,
    nav: ListNav,
    mode: Mode,
    preview_scroll: usize,
    report_scroll: usize,
}

impl App {
    fn new(files: Vec<String>) -> Self {
        App {
            files,
            nav: ListNav::default(),
            mode: Mode::List,
            preview_scroll: 0,
            report_scroll: 0,
        }
    }

    fn filtered(&self) -> Vec<&String> {
        filter_files(&self.files, &self.nav.query)
    }

    fn selected(&self) -> Option<String> {
        self.filtered()
            .get(self.nav.selection)
            .map(|s| s.to_string())
    }
}

fn pick(dir: &Path, files: Vec<String>) -> io::Result<Option<String>> {
    let hist_path = dir.join(HISTORY_FILE);
    let cnt_path = dir.join(COUNTS_FILE);
    let mut tty = Tty::open()?;
    let mut app = App::new(files);

    loop {
        let (w, h) = tty.size()?;
        let pal = tty.pal;
        let screen = match &app.mode {
            Mode::List => {
                let len = app.filtered().len();
                app.nav.clamp_selection(len);
                app.nav.adjust_scroll(body_height(h));
                let rows: Vec<Line> = app
                    .filtered()
                    .iter()
                    .enumerate()
                    .skip(app.nav.scroll_offset)
                    .take(body_height(h))
                    .map(|(i, n)| row_line(&pal, n, "", i == app.nav.selection))
                    .collect();
                Screen {
                    header: app.nav.header(&pal),
                    rows,
                    footer: "  ↑↓ navigate  → preview  enter source  ^e edit  ^r report  esc quit"
                        .into(),
                    cursor: Some(app.nav.cursor_col()),
                }
            }
            Mode::Preview(lines) => {
                let max = (w as usize).saturating_sub(4);
                let rows = lines
                    .iter()
                    .skip(app.preview_scroll)
                    .take(body_height(h))
                    .map(|l| Line::raw(format!("  {}", l.chars().take(max).collect::<String>())))
                    .collect();
                Screen {
                    header: Line::styled(
                        format!("  {}", app.selected().unwrap_or_default()),
                        pal.bold,
                    ),
                    rows,
                    footer: "  ← esc back  ↑↓ scroll  enter source  ^e edit  ^r report".into(),
                    cursor: None,
                }
            }
            Mode::Report => {
                let counts = load_counts(&cnt_path);
                let entries = usage_entries(&app.files, &counts, false);
                report_screen(&pal, "Source report", &entries, app.report_scroll, w, h)
            }
        };
        tty.draw(&screen)?;

        let Some(k) = read_key()? else { continue };
        if is_ctrl(&k, 'c') {
            return Ok(None);
        }
        match &app.mode {
            Mode::Report => match k.code {
                KeyCode::Esc | KeyCode::Left => app.mode = Mode::List,
                _ => {
                    let total = app.files.len();
                    scroll_key(&k, &mut app.report_scroll, total, h);
                }
            },
            Mode::Preview(lines) => {
                let total = lines.len();
                match k.code {
                    KeyCode::Esc | KeyCode::Left => app.mode = Mode::List,
                    KeyCode::Enter => {
                        if let Some(name) = app.selected() {
                            record_usage(&hist_path, &name);
                            increment_count(&cnt_path, &name);
                            return Ok(Some(name));
                        }
                    }
                    KeyCode::Up | KeyCode::Down => {
                        scroll_key(&k, &mut app.preview_scroll, total, h)
                    }
                    _ if is_ctrl(&k, 'e') => {
                        if let Some(name) = app.selected() {
                            let path = dir.join(&name);
                            edit(&mut tty, &path)?;
                            app.mode = Mode::Preview(Rc::new(load_file_lines(&path)));
                        }
                    }
                    _ if is_ctrl(&k, 'r') => {
                        app.mode = Mode::Report;
                        app.report_scroll = 0;
                    }
                    _ => {}
                }
            }
            Mode::List => match k.code {
                KeyCode::Esc => return Ok(None),
                KeyCode::Enter => {
                    if let Some(name) = app.selected() {
                        record_usage(&hist_path, &name);
                        increment_count(&cnt_path, &name);
                        return Ok(Some(name));
                    }
                }
                KeyCode::Right => {
                    if let Some(name) = app.selected() {
                        app.mode = Mode::Preview(Rc::new(load_file_lines(&dir.join(name))));
                        app.preview_scroll = 0;
                    }
                }
                _ if is_ctrl(&k, 'e') => {
                    if let Some(name) = app.selected() {
                        edit(&mut tty, &dir.join(name))?;
                    }
                }
                _ if is_ctrl(&k, 'r') => {
                    app.mode = Mode::Report;
                    app.report_scroll = 0;
                }
                _ => {
                    let len = app.filtered().len();
                    if app.nav.handle(&k, len) {
                        app.nav.clamp_selection(app.filtered().len());
                    }
                }
            },
        }
    }
}

fn edit(tty: &mut Tty, path: &Path) -> io::Result<()> {
    tty.suspend()?;
    let r = crate::tui::util::edit_file(path);
    tty.resume()?;
    r
}

fn source_line(path: &Path) -> String {
    format!(
        "source {}",
        crate::tui::util::sh_quote(&path.to_string_lossy())
    )
}

fn envvars_dir() -> Result<PathBuf> {
    Ok(home()?.join(ENVVARS_DIR))
}

pub fn run(args: Vec<String>) -> Result<()> {
    let _ = args;
    let dir = envvars_dir()?;
    fs::create_dir_all(&dir)?;
    let files = discover_files(&dir, &load_history(&dir.join(HISTORY_FILE)));
    if files.is_empty() {
        eprintln!("No env files in ~/.config/envvars");
        std::process::exit(1);
    }
    if let Some(name) = pick(&dir, files)? {
        tty_message(&format!("\u{2713} sourced {name}"));
        crate::tui::util::warn_if_not_wrapped();
        println!("{}", source_line(&dir.join(&name)));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_line_quotes_path() {
        assert_eq!(
            source_line(Path::new("/h/my envs/a'b")),
            "source '/h/my envs/a'\\''b'"
        );
    }

    #[test]
    fn filter_files_is_case_insensitive_substring() {
        let files = vec!["prod.env".to_string(), "staging.env".to_string()];
        assert_eq!(
            filter_files(&files, "STAGING"),
            vec![&"staging.env".to_string()]
        );
    }

    #[test]
    fn selected_follows_filter_and_selection() {
        let mut app = App::new(vec!["alpha".into(), "beta".into(), "gamma".into()]);
        app.nav.query = "a".into();
        app.nav.selection = 1;
        assert_eq!(app.selected().as_deref(), Some("beta"));
        app.nav.query = "zzz".into();
        assert_eq!(app.selected(), None);
    }

    #[test]
    fn discover_files_skips_state_files_and_orders_mru() {
        let dir = std::env::temp_dir().join(format!("magic-env-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for f in ["a.env", "b.env", HISTORY_FILE, COUNTS_FILE] {
            fs::write(dir.join(f), "").unwrap();
        }
        fs::create_dir_all(dir.join("subdir")).unwrap();
        let found = discover_files(&dir, &["b.env".to_string()]);
        assert_eq!(found, vec!["b.env", "a.env"]);
        let _ = fs::remove_dir_all(&dir);
    }
}
