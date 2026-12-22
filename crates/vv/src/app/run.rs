//! `Space r` / `:!cmd`: project tasks, the job behind them and its output pane.
//! Nothing runs on open or on listing tasks: only Enter on a row or a typed command.

use super::picker::{Item, Kind, Picker, clip};
use super::popup::wipe;
use super::{App, Focus, Overlay};
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::Read;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};

/// [`Item::buf`] of the row that runs the typed query.
pub(super) const TYPED: usize = usize::MAX;
const MAX_LINES: usize = 5000;
const MAX_BYTES: usize = 1 << 20;
const MAX_LINE: usize = 4096;
/// Chunks of [`CHUNK`] bytes taken per tick, and queued at most.
const DRAIN: usize = 64;
const CHUNK: usize = 8192;

/// A command line as argv; names from project files are single arguments, never shell text.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Task {
    argv: Vec<String>,
    from: &'static str,
}

fn read_small(path: &Path) -> Option<String> {
    if !path.is_file() {
        return None;
    }
    let mut s = String::new();
    let f = fs::File::open(path).ok()?;
    f.take(MAX_BYTES as u64).read_to_string(&mut s).ok()?;
    Some(s)
}

/// By the nearest lockfile, up to the repository root.
fn package_manager(root: &Path) -> &'static str {
    for dir in root.ancestors() {
        for (lock, pm) in [
            ("pnpm-lock.yaml", "pnpm"),
            ("yarn.lock", "yarn"),
            ("package-lock.json", "npm"),
        ] {
            if dir.join(lock).is_file() {
                return pm;
            }
        }
        if dir.join(".git").exists() {
            break;
        }
    }
    "npm"
}

/// A target / recipe name that no tool can read as an option or an assignment.
fn plain_name(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphanumeric())
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-./".contains(c))
}

fn make_targets(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for line in text.lines().filter(|l| !l.starts_with(['\t', ' ', '#'])) {
        let Some((head, rest)) = line.split_once(':') else {
            continue;
        };
        // `X := y`, `X ::= y`, or a colon inside an assignment.
        if rest.trim_start_matches(':').starts_with('=') || head.contains('=') {
            continue;
        }
        for name in head.split_whitespace().filter(|n| plain_name(n)) {
            if !out.contains(&name) {
                out.push(name);
            }
        }
    }
    out
}

fn just_recipes(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for line in text.lines().filter(|l| !l.starts_with(char::is_whitespace)) {
        let line = line.strip_prefix('@').unwrap_or(line);
        // The recipe colon is the first one outside quotes (parameter defaults).
        let mut quote = None;
        let colon = line.char_indices().find(|&(_, c)| {
            match quote {
                Some(q) if c == q => quote = None,
                Some(_) => {}
                None if c == '"' || c == '\'' => quote = Some(c),
                None => return c == ':' || c == '#',
            }
            false
        });
        let Some((i, ':')) = colon else { continue };
        if line[i + 1..].starts_with('=') {
            continue;
        }
        if let Some(name) = line[..i].split_whitespace().next()
            && plain_name(name)
        {
            out.push(name);
        }
    }
    out
}

fn tasks(root: &Path) -> Vec<Task> {
    let mut out = Vec::new();
    let mut add = |from, argv: &[&str]| {
        out.push(Task {
            argv: argv.iter().map(|s| s.to_string()).collect(),
            from,
        });
    };
    if let Some(text) = read_small(&root.join("package.json"))
        && let Ok(json) = serde_json::from_str::<serde_json::Value>(&text)
        && let Some(scripts) = json.get("scripts").and_then(|s| s.as_object())
    {
        let pm = package_manager(root);
        for name in scripts.keys().filter(|n| !n.starts_with('-')) {
            add("package.json", &[pm, "run", name]);
        }
    }
    if root.join("Cargo.toml").is_file() {
        for sub in ["build", "test", "check", "clippy", "run"] {
            add("Cargo.toml", &["cargo", sub]);
        }
    }
    let first = |names: [&str; 3]| names.iter().find_map(|n| read_small(&root.join(n)));
    if let Some(text) = first(["GNUmakefile", "makefile", "Makefile"]) {
        for t in make_targets(&text) {
            add("Makefile", &["make", t]);
        }
    }
    if let Some(text) = first(["justfile", "Justfile", ".justfile"]) {
        for r in just_recipes(&text) {
            add("justfile", &["just", r]);
        }
    }
    out
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Esc {
    #[default]
    None,
    Start,
    /// `ESC (` and friends: one more byte.
    One,
    Csi,
    /// OSC / DCS string, ends with BEL or `ESC \`.
    Str,
    StrEnd,
}

/// Bounded ring of output lines without escape sequences or control characters.
#[derive(Default)]
struct Log {
    lines: VecDeque<String>,
    bytes: usize,
    /// The unfinished line.
    cur: Vec<u8>,
    esc: Esc,
    cr: bool,
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b)
        .chars()
        .filter(|c| !c.is_control())
        .collect()
}

