//! `magic repo` (eee): fuzzy-pick `~/github.com/<org>/<repo>` and print
//! `cd <path>` on stdout for the shell wrapper to eval. TUI draws on /dev/tty.

use std::collections::HashMap;
use std::fs;
use std::io::{self, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;
use ratatui::crossterm::event::KeyCode;
use ratatui::text::Line;

use crate::tui::util::{
    filter_by_substring, home, increment_count, load_counts, load_history, parse_windowed_counts,
    record_mru, usage_entries,
};
use crate::tui::{
    ListNav, Screen, Tty, body_height, is_ctrl, read_key, report_screen, row_line, scroll_key,
    tty_message,
};

const HISTORY_FILE: &str = "history";
const COUNTS_FILE: &str = "counts";
const USAGE_LOG_FILE: &str = "usage_log";
const CONFIG_DIR: &str = ".config/eee";
const THREE_DAYS_SECS: u64 = 3 * 24 * 60 * 60;

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn append_usage_log(path: &Path, name: &str) {
    let entry = format!("{}\t{}\n", now_secs(), name);
    let _ = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut f| f.write_all(entry.as_bytes()));
}

fn load_3day_counts(path: &Path) -> HashMap<String, u64> {
    let cutoff = now_secs().saturating_sub(THREE_DAYS_SECS);
    fs::File::open(path)
        .map(|f| parse_windowed_counts(BufReader::new(f), cutoff))
        .unwrap_or_default()
}

fn record_usage(hist: &Path, ulog: &Path, name: &str) {
    let mut history = load_history(hist);
    record_mru(&mut history, name);
    let _ = fs::write(hist, crate::tui::util::format_history(&history));
    append_usage_log(ulog, name);
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum SortMode {
    Frequency,
    Alphabetical,
}

/// Discover repos at `<base>/<org>/<repo>` (two levels deep), sorted.
fn discover_repos(base: &Path) -> Vec<String> {
    let mut repos: Vec<String> = Vec::new();
    let Ok(orgs) = fs::read_dir(base) else {
        return repos;
    };
    for org in orgs.filter_map(|e| e.ok()) {
        if !org.file_type().map(|ft| ft.is_dir()).unwrap_or(false) {
            continue;
        }
        let org_name = org.file_name().to_string_lossy().into_owned();
        if let Ok(rd) = fs::read_dir(org.path()) {
            for repo in rd.filter_map(|e| e.ok()) {
                if repo.file_type().map(|ft| ft.is_dir()).unwrap_or(false) {
                    repos.push(format!(
                        "{}/{}",
                        org_name,
                        repo.file_name().to_string_lossy()
                    ));
                }
            }
        }
    }
    repos.sort();
    repos
}

fn sort_repos(repos: &[String], freq: &HashMap<String, u64>, mode: SortMode) -> Vec<String> {
    match mode {
        SortMode::Alphabetical => repos.to_vec(),
        SortMode::Frequency => {
            let mut result: Vec<String> = usage_entries(repos, freq, true)
                .into_iter()
                .map(|(n, _)| n)
                .collect();
            for r in repos {
                if !result.contains(r) {
                    result.push(r.clone());
                }
            }
            result
        }
    }
}

fn filter_repos<'a>(repos: &'a [String], query: &str) -> Vec<&'a String> {
    filter_by_substring(repos, query, |r| r.as_str())
}

struct App {
    all_repos: Vec<String>,
    repos: Vec<String>,
    nav: ListNav,
    report: bool,
    report_scroll: usize,
    sort_mode: SortMode,
    freq_counts: HashMap<String, u64>,
}

impl App {
    fn new(all_repos: Vec<String>, freq_counts: HashMap<String, u64>) -> Self {
        let repos = sort_repos(&all_repos, &freq_counts, SortMode::Frequency);
        App {
            all_repos,
            repos,
            nav: ListNav::default(),
            report: false,
            report_scroll: 0,
            sort_mode: SortMode::Frequency,
            freq_counts,
        }
    }

    fn toggle_sort(&mut self) {
        self.sort_mode = match self.sort_mode {
            SortMode::Frequency => SortMode::Alphabetical,
            SortMode::Alphabetical => SortMode::Frequency,
        };
        self.repos = sort_repos(&self.all_repos, &self.freq_counts, self.sort_mode);
        self.nav.reset_view();
    }

    fn filtered(&self) -> Vec<&String> {
        filter_repos(&self.repos, &self.nav.query)
    }

    fn selected(&self) -> Option<String> {
        self.filtered()
            .get(self.nav.selection)
            .map(|s| s.to_string())
    }
}

