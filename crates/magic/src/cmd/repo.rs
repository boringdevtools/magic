//! `magic repo` (eee): fuzzy-pick `~/github.com/<org>/<repo>` and print
//! `cd <path>` on stdout for the shell wrapper to eval. TUI draws on /dev/tty.
//! `-o` opens the repo in the native file manager, `-x` in a CLI explorer (no stdout).

use std::collections::HashMap;
use std::fs;
use std::io::{self, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;
use ratatui::crossterm::event::{KeyCode, KeyModifiers};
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
const FAVORITES_FILE: &str = "favorites";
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

/// What Enter does with the picked repo.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
enum Action {
    #[default]
    Cd,
    /// Native file manager (detached).
    Open,
    /// CLI file explorer on the tty.
    Explore,
}

const USAGE: &str = "usage: eee [-o|--open] [-x|--explore] [N]
       eee --fav [DIR] | --unfav <N|DIR> | --favs | --json
  (default)     pick a repo and cd into it
  N (1-9)       cd into favorite N without the picker
  -o, --open    open it in the file manager (open / explorer / xdg-open)
  -x, --explore open it in a CLI explorer ($MAGIC_EEE_EXPLORER, else yazi, lf, nnn, ranger, broot)
  --fav [DIR]   add DIR (default: current dir) to the favorites
  --unfav N|DIR remove a favorite by number or directory
  --favs        list the favorites (numbered, on stderr)
  --json        print favorites then repos as a JSON array (picker order), no TUI, no recording
  picker: enter = chosen action, ctrl+o = file manager, ctrl+x = CLI explorer,
          ctrl+f = toggle favorite, alt+1..9 = pick favorite N";

/// Favorites management requested on the command line.
#[derive(Debug, PartialEq)]
enum FavCmd {
    Add(Option<String>),
    Remove(String),
    List,
}

#[derive(Debug, PartialEq)]
enum Parsed {
    Run(Action),
    /// `eee N`: favorite N (1-9) with the action.
    Jump(usize, Action),
    Fav(FavCmd),
    Help,
    /// `--json`: print the repo list, no TUI.
    Json,
}

/// Action from argv; `Err` carries the unknown argument.
fn parse_args(args: &[String]) -> Result<Parsed, String> {
    let mut action = Action::Cd;
    let mut jump = None;
    let mut it = args.iter().peekable();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-o" | "--open" => action = Action::Open,
            "-x" | "--explore" => action = Action::Explore,
            "-h" | "--help" => return Ok(Parsed::Help),
            "--json" => return Ok(Parsed::Json),
            "--favs" => return Ok(Parsed::Fav(FavCmd::List)),
            "--fav" => {
                let dir = it.next_if(|n| !n.starts_with('-')).cloned();
                return Ok(Parsed::Fav(FavCmd::Add(dir)));
            }
            "--unfav" => {
                return match it.next() {
                    Some(t) => Ok(Parsed::Fav(FavCmd::Remove(t.clone()))),
                    None => Err("--unfav".to_string()),
                };
            }
            n if n.len() == 1 && matches!(n.as_bytes()[0], b'1'..=b'9') && jump.is_none() => {
                jump = Some((n.as_bytes()[0] - b'0') as usize);
            }
            other => return Err(other.to_string()),
        }
    }
    Ok(match jump {
        Some(n) => Parsed::Jump(n, action),
        None => Parsed::Run(action),
    })
}

/// Parse the favorites file: one entry per line; blanks and `#` lines skipped.
fn parse_favs(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(String::from)
        .collect()
}

fn format_favs(favs: &[String]) -> String {
    favs.iter().map(|f| format!("{f}\n")).collect()
}

/// Directory of a favorite: `org/repo` lives under `base`, absolute paths as is.
fn fav_dir(base: &Path, entry: &str) -> PathBuf {
    if Path::new(entry).is_absolute() {
        PathBuf::from(entry)
    } else {
        base.join(entry)
    }
}

/// Store form of `dir`: `org/repo` when it is exactly `<base>/<org>/<repo>`, else the path.
fn fav_entry(base: &Path, dir: &Path) -> String {
    if let Ok(rel) = dir.strip_prefix(base) {
        let parts: Vec<_> = rel.components().collect();
        if parts.len() == 2 {
            return rel.to_string_lossy().into_owned();
        }
    }
    dir.to_string_lossy().into_owned()
}