impl Log {
    fn len(&self) -> usize {
        self.lines.len() + usize::from(!self.cur.is_empty())
    }

    fn get(&self, i: usize) -> String {
        self.lines
            .get(i)
            .cloned()
            .unwrap_or_else(|| text(&self.cur))
    }

    /// Returns the number of old lines dropped.
    fn end_line(&mut self) -> usize {
        let line = text(&self.cur);
        self.cur.clear();
        self.bytes += line.len();
        self.lines.push_back(line);
        let mut dropped = 0;
        while self.lines.len() > MAX_LINES || self.bytes > MAX_BYTES {
            let Some(old) = self.lines.pop_front() else {
                break;
            };
            self.bytes -= old.len();
            dropped += 1;
        }
        dropped
    }

    fn push(&mut self, data: &[u8]) -> usize {
        let mut dropped = 0;
        for &b in data {
            self.esc = match (self.esc, b) {
                (Esc::None, 0x1b) => Esc::Start,
                (Esc::None, b'\n') => {
                    self.cr = false;
                    dropped += self.end_line();
                    Esc::None
                }
                (Esc::None, b'\r') => {
                    self.cr = true;
                    Esc::None
                }
                (Esc::None, _) => {
                    // A lone `\r` (progress bars) rewrites the line.
                    if std::mem::take(&mut self.cr) {
                        self.cur.clear();
                    }
                    // Split long lines at a char boundary.
                    let full = self.cur.len() >= MAX_LINE;
                    if full && (b & 0xc0 != 0x80 || self.cur.len() > MAX_LINE + 3) {
                        dropped += self.end_line();
                    }
                    if b == b'\t' {
                        self.cur.extend_from_slice(b"    ");
                    } else if b >= 0x20 && b != 0x7f {
                        self.cur.push(b);
                    }
                    Esc::None
                }
                (Esc::Start, b'[') => Esc::Csi,
                (Esc::Start, b']' | b'P' | b'X' | b'^' | b'_') => Esc::Str,
                (Esc::Start, 0x20..=0x2f) => Esc::One,
                (Esc::Start | Esc::One, _) => Esc::None,
                (Esc::Csi, 0x40..=0x7e) => Esc::None,
                (Esc::Csi, _) => Esc::Csi,
                (Esc::Str, 0x07) => Esc::None,
                (Esc::Str, 0x1b) => Esc::StrEnd,
                (Esc::Str, b'\n') => Esc::None, // unterminated
                (Esc::Str, _) => Esc::Str,
                (Esc::StrEnd, b'\\') => Esc::None,
                (Esc::StrEnd, _) => Esc::Str,
            };
        }
        dropped
    }
}

/// A child in its own process group, killed with everything it started.
struct Job {
    child: Child,
    rx: Receiver<Vec<u8>>,
    status: Option<ExitStatus>,
    eof: bool,
}

impl Job {
    fn spawn(root: &Path, argv: &[String]) -> std::io::Result<Job> {
        let (mut r, w) = std::io::pipe()?;
        let mut cmd = Command::new(&argv[0]);
        cmd.args(&argv[1..])
            .current_dir(root)
            .stdin(Stdio::null())
            .stdout(w.try_clone()?)
            .stderr(w);
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        let child = cmd.spawn()?;
        drop(cmd); // closes our write ends
        let (tx, rx) = mpsc::sync_channel(DRAIN);
        std::thread::spawn(move || {
            let mut buf = [0; CHUNK];
            loop {
                match r.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) if tx.send(buf[..n].to_vec()).is_ok() => {}
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    _ => break,
                }
            }
        });
        Ok(Job {
            child,
            rx,
            status: None,
            eof: false,
        })
    }

    /// No-op once the child is gone and nothing holds its output.
    fn kill(&mut self) {
        if self.eof && self.status.is_some() {
            return;
        }
        #[cfg(unix)]
        let _ = Command::new("kill")
            .args(["-KILL", "--", &format!("-{}", self.child.id())])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = self.child.kill();
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.kill();
        if self.status.is_none() {
            let _ = self.child.wait();
        }
    }
}