fn pick(cfg: &Path, repos: Vec<String>) -> io::Result<Option<String>> {
    let hist = cfg.join(HISTORY_FILE);
    let cnt = cfg.join(COUNTS_FILE);
    let ulog = cfg.join(USAGE_LOG_FILE);
    let counts = load_counts(&cnt);
    let mut app = App::new(repos, load_3day_counts(&ulog));
    let mut tty = Tty::open()?;

    loop {
        let (w, h) = tty.size()?;
        let pal = tty.pal;
        let screen = if app.report {
            let counts = load_counts(&cnt);
            let entries = usage_entries(&app.repos, &counts, true);
            report_screen(&pal, "Repo usage report", &entries, app.report_scroll, w, h)
        } else {
            let len = app.filtered().len();
            app.nav.clamp_selection(len);
            app.nav.adjust_scroll(body_height(h));
            let rows: Vec<Line> = app
                .filtered()
                .iter()
                .enumerate()
                .skip(app.nav.scroll_offset)
                .take(body_height(h))
                .map(|(i, name)| {
                    let n = counts.get(name.as_str()).copied().unwrap_or(0);
                    let suffix = if n > 0 {
                        format!(" ({n})")
                    } else {
                        String::new()
                    };
                    row_line(&pal, name, &suffix, i == app.nav.selection)
                })
                .collect();
            let label = match app.sort_mode {
                SortMode::Frequency => "freq",
                SortMode::Alphabetical => "a-z",
            };
            Screen {
                header: app.nav.header(&pal),
                rows,
                footer: format!("  ↑↓ navigate  enter cd  ^r report  ^e sort ({label})  esc quit"),
                cursor: Some(app.nav.cursor_col()),
            }
        };
        tty.draw(&screen)?;

        let Some(k) = read_key()? else { continue };
        if is_ctrl(&k, 'c') {
            return Ok(None);
        }
        if app.report {
            match k.code {
                KeyCode::Esc | KeyCode::Left => app.report = false,
                _ => {
                    let total = usage_entries(&app.repos, &load_counts(&cnt), true).len();
                    scroll_key(&k, &mut app.report_scroll, total, h);
                }
            }
        } else if k.code == KeyCode::Esc {
            return Ok(None);
        } else if k.code == KeyCode::Enter {
            if let Some(name) = app.selected() {
                record_usage(&hist, &ulog, &name);
                increment_count(&cnt, &name);
                return Ok(Some(name));
            }
        } else if is_ctrl(&k, 'r') {
            app.report = true;
            app.report_scroll = 0;
        } else if is_ctrl(&k, 'e') {
            app.toggle_sort();
        } else {
            let len = app.filtered().len();
            if app.nav.handle(&k, len) {
                app.nav.clamp_selection(app.filtered().len());
            }
        }
    }
}

fn cd_line(path: &Path) -> String {
    format!(
        "cd {}",
        crate::tui::util::shell_quote(&path.to_string_lossy())
    )
}

pub fn run(args: Vec<String>) -> Result<()> {
    let _ = args;
    let home = home()?;
    let base: PathBuf = home.join("github.com");
    let cfg = home.join(CONFIG_DIR);
    if !base.exists() {
        eprintln!("eee: ~/github.com not found");
        std::process::exit(1);
    }
    fs::create_dir_all(&cfg)?;
    let repos = discover_repos(&base);
    if repos.is_empty() {
        eprintln!("eee: no repos found in ~/github.com");
        std::process::exit(1);
    }
    if let Some(repo) = pick(&cfg, repos)? {
        tty_message(&format!("\u{2713} {repo}"));
        crate::tui::util::warn_if_not_wrapped();
        println!("{}", cd_line(&base.join(&repo)));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn cd_line_quotes_path() {
        assert_eq!(
            super::cd_line(std::path::Path::new("/a b/c")),
            "cd '/a b/c'"
        );
    }

    use super::*;

    fn repos(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn sort_repos_alphabetical_is_passthrough() {
        let r = repos(&["b/two", "a/one"]);
        assert_eq!(sort_repos(&r, &HashMap::new(), SortMode::Alphabetical), r);
    }

    #[test]
    fn sort_repos_frequency_ranks_used_repos_first() {
        let r = repos(&["a/one", "b/two", "c/three"]);
        let mut counts = HashMap::new();
        counts.insert("c/three".to_string(), 5u64);
        counts.insert("a/one".to_string(), 2u64);
        assert_eq!(
            sort_repos(&r, &counts, SortMode::Frequency),
            repos(&["c/three", "a/one", "b/two"])
        );
    }

    #[test]
    fn sort_repos_frequency_ties_break_alphabetically() {
        let r = repos(&["b/two", "a/one"]);
        let mut counts = HashMap::new();
        counts.insert("b/two".to_string(), 1u64);
        counts.insert("a/one".to_string(), 1u64);
        assert_eq!(
            sort_repos(&r, &counts, SortMode::Frequency),
            repos(&["a/one", "b/two"])
        );
    }

    #[test]
    fn filter_repos_is_case_insensitive_substring() {
        let r = repos(&["org/Frontend", "org/backend"]);
        assert_eq!(filter_repos(&r, "FRONT"), vec![&"org/Frontend".to_string()]);
    }

    #[test]
    fn toggle_sort_flips_mode_and_resets_selection() {
        let mut app = App::new(repos(&["a/one", "b/two"]), HashMap::new());
        app.nav.selection = 1;
        assert_eq!(app.sort_mode, SortMode::Frequency);
        app.toggle_sort();
        assert_eq!(app.sort_mode, SortMode::Alphabetical);
        assert_eq!(app.nav.selection, 0);
    }

    #[test]
    fn discover_repos_walks_two_levels() {
        let base = std::env::temp_dir().join(format!("magic-repo-{}", std::process::id()));
        fs::create_dir_all(base.join("org/zed")).unwrap();
        fs::create_dir_all(base.join("org/alpha")).unwrap();
        fs::write(base.join("org/file"), "").unwrap();
        assert_eq!(discover_repos(&base), repos(&["org/alpha", "org/zed"]));
        let _ = fs::remove_dir_all(&base);
    }
}