/// Add at the end (true) or remove (false) `entry`.
fn toggle_fav(favs: &mut Vec<String>, entry: &str) -> bool {
    if let Some(i) = favs.iter().position(|f| f == entry) {
        favs.remove(i);
        false
    } else {
        favs.push(entry.to_string());
        true
    }
}

fn load_favs(cfg: &Path) -> Vec<String> {
    fs::read_to_string(cfg.join(FAVORITES_FILE))
        .map(|t| parse_favs(&t))
        .unwrap_or_default()
}

/// Atomic: write a temp file beside the target, then rename.
fn save_favs(cfg: &Path, favs: &[String]) -> io::Result<()> {
    fs::create_dir_all(cfg)?;
    let tmp = cfg.join(format!("{FAVORITES_FILE}.tmp{}", std::process::id()));
    fs::write(&tmp, format_favs(favs))?;
    fs::rename(&tmp, cfg.join(FAVORITES_FILE))
}

/// One picker row: the entry and its favorite number (1-based) if it is one.
type Row<'a> = (&'a String, Option<usize>);

/// Favorites (matching `query`) first, then the other repos (matching), no duplicates.
/// `favs` = (number, entry) of the favorites that exist.
fn ordered_rows<'a>(favs: &'a [(usize, String)], repos: &'a [String], query: &str) -> Vec<Row<'a>> {
    let mut rows: Vec<Row> = filter_by_substring(favs, query, |f| f.1.as_str())
        .into_iter()
        .map(|f| (&f.1, Some(f.0)))
        .collect();
    rows.extend(
        filter_repos(repos, query)
            .into_iter()
            .filter(|r| !favs.iter().any(|f| &f.1 == *r))
            .map(|r| (r, None)),
    );
    rows
}

/// Picker label of a row: `★N name` for favorites.
fn row_label(name: &str, num: Option<usize>) -> String {
    match num {
        Some(n) => format!("\u{2605}{n} {name}"),
        None => name.to_string(),
    }
}

const EXPLORERS: [&str; 5] = ["yazi", "lf", "nnn", "ranger", "broot"];

/// File-manager programs to try for an OS name (`std::env::consts::OS`), in order.
fn opener_programs(os: &str) -> &'static [&'static str] {
    match os {
        "macos" => &["open"],
        "windows" => &["explorer"],
        _ => &["xdg-open", "nautilus", "dolphin", "thunar"],
    }
}

fn pick_opener(os: &str, which: impl Fn(&str) -> bool) -> Option<&'static str> {
    opener_programs(os).iter().copied().find(|p| which(p))
}

/// Explorer command words: `$MAGIC_EEE_EXPLORER` (split on whitespace) if non-blank,
/// else the first known explorer `which` finds.
fn explorer_choice(env: Option<&str>, which: impl Fn(&str) -> bool) -> Option<Vec<String>> {
    if let Some(e) = env {
        let words: Vec<String> = e.split_whitespace().map(String::from).collect();
        if !words.is_empty() {
            return Some(words);
        }
    }
    EXPLORERS
        .iter()
        .find(|p| which(p))
        .map(|p| vec![p.to_string()])
}

fn on_path(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|d| {
            let f = d.join(name);
            f.is_file()
                && fs::metadata(&f)
                    .map(|m| {
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::PermissionsExt;
                            m.permissions().mode() & 0o111 != 0
                        }
                        #[cfg(not(unix))]
                        {
                            let _ = m;
                            true
                        }
                    })
                    .unwrap_or(false)
        })
    })
}

fn open_in_file_manager(dir: &Path) -> Result<()> {
    use std::process::{Command, Stdio};
    let Some(prog) = pick_opener(std::env::consts::OS, |p| cfg!(windows) || on_path(p)) else {
        anyhow::bail!("eee: no file manager found (xdg-open, nautilus, dolphin, thunar)");
    };
    Command::new(prog)
        .arg(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| anyhow::anyhow!("eee: {prog}: {e}"))?;
    Ok(())
}