struct Pane {
    title: String,
    job: Option<Job>,
    log: Log,
    focused: bool,
    /// Cursor line; `follow` keeps it on the last one.
    sel: usize,
    follow: bool,
    top: usize,
    page: usize,
    /// First `g` of `gg`.
    g: bool,
    /// Where the drawn lines name a file, so frames do not ask the filesystem.
    seen: HashMap<String, Option<Range<usize>>>,
}

impl Pane {
    fn select(&mut self, to: usize) {
        let last = self.log.len().saturating_sub(1);
        self.sel = to.min(last);
        self.follow = self.sel == last;
    }

    fn scroll(&mut self, down: bool, n: usize) {
        self.select(if down {
            self.sel + n
        } else {
            self.sel.saturating_sub(n)
        });
    }
}

#[derive(Default)]
pub(super) struct Run {
    tasks: Vec<Task>,
    pane: Option<Pane>,
}

struct Location {
    /// Bytes of the reference in the line.
    span: Range<usize>,
    path: PathBuf,
    line: usize,
    col: usize,
}

/// The first `path:line[:col]` in `line` that names a file, relative to `root` or above it.
fn location(root: &Path, line: &str) -> Option<Location> {
    let sep = |c: char| c.is_whitespace() || "()[]{}<>\"'`,=".contains(c);
    line.split(sep).find_map(|tok| {
        let parts: Vec<&str> = tok.split(':').collect();
        let i = (1..parts.len()).find(|&i| parts[i].parse::<usize>().is_ok())?;
        let name = parts[..i].join(":");
        let path = if Path::new(&name).is_absolute() {
            PathBuf::from(&name)
        } else {
            // Workspace tools print paths relative to a parent directory.
            root.ancestors()
                .map(|d| d.join(&name))
                .find(|p| p.is_file())?
        };
        let col = parts.get(i + 1).and_then(|c| c.parse().ok()).unwrap_or(1);
        // `tok` is a slice of `line`.
        let start = tok.as_ptr() as usize - line.as_ptr() as usize;
        let last = i + usize::from(parts.get(i + 1).is_some_and(|c| c.parse::<usize>().is_ok()));
        let len = parts[..=last].join(":").len();
        path.is_file().then(|| Location {
            span: start..start + len,
            path,
            line: parts[i].parse().unwrap_or(1),
            col,
        })
    })
}

impl App {
    /// Kill the running task, if any (the app is about to exit).
    pub fn stop_job(&mut self) {
        self.run.pane = None;
    }

    /// `Space r`.
    pub(super) fn open_run(&mut self) {
        self.run.tasks = tasks(&self.root);
        let items = self
            .run
            .tasks
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let cmd = t.argv.join(" ");
                Item {
                    label: format!("{}  ({})", clip(&cmd, 200), t.from),
                    key: cmd,
                    path: PathBuf::new(),
                    line: 0,
                    col: 0,
                    buf: i,
                }
            })
            .collect();
        let p = Picker::list(Kind::Run, self.root.clone(), items);
        self.overlay = Some(Overlay::Picker(Box::new(p)));
    }

    /// Enter on a picker row.
    pub(super) fn run_item(&mut self, item: &Item) {
        if item.buf == TYPED {
            self.run_shell(&item.key);
        } else if let Some(t) = self.run.tasks.get(item.buf).cloned() {
            self.start_job(t.argv.join(" "), &t.argv);
        }
    }

    /// A command the user typed: the only thing that goes through a shell.
    pub(super) fn run_shell(&mut self, cmd: &str) {
        let cmd = cmd.trim();
        if cmd.is_empty() {
            self.msg = "no command".into();
            return;
        }
        self.start_job(cmd.to_string(), &["sh".into(), "-c".into(), cmd.into()]);
    }

    fn start_job(&mut self, title: String, argv: &[String]) {
        self.leave_insert();
        self.run.pane = None; // kills the previous job first
        let mut log = Log::default();
        let job = match Job::spawn(&self.root, argv) {
            Ok(j) => Some(j),
            Err(e) => {
                log.push(format!("{}: {e}\n", argv[0]).as_bytes());
                None
            }
        };
        self.run.pane = Some(Pane {
            title,
            job,
            log,
            focused: true,
            sel: 0,
            follow: true,
            top: 0,
            page: 1,
            g: false,
            seen: HashMap::new(),
        });
    }

    pub(super) fn output_open(&self) -> bool {
        self.run.pane.is_some()
    }

    pub(super) fn output_focused(&self) -> bool {
        self.run.pane.as_ref().is_some_and(|p| p.focused)
    }

    pub(super) fn output_focus(&mut self, on: bool) {
        if on && self.output_open() {
            self.leave_insert();
        }
        if let Some(p) = &mut self.run.pane {
            p.focused = on;
            self.leader = false;
        }
    }

    /// Keys while the pane has the focus; false = a global key.
    pub(super) fn output_key(&mut self, k: KeyEvent) -> bool {
        if !self.output_focused() {
            return false;
        }
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if std::mem::take(&mut self.leader) {
            if let KeyCode::Char(c) = k.code {
                self.output_focus(false);
                self.leader(c);
            }
            return true;
        }
        let Some(p) = &mut self.run.pane else {
            return false;
        };
        let g = std::mem::take(&mut p.g);
        match (k.code, ctrl) {
            (KeyCode::F(1), _) | (KeyCode::Char('q' | 's'), true) => return false,
            (KeyCode::Char('h' | 'l'), true) => {
                p.focused = false;
                return false;
            }
            (KeyCode::Char('c'), true) => {
                if let Some(j) = &mut p.job {
                    j.kill();
                }
            }
            (_, true) => {}
            (KeyCode::Tab, _) => {
                p.focused = false;
                if self.tree_visible {
                    self.focus = Focus::Tree;
                }
            }
            (KeyCode::Esc | KeyCode::Char('q'), _) => self.run.pane = None,
            (KeyCode::Char('j') | KeyCode::Down, _) => p.scroll(true, 1),
            (KeyCode::Char('k') | KeyCode::Up, _) => p.scroll(false, 1),
            (KeyCode::PageDown, _) => p.scroll(true, p.page),
            (KeyCode::PageUp, _) => p.scroll(false, p.page),
            (KeyCode::Char('G') | KeyCode::End, _) => p.select(usize::MAX),
            (KeyCode::Char('g'), _) if g => p.select(0),
            (KeyCode::Char('g'), _) => p.g = true,
            (KeyCode::Home, _) => p.select(0),
            (KeyCode::Char(' '), _) => self.leader = true,
            (KeyCode::Enter, _) => self.output_open_location(),
            _ => {}
        }
        true
    }

    fn output_open_location(&mut self) {
        let Some(p) = &self.run.pane else { return };
        let Some(Location {
            path, line, col, ..
        }) = location(&self.root, &p.log.get(p.sel))
        else {
            self.msg = "no path:line here".into();
            return;
        };
        self.record_jump();
        self.output_focus(false);
        self.show(&path, line.saturating_sub(1), col.saturating_sub(1));
    }

    /// Drain the job's output; true when a redraw is needed.
    pub(super) fn output_tick(&mut self) -> bool {
        let Some(p) = &mut self.run.pane else {
            return false;
        };
        let Some(j) = &mut p.job else { return false };
        let mut changed = false;
        for _ in 0..DRAIN {
            match j.rx.try_recv() {
                Ok(data) => {
                    p.sel = p.sel.saturating_sub(p.log.push(&data));
                    changed = true;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    changed |= !j.eof;
                    j.eof = true;
                    break;
                }
            }
        }
        if j.status.is_none()
            && let Ok(Some(s)) = j.child.try_wait()
        {
            j.status = Some(s);
            changed = true;
        }
        changed
    }

    /// Rows the pane takes from a body of `body` rows.
    pub(super) fn output_height(&self, body: u16) -> u16 {
        if self.run.pane.is_none() {
            return 0;
        }
        (body * 2 / 5).max(5).min(body.saturating_sub(1))
    }

    pub(super) fn draw_output(&mut self, f: &mut Frame, r: Rect) {
        let st = self.styles;
        let Some(p) = &mut self.run.pane else { return };
        if r.height == 0 {
            return;
        }
        self.hit.output = r;
        p.page = (r.height as usize).saturating_sub(1).max(1);
        let n = p.log.len();
        if p.follow {
            p.sel = n.saturating_sub(1);
        }
        p.top = p
            .top
            .min(p.sel)
            .max((p.sel + 1).saturating_sub(p.page))
            .min(n.saturating_sub(p.page));
        let (status, state) = match &p.job {
            Some(j) => match j.status {
                None => ("running".into(), st.warn),
                Some(s) if s.success() => (s.to_string(), st.ok),
                Some(s) => (s.to_string(), st.danger),
            },
            None => ("failed".into(), st.danger),
        };
        let w = r.width as usize;
        let title = if p.focused {
            st.title
        } else {
            st.surface_muted
        };
        let mut head = vec![
            Span::styled("── ", st.border),
            Span::styled(format!("[{status}]"), state),
            Span::styled(format!(" $ {} ", clip(&p.title, w)), title),
        ];
        let used: usize = head.iter().map(Span::width).sum();
        let hints = if p.focused {
            " Enter open  Ctrl-c kill  Esc close "
        } else {
            " Tab focus "
        };
        let hints = if used + Span::raw(hints).width() < w {
            hints
        } else {
            ""
        };
        let fill = w.saturating_sub(used + Span::raw(hints).width());
        head.push(Span::styled("─".repeat(fill), st.border));
        head.push(Span::styled(hints, st.surface_muted));
        let mut lines = vec![Line::from(head)];
        for i in p.top..n.min(p.top + p.page) {
            let full = p.log.get(i);
            let text = clip(&full, w);
            let line = if i == p.sel {
                let style = if p.focused { st.sel } else { st.sel_dim };
                let pad = w.saturating_sub(Span::raw(text.as_str()).width());
                Line::from(Span::styled(text + &" ".repeat(pad), style))
            } else if let Some(at) = {
                if p.seen.len() > MAX_LINES {
                    p.seen.clear();
                }
                p.seen
                    .entry(full.clone())
                    .or_insert_with(|| location(&self.root, &full).map(|l| l.span))
                    .clone()
            } {
                // The clipped line is a prefix of the clipped whole.
                let cut = |to| clip(&full[..to], w).len().min(text.len());
                let (a, b) = (cut(at.start), cut(at.end));
                Line::from(vec![
                    Span::raw(text[..a].to_string()),
                    Span::styled(text[a..b].to_string(), st.accent),
                    Span::raw(text[b..].to_string()),
                ])
            } else {
                Line::from(text)
            };
            lines.push(line);
        }
        wipe(f, r, st.surface);
        f.render_widget(Paragraph::new(lines), r);
    }

    /// Wheel (`Some(down)`) or click on screen row `row` of the pane at `r`.
    pub(super) fn output_mouse(&mut self, down: Option<bool>, row: u16, wheel: usize) {
        let y = self.hit.output.y;
        if down.is_none() {
            self.output_focus(true);
        }
        let Some(p) = &mut self.run.pane else { return };
        match down {
            Some(down) => p.scroll(down, wheel),
            None => {
                if row > y {
                    p.select(p.top + usize::from(row - y - 1));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_names_are_one_argument() {
        let d = tempfile::tempdir().unwrap();
        fs::write(
            d.path().join("package.json"),
            r#"{"scripts":{"x; touch pwned":"a","--prefix=/x":"b"}}"#,
        )
        .unwrap();
        fs::write(d.path().join("yarn.lock"), "").unwrap();
        let t = tasks(d.path());
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].argv, ["yarn", "run", "x; touch pwned"]);
    }

    #[test]
    fn make_and_just_names() {
        let make = ".PHONY: a\nX := 1\nY ::= 2\na b: c\n\techo: no\n%.o: %.c\nV=a:b\n";
        assert_eq!(make_targets(make), ["a", "b"]);
        let just = "set x := true\nalias t := test\n@test a='1:2': build\n  x: y\n_p:\n# c: d\n";
        assert_eq!(just_recipes(just), ["test"]);
    }

    #[test]
    fn log_strips_escapes_and_stays_bounded() {
        let mut l = Log::default();
        l.push(b"\x1b]0;title\x07\x1b[1;3");
        l.push(b"2mok\x1b(B\x1b[0m\x00\x08 \xc2\x9b\r\nnext");
        assert_eq!(
            (l.len(), l.get(0), l.get(1)),
            (2, "ok ".into(), "next".into())
        );
        let mut dropped = 0;
        for _ in 0..600 {
            dropped += l.push(&[b'a'; CHUNK]);
        }
        assert!(dropped > 0);
        assert!(l.bytes <= MAX_BYTES && l.lines.len() <= MAX_LINES);
        assert!(l.cur.len() <= MAX_LINE + 4);
        for _ in 0..3 * MAX_LINES {
            l.push(b"\n");
        }
        assert_eq!(l.lines.len(), MAX_LINES);
        l.push(&[0x80; 3 * MAX_LINE]);
        assert!(l.cur.len() <= MAX_LINE + 4);
    }

    #[test]
    fn locations() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("crate");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/a.rs"), "").unwrap();
        let file = root.join("src/a.rs");
        let at = |s| location(&root, s).map(|l| (l.path, l.line, l.col));
        assert_eq!(at("  --> src/a.rs:3:5"), Some((file.clone(), 3, 5)));
        assert_eq!(at("at f (src/a.rs:7)"), Some((file.clone(), 7, 1)));
        assert_eq!(at("crate/src/a.rs:2: bad"), Some((file, 2, 1)));
        assert_eq!(at("10:30:00 no.rs:1"), None);
    }
}