/// yazi & co. start in `$PWD` (inherited from the shell), not the process cwd:
/// set both and pass `dir` as the last argument.
fn explorer_command(words: &[String], dir: &Path) -> std::process::Command {
    let mut c = std::process::Command::new(&words[0]);
    c.args(&words[1..])
        .arg(dir)
        .current_dir(dir)
        .env("PWD", dir);
    c
}

fn explore_in_cli(dir: &Path) -> Result<()> {
    let env = std::env::var("MAGIC_EEE_EXPLORER").ok();
    let Some(words) = explorer_choice(env.as_deref(), on_path) else {
        anyhow::bail!(
            "eee: no CLI explorer found (set MAGIC_EEE_EXPLORER or install yazi, lf, nnn, ranger, broot)"
        );
    };
    let tty = || {
        fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/tty")
    };
    explorer_command(&words, dir)
        .stdin(tty()?)
        .stdout(tty()?)
        .stderr(tty()?)
        .status()
        .map_err(|e| anyhow::anyhow!("eee: {}: {e}", words[0]))?;
    Ok(())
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
    /// Every favorite in file order (numbers = index + 1), existing or not.
    favs_all: Vec<String>,
    /// (number, entry) of the favorites whose directory exists.
    favs: Vec<(usize, String)>,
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
            favs_all: Vec::new(),
            favs: Vec::new(),
        }
    }

    fn set_favs(&mut self, all: Vec<String>, base: &Path) {
        self.favs = all
            .iter()
            .enumerate()
            .filter(|(_, e)| fav_dir(base, e).is_dir())
            .map(|(i, e)| (i + 1, e.clone()))
            .collect();
        self.favs_all = all;
    }

    fn toggle_sort(&mut self) {
        self.sort_mode = match self.sort_mode {
            SortMode::Frequency => SortMode::Alphabetical,
            SortMode::Alphabetical => SortMode::Frequency,
        };
        self.repos = sort_repos(&self.all_repos, &self.freq_counts, self.sort_mode);
        self.nav.reset_view();
    }

    fn filtered(&self) -> Vec<Row<'_>> {
        ordered_rows(&self.favs, &self.repos, &self.nav.query)
    }

    fn selected(&self) -> Option<String> {
        self.filtered()
            .get(self.nav.selection)
            .map(|(s, _)| s.to_string())
    }

    /// Entry of favorite number `n`, if it exists on disk.
    fn fav_by_number(&self, n: usize) -> Option<String> {
        self.favs.iter().find(|f| f.0 == n).map(|f| f.1.clone())
    }
}

/// Alt+1..Alt+9 -> 1..9.
fn alt_digit(k: &ratatui::crossterm::event::KeyEvent) -> Option<usize> {
    match k.code {
        KeyCode::Char(c @ '1'..='9') if k.modifiers.contains(KeyModifiers::ALT) => {
            Some(c as usize - '0' as usize)
        }
        _ => None,
    }
}

fn pick(
    cfg: &Path,
    base: &Path,
    repos: Vec<String>,
    default: Action,
) -> io::Result<Option<(String, Action)>> {
    let hist = cfg.join(HISTORY_FILE);
    let cnt = cfg.join(COUNTS_FILE);
    let ulog = cfg.join(USAGE_LOG_FILE);
    let counts = load_counts(&cnt);
    let mut app = App::new(repos, load_3day_counts(&ulog));
    app.set_favs(load_favs(cfg), base);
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
                .map(|(i, (name, num))| {
                    let n = counts.get(name.as_str()).copied().unwrap_or(0);
                    let suffix = if n > 0 {
                        format!(" ({n})")
                    } else {
                        String::new()
                    };
                    row_line(
                        &pal,
                        &row_label(name, *num),
                        &suffix,
                        i == app.nav.selection,
                    )
                })
                .collect();
            let label = match app.sort_mode {
                SortMode::Frequency => "freq",
                SortMode::Alphabetical => "a-z",
            };
            let verb = match default {
                Action::Cd => "cd",
                Action::Open => "open",
                Action::Explore => "explore",
            };
            Screen {
                header: app.nav.header(&pal),
                rows,
                footer: format!(
                    "  ↑↓ navigate  enter {verb}  ^o files  ^x explorer  ^r report  ^e sort ({label})  ^f fav  Alt+1-9  esc quit"
                ),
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
        } else if let Some(name) = alt_digit(&k).and_then(|n| app.fav_by_number(n)) {
            record_usage(&hist, &ulog, &name);
            increment_count(&cnt, &name);
            return Ok(Some((name, default)));
        } else if alt_digit(&k).is_some() {
            // No such favorite: ignore.
        } else if is_ctrl(&k, 'f') {
            if let Some(name) = app.selected() {
                let mut all = app.favs_all.clone();
                toggle_fav(&mut all, &name);
                if save_favs(cfg, &all).is_ok() {
                    app.set_favs(all, base);
                }
            }
        } else if k.code == KeyCode::Enter || is_ctrl(&k, 'o') || is_ctrl(&k, 'x') {
            let action = if is_ctrl(&k, 'o') {
                Action::Open
            } else if is_ctrl(&k, 'x') {
                Action::Explore
            } else {
                default
            };
            if let Some(name) = app.selected() {
                record_usage(&hist, &ulog, &name);
                increment_count(&cnt, &name);
                return Ok(Some((name, action)));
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

/// JSON array of `{name, path, recent, uses, fav}` (`fav` = favorite number, 0 = none):
/// existing favorites first in their order, then the other repos in the given order. The shell wrapper evals
/// stdout, so `$` and backtick are written as JSON escapes (still valid JSON, inert in a shell).
fn repos_json(
    base: &Path,
    favs: &[(usize, String)],
    repos: &[String],
    recent: &HashMap<String, u64>,
    uses: &HashMap<String, u64>,
) -> String {
    let one = |r: &String, fav: usize| {
        serde_json::json!({
            "name": r,
            "path": fav_dir(base, r).to_string_lossy(),
            "recent": recent.get(r).copied().unwrap_or(0),
            "uses": uses.get(r).copied().unwrap_or(0),
            "fav": fav,
        })
    };
    let arr: Vec<serde_json::Value> = favs
        .iter()
        .map(|(n, f)| one(f, *n))
        .chain(
            repos
                .iter()
                .filter(|r| !favs.iter().any(|f| &f.1 == *r))
                .map(|r| one(r, 0)),
        )
        .collect();
    let s = serde_json::to_string(&arr).unwrap_or_else(|_| "[]".into());
    s.replace('$', "\\u0024").replace('`', "\\u0060")
}

fn print_json() -> Result<()> {
    let home = home()?;
    let base = home.join("github.com");
    let cfg = home.join(CONFIG_DIR);
    let repos = discover_repos(&base);
    let recent = load_3day_counts(&cfg.join(USAGE_LOG_FILE));
    let sorted = sort_repos(&repos, &recent, SortMode::Frequency);
    let uses = load_counts(&cfg.join(COUNTS_FILE));
    let favs: Vec<(usize, String)> = load_favs(&cfg)
        .into_iter()
        .enumerate()
        .filter(|(_, e)| fav_dir(&base, e).is_dir())
        .map(|(i, e)| (i + 1, e))
        .collect();
    println!("{}", repos_json(&base, &favs, &sorted, &recent, &uses));
    Ok(())
}

/// Do `action` on `dir`.
fn act(dir: &Path, action: Action) -> Result<()> {
    match action {
        Action::Cd => {
            crate::tui::util::warn_if_not_wrapped();
            println!("{}", cd_line(dir));
            Ok(())
        }
        Action::Open => open_in_file_manager(dir),
        Action::Explore => explore_in_cli(dir),
    }
}

fn record_pick(cfg: &Path, name: &str) {
    record_usage(&cfg.join(HISTORY_FILE), &cfg.join(USAGE_LOG_FILE), name);
    increment_count(&cfg.join(COUNTS_FILE), name);
}

fn fail(msg: impl std::fmt::Display) -> ! {
    eprintln!("eee: {msg}");
    std::process::exit(1);
}

fn run_fav(cmd: FavCmd, base: &Path, cfg: &Path) -> Result<()> {
    let mut favs = load_favs(cfg);
    let canon_base = fs::canonicalize(base).unwrap_or_else(|_| base.to_path_buf());
    match cmd {
        FavCmd::List => {
            if favs.is_empty() {
                eprintln!("eee: no favorites (eee --fav [DIR])");
            }
            for (i, e) in favs.iter().enumerate() {
                let note = if fav_dir(base, e).is_dir() {
                    ""
                } else {
                    "  (missing)"
                };
                eprintln!("{} \u{2605}  {e}{note}", i + 1);
            }
        }
        FavCmd::Add(dir) => {
            let arg = dir.as_deref().unwrap_or(".");
            let Some(d) = fs::canonicalize(arg).ok().filter(|d| d.is_dir()) else {
                fail(format!("not a directory: {arg}"));
            };
            let entry = fav_entry(&canon_base, &d);
            if let Some(i) = favs.iter().position(|f| *f == entry) {
                eprintln!("eee: already favorite {}: {entry}", i + 1);
            } else {
                favs.push(entry.clone());
                save_favs(cfg, &favs)?;
                eprintln!("eee: favorite {}: {entry}", favs.len());
            }
        }
        FavCmd::Remove(target) => {
            let idx = if !target.is_empty() && target.bytes().all(|b| b.is_ascii_digit()) {
                target
                    .parse::<usize>()
                    .ok()
                    .filter(|n| *n >= 1 && *n <= favs.len())
            } else {
                let mut cands = vec![target.clone()];
                if let Ok(d) = fs::canonicalize(&target) {
                    cands.push(fav_entry(&canon_base, &d));
                }
                favs.iter().position(|f| cands.contains(f)).map(|i| i + 1)
            };
            let Some(n) = idx else {
                fail(format!("no such favorite: {target}"));
            };
            let removed = favs.remove(n - 1);
            save_favs(cfg, &favs)?;
            eprintln!("eee: removed favorite {n}: {removed}");
        }
    }
    Ok(())
}

pub fn run(args: Vec<String>) -> Result<()> {
    let parsed = match parse_args(&args) {
        Ok(Parsed::Help) => {
            // stderr: the shell wrapper evals stdout.
            eprintln!("{USAGE}");
            return Ok(());
        }
        Ok(p) => p,
        Err(bad) => {
            eprintln!("eee: unknown argument '{bad}'\n{USAGE}");
            std::process::exit(2);
        }
    };
    let home = home()?;
    let base: PathBuf = home.join("github.com");
    let cfg = home.join(CONFIG_DIR);
    let action = match parsed {
        Parsed::Json => return print_json(),
        Parsed::Fav(cmd) => return run_fav(cmd, &base, &cfg),
        Parsed::Jump(n, action) => {
            let favs = load_favs(&cfg);
            let Some(entry) = favs.get(n - 1) else {
                fail(format!("no favorite {n} (eee --favs)"));
            };
            let dir = fav_dir(&base, entry);
            if !dir.is_dir() {
                fail(format!("favorite {n} is missing: {}", dir.display()));
            }
            record_pick(&cfg, entry);
            if let Err(e) = act(&dir, action) {
                fail(e);
            }
            return Ok(());
        }
        Parsed::Run(a) => a,
        Parsed::Help => unreachable!(),
    };
    fs::create_dir_all(&cfg)?;
    let repos = discover_repos(&base);
    if repos.is_empty() && load_favs(&cfg).is_empty() {
        if base.exists() {
            eprintln!("eee: no repos found in ~/github.com");
        } else {
            eprintln!("eee: ~/github.com not found");
        }
        std::process::exit(1);
    }
    if let Some((repo, action)) = pick(&cfg, &base, repos, action)? {
        tty_message(&format!("\u{2713} {repo}"));
        if let Err(e) = act(&fav_dir(&base, &repo), action) {
            eprintln!("{e}");
            std::process::exit(1);
        }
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

    fn a(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn explorer_command_starts_in_picked_dir() {
        use std::ffi::OsStr;
        let dir = Path::new("/r/acme/proj");
        let c = explorer_command(&a(&["yazi", "--flag"]), dir);
        assert_eq!(c.get_program(), "yazi");
        let args: Vec<&OsStr> = c.get_args().collect();
        assert_eq!(args, [OsStr::new("--flag"), dir.as_os_str()]);
        assert_eq!(c.get_current_dir(), Some(dir));
        let pwd = c.get_envs().find(|(k, _)| *k == "PWD").and_then(|(_, v)| v);
        assert_eq!(pwd, Some(dir.as_os_str()));
    }

    #[test]
    fn parse_args_selects_action() {
        assert_eq!(parse_args(&[]), Ok(Parsed::Run(Action::Cd)));
        assert_eq!(parse_args(&a(&["-o"])), Ok(Parsed::Run(Action::Open)));
        assert_eq!(
            parse_args(&a(&["--explore"])),
            Ok(Parsed::Run(Action::Explore))
        );
        assert_eq!(parse_args(&a(&["--help"])), Ok(Parsed::Help));
        assert_eq!(parse_args(&a(&["--json"])), Ok(Parsed::Json));
        assert_eq!(parse_args(&a(&["-z"])), Err("-z".to_string()));
    }

    #[test]
    fn opener_per_os() {
        assert_eq!(pick_opener("macos", |_| true), Some("open"));
        assert_eq!(pick_opener("windows", |_| true), Some("explorer"));
        assert_eq!(pick_opener("linux", |_| true), Some("xdg-open"));
        assert_eq!(pick_opener("linux", |p| p == "dolphin"), Some("dolphin"));
        assert_eq!(pick_opener("linux", |_| false), None);
    }

    #[test]
    fn explorer_env_wins_then_first_found() {
        assert_eq!(
            explorer_choice(Some("hx -x"), |_| true),
            Some(a(&["hx", "-x"]))
        );
        assert_eq!(
            explorer_choice(Some("  "), |p| p == "nnn" || p == "ranger"),
            Some(a(&["nnn"]))
        );
        assert_eq!(explorer_choice(None, |_| false), None);
    }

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
    fn repos_json_order_counts_and_shell_inert() {
        let r = repos(&["b/two", "a/$(x)`y`"]);
        let mut recent = HashMap::new();
        recent.insert("b/two".to_string(), 3u64);
        let mut uses = HashMap::new();
        uses.insert("b/two".to_string(), 9u64);
        let s = repos_json(Path::new("/h/github.com"), &[], &r, &recent, &uses);
        assert!(!s.contains('$') && !s.contains('`'), "{s}");
        let v: serde_json::Value = serde_json::from_str(&s).unwrap();
        assert_eq!(v[0]["name"], "b/two");
        assert_eq!(v[0]["path"], "/h/github.com/b/two");
        assert_eq!(
            (v[0]["recent"].as_u64(), v[0]["uses"].as_u64()),
            (Some(3), Some(9))
        );
        assert_eq!(v[1]["name"], "a/$(x)`y`");
        assert_eq!(v[1]["recent"], 0);
        assert_eq!(repos_json(Path::new("/x"), &[], &[], &recent, &uses), "[]");
        // Favorites lead, numbered; absolute favorites keep their path.
        let favs = [(2, "a/$(x)`y`".to_string()), (1, "/srv/x".to_string())];
        let v: serde_json::Value =
            serde_json::from_str(&repos_json(Path::new("/h"), &favs, &r, &recent, &uses)).unwrap();
        let names: Vec<&str> = (0..3).map(|i| v[i]["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["a/$(x)`y`", "/srv/x", "b/two"]);
        assert_eq!(
            (v[0]["fav"].as_u64(), v[2]["fav"].as_u64()),
            (Some(2), Some(0))
        );
        assert_eq!(v[1]["path"], "/srv/x");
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

    #[test]
    fn parse_args_favorites() {
        assert_eq!(parse_args(&a(&["3"])), Ok(Parsed::Jump(3, Action::Cd)));
        assert_eq!(
            parse_args(&a(&["-o", "2"])),
            Ok(Parsed::Jump(2, Action::Open))
        );
        assert_eq!(parse_args(&a(&["0"])), Err("0".to_string()));
        assert_eq!(parse_args(&a(&["10"])), Err("10".to_string()));
        assert_eq!(parse_args(&a(&["--favs"])), Ok(Parsed::Fav(FavCmd::List)));
        assert_eq!(
            parse_args(&a(&["--fav"])),
            Ok(Parsed::Fav(FavCmd::Add(None)))
        );
        assert_eq!(
            parse_args(&a(&["--fav", "/x"])),
            Ok(Parsed::Fav(FavCmd::Add(Some("/x".into()))))
        );
        assert_eq!(
            parse_args(&a(&["--unfav", "2"])),
            Ok(Parsed::Fav(FavCmd::Remove("2".into())))
        );
        assert_eq!(parse_args(&a(&["--unfav"])), Err("--unfav".to_string()));
    }

    #[test]
    fn favs_file_roundtrip_and_skips_blanks() {
        let favs = parse_favs("org/repo\n\n# c\n  /abs/dir  \n");
        assert_eq!(favs, repos(&["org/repo", "/abs/dir"]));
        assert_eq!(format_favs(&favs), "org/repo\n/abs/dir\n");
    }

    #[test]
    fn fav_entry_and_dir() {
        let base = Path::new("/h/github.com");
        assert_eq!(fav_entry(base, Path::new("/h/github.com/o/r")), "o/r");
        assert_eq!(
            fav_entry(base, Path::new("/h/github.com/o/r/sub")),
            "/h/github.com/o/r/sub"
        );
        assert_eq!(
            fav_entry(base, Path::new("/h/github.com/o")),
            "/h/github.com/o"
        );
        assert_eq!(fav_entry(base, Path::new("/h/dev/my")), "/h/dev/my");
        assert_eq!(fav_dir(base, "o/r"), Path::new("/h/github.com/o/r"));
        assert_eq!(fav_dir(base, "/h/dev/my"), Path::new("/h/dev/my"));
    }

    #[test]
    fn toggle_fav_adds_at_end_then_removes() {
        let mut f = repos(&["a/one"]);
        assert!(toggle_fav(&mut f, "b/two"));
        assert_eq!(f, repos(&["a/one", "b/two"]));
        assert!(!toggle_fav(&mut f, "a/one"));
        assert_eq!(f, repos(&["b/two"]));
    }

    #[test]
    fn ordered_rows_puts_favs_first_without_duplicates() {
        let r = repos(&["a/one", "b/two", "c/three"]);
        let favs = vec![(1, "c/three".to_string()), (3, "/abs/x".to_string())];
        let rows = ordered_rows(&favs, &r, "");
        let names: Vec<&str> = rows.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["c/three", "/abs/x", "a/one", "b/two"]);
        assert_eq!(rows[0].1, Some(1));
        assert_eq!(rows[1].1, Some(3));
        assert_eq!(rows[2].1, None);
        let rows = ordered_rows(&favs, &r, "THREE");
        assert_eq!(rows.len(), 1);
        assert_eq!(row_label("c/three", Some(1)), "\u{2605}1 c/three");
        assert_eq!(row_label("a/one", None), "a/one");
    }

    #[test]
    fn set_favs_numbers_by_file_position_and_skips_missing() {
        let base = std::env::temp_dir().join(format!("magic-favs-{}", std::process::id()));
        fs::create_dir_all(base.join("o/here")).unwrap();
        let mut app = App::new(repos(&["o/here"]), HashMap::new());
        app.set_favs(repos(&["o/gone", "o/here"]), &base);
        assert_eq!(app.favs, vec![(2, "o/here".to_string())]);
        assert_eq!(app.fav_by_number(2), Some("o/here".to_string()));
        assert_eq!(app.fav_by_number(1), None);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn save_favs_is_atomic_and_loadable() {
        let cfg = std::env::temp_dir().join(format!("magic-favsave-{}", std::process::id()));
        save_favs(&cfg, &repos(&["o/r", "/x"])).unwrap();
        assert_eq!(load_favs(&cfg), repos(&["o/r", "/x"]));
        assert_eq!(fs::read_dir(&cfg).unwrap().count(), 1);
        let _ = fs::remove_dir_all(&cfg);
    }

    #[test]
    fn alt_digit_only_with_alt() {
        use ratatui::crossterm::event::KeyEvent;
        let alt = KeyEvent::new(KeyCode::Char('4'), KeyModifiers::ALT);
        let plain = KeyEvent::new(KeyCode::Char('4'), KeyModifiers::NONE);
        let zero = KeyEvent::new(KeyCode::Char('0'), KeyModifiers::ALT);
        assert_eq!(alt_digit(&alt), Some(4));
        assert_eq!(alt_digit(&plain), None);
        assert_eq!(alt_digit(&zero), None);
    }
}
