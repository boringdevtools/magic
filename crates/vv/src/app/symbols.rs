//! Symbols (regex per language), `gd` / `gr`, and the jump list.

use super::picker::{Item, Kind, Picker};
use super::{App, Mode, Overlay};
use crate::hl::Lang;
use crate::search::{self, WalkOpts};
use regex::Regex;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, LazyLock};

const MAX_FILES: usize = 50_000;
const MAX_SYMBOLS: usize = 20_000;
const MAX_FILE_BYTES: u64 = 1 << 20;
const MAX_JUMPS: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Sym {
    pub name: String,
    /// 1-based.
    pub line: usize,
    /// 0-based char column of the name.
    pub col: usize,
}

/// Each pattern captures the name in group 1.
fn patterns(lang: Lang) -> &'static [Regex] {
    fn build(p: &[&str]) -> Vec<Regex> {
        p.iter().filter_map(|p| Regex::new(p).ok()).collect()
    }
    macro_rules! set {
        ($($p:expr),+) => {{
            static R: LazyLock<Vec<Regex>> = LazyLock::new(|| build(&[$($p),+]));
            &R
        }};
    }
    macro_rules! script {
        () => {
            set!(
                r"^\s*(?:export\s+)?(?:default\s+)?(?:declare\s+)?(?:abstract\s+)?(?:async\s+)?(?:function\b\s*\*?|class\b|interface\b|enum\b|namespace\b)\s*([\p{L}_$][\p{L}\p{N}_$]*)",
                r"^\s*(?:export\s+)?(?:declare\s+)?type\s+([\p{L}_$][\p{L}\p{N}_$]*)\s*[=<]",
                r"^(?:export\s+)?(?:declare\s+)?(?:const|let|var)\s+([\p{L}_$][\p{L}\p{N}_$]*)",
                r"^\s+(?:export\s+)?(?:const|let)\s+([\p{L}_$][\p{L}\p{N}_$]*)\s*=\s*(?:async\s*)?(?:\(|function\b)",
                r"^\s+(?:(?:public|private|protected|static|async|override|readonly|get|set)\s+)*([\p{L}_$#][\p{L}\p{N}_$]*)\s*(?:<[^>]*>)?\([^;]*\)\s*(?::[^;={]+)?\{\s*$"
            )
        };
    }
    match lang {
        Lang::Rust => set!(
            r#"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:(?:default|async|const|unsafe|extern(?:\s+"[^"]*")?)\s+)*(?:fn|struct|enum|trait|type|mod|union)\s+([\p{L}_][\p{L}\p{N}_]*)"#,
            r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:const|static)\s+(?:mut\s+)?([\p{L}_][\p{L}\p{N}_]*)\s*:",
            r"^\s*macro_rules!\s*([\p{L}_][\p{L}\p{N}_]*)"
        ),
        Lang::Ts | Lang::Js => script!(),
        Lang::Css => set!(
            r"^\s*[.#]([\p{L}_-][\p{L}\p{N}_-]*)[^;]*[{,]\s*$",
            r"^\s*(--[\p{L}\p{N}_-]+)\s*:",
            r"^\s*@(?:keyframes|mixin)\s+([\p{L}\p{N}_-]+)"
        ),
        Lang::Html => set!(r#"\sid\s*=\s*["']([^"']+)["']"#),
        Lang::Bash => set!(
            r"^\s*(?:function\s+)?([\p{L}_][\p{L}\p{N}_:-]*)\s*\(\s*\)",
            r"^\s*function\s+([\p{L}_][\p{L}\p{N}_:-]*)",
            r"^(?:(?:export|readonly|declare|alias)\s+(?:-\w+\s+)*)?([\p{L}_][\p{L}\p{N}_]*)="
        ),
        Lang::Json => set!(r#"^(?: {2}|\t)?"([^"]+)"\s*:"#),
        Lang::Toml => set!(r"^\s*\[\[?\s*([^\]]+?)\s*\]", r"^([\p{L}\p{N}_-]+)\s*="),
        Lang::Yaml => set!(r"^([\p{L}\p{N}_.-]+)\s*:(?:\s|$)"),
    }
}

/// Words that look like a method head in scripts.
const NOT_NAMES: [&str; 6] = ["if", "for", "while", "switch", "catch", "function"];

pub(super) fn symbols(lang: Lang, text: &str) -> Vec<Sym> {
    let res = patterns(lang);
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        // Long (minified) lines are not worth the time.
        if line.len() > 1000 {
            continue;
        }
        let hit = res.iter().find_map(|r| r.captures(line)?.get(1));
        if let Some(m) = hit
            && !NOT_NAMES.contains(&m.as_str())
        {
            out.push(Sym {
                name: m.as_str().to_string(),
                line: i + 1,
                col: line[..m.start()].chars().count(),
            });
            if out.len() >= MAX_SYMBOLS {
                break;
            }
        }
    }
    out
}

fn lang_of(path: &Path, first_line: &str) -> Option<Lang> {
    Lang::from_path(path).or_else(|| Lang::from_first_line(first_line))
}

/// Non-alphanumeric characters (besides `_`) that are part of an identifier.
pub(super) fn word_chars(path: &Path, first_line: &str) -> &'static [char] {
    match lang_of(path, first_line) {
        Some(Lang::Ts | Lang::Js) => &['$'],
        Some(Lang::Css | Lang::Html | Lang::Toml | Lang::Yaml) => &['-'],
        _ => &[],
    }
}

/// Symbols of a file on disk; big, binary and unknown files have none.
fn file_symbols(path: &Path) -> Vec<Sym> {
    // Don't read what has an extension we don't know.
    if Lang::from_path(path).is_none() && path.extension().is_some() {
        return Vec::new();
    }
    let mut buf = Vec::new();
    let read = File::open(path).and_then(|f| f.take(MAX_FILE_BYTES + 1).read_to_end(&mut buf));
    if read.is_err() || buf.len() as u64 > MAX_FILE_BYTES || buf.contains(&0) {
        return Vec::new();
    }
    let Ok(text) = String::from_utf8(buf) else {
        return Vec::new();
    };
    match lang_of(path, text.lines().next().unwrap_or("")) {
        Some(l) => symbols(l, &text),
        None => Vec::new(),
    }
}

fn item(root: &Path, path: &Path, s: Sym) -> Item {
    let rel = path.strip_prefix(root).unwrap_or(path).display();
    Item {
        label: format!("{}  {rel}:{}", s.name, s.line),
        key: s.name,
        path: path.to_path_buf(),
        line: s.line,
        col: s.col,
        buf: 0,
    }
}

/// Walk and scan on a thread: one batch per file with (matching) symbols.
pub(super) fn scan(
    root: PathBuf,
    skip: Vec<PathBuf>,
    want: Option<String>,
    cancel: Arc<AtomicBool>,
) -> Receiver<Vec<Item>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let opts = WalkOpts {
            max_entries: MAX_FILES,
            ..WalkOpts::default()
        };
        let mut n = 0;
        for path in search::walk(&root, &opts) {
            if cancel.load(Ordering::Relaxed) || n >= MAX_SYMBOLS {
                break;
            }
            if skip.contains(&path) {
                continue;
            }
            let items: Vec<Item> = file_symbols(&path)
                .into_iter()
                .filter(|s| want.as_ref().is_none_or(|w| *w == s.name))
                .map(|s| item(&root, &path, s))
                .collect();
            n += items.len();
            if !items.is_empty() && tx.send(items).is_err() {
                break;
            }
        }
    });
    rx
}

/// A cursor position to come back to.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Loc {
    path: PathBuf,
    line: usize,
    col: usize,
}

#[derive(Default)]
pub(super) struct Jumps {
    back: Vec<Loc>,
    fwd: Vec<Loc>,
}

/// A `gd` waiting for the project scan.
pub(super) struct Pending {
    word: String,
    at: Loc,
    /// Hits in open buffers.
    found: Vec<Item>,
    rx: Receiver<Vec<Item>>,
    cancel: Arc<AtomicBool>,
}

impl App {
    fn here(&self) -> Option<Loc> {
        let b = self.current()?;
        let (line, col) = b.editor.cursor_chars();
        Some(Loc {
            path: b.path.clone(),
            line,
            col,
        })
    }

    /// Call before moving far.
    pub(super) fn record_jump(&mut self) {
        let Some(at) = self.here() else { return };
        self.jumps.fwd.clear();
        if self.jumps.back.last() != Some(&at) {
            self.jumps.back.push(at);
        }
        if self.jumps.back.len() > MAX_JUMPS {
            self.jumps.back.remove(0);
        }
    }

    pub(super) fn can_jump_forward(&self) -> bool {
        self.focus == super::Focus::Editor
            && self.vim.mode == Mode::Normal
            && !self.leader
            && !self.jumps.fwd.is_empty()
    }

    /// `Ctrl-o` (back) / `Ctrl-i` (forward).
    pub(super) fn jump(&mut self, fwd: bool) {
        let here = self.here();
        loop {
            let from = if fwd {
                &mut self.jumps.fwd
            } else {
                &mut self.jumps.back
            };
            let Some(to) = from.pop() else { return };
            if Some(&to) == here.as_ref() {
                continue;
            }
            if let Some(h) = here {
                if fwd {
                    self.jumps.back.push(h);
                } else {
                    self.jumps.fwd.push(h);
                }
            }
            return self.show(&to.path, to.line, to.col);
        }
    }

    /// Open `path` with the cursor at (0-based) `line`, `col`.
    pub(super) fn show(&mut self, path: &Path, line: usize, col: usize) {
        // Buffers hold canonical paths; `path` may go through `..` or a link.
        let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        self.open_file(&path);
        if let Some(b) = self.current_mut()
            && b.path == path
        {
            b.editor.set_cursor_chars(line, col);
            self.focus = super::Focus::Editor;
        }
    }

    /// Symbols of the open buffers as they are in memory, the current one first.
    fn open_symbols(&self, want: Option<&str>) -> (Vec<PathBuf>, Vec<Item>) {
        let others = self.bufs.iter().enumerate().filter(|(i, _)| *i != self.cur);
        let mut paths = Vec::new();
        let mut items = Vec::new();
        for b in self.current().into_iter().chain(others.map(|(_, b)| b)) {
            paths.push(b.path.clone());
            let buf = b.editor.buffer();
            let Some(lang) = lang_of(&b.path, buf.line(0)).filter(|_| !b.read_only) else {
                continue;
            };
            let found = symbols(lang, &b.editor.text())
                .into_iter()
                .filter(|s| want.is_none_or(|w| w == s.name));
            items.extend(found.map(|s| item(&self.root, &b.path, s)));
        }
        (paths, items)
    }

    /// `Space s`.
    pub(super) fn file_symbols_picker(&mut self) {
        let Some(b) = self.current() else {
            self.msg = "no open file".into();
            return;
        };
        let found = lang_of(&b.path, b.editor.buffer().line(0))
            .map(|l| symbols(l, &b.editor.text()))
            .unwrap_or_default();
        let items = found
            .into_iter()
            .map(|s| Item {
                label: format!("{}  :{}", s.name, s.line),
                key: s.name,
                path: b.path.clone(),
                line: s.line,
                col: s.col,
                buf: 0,
            })
            .collect();
        let p = Picker::list(Kind::Symbols, self.root.clone(), items);
        self.overlay = Some(Overlay::Picker(Box::new(p)));
    }

    /// `Space S`.
    pub(super) fn project_symbols_picker(&mut self) {
        let (skip, items) = self.open_symbols(None);
        let cancel = Arc::new(AtomicBool::new(false));
        let rx = scan(self.root.clone(), skip, None, cancel.clone());
        let mut p = Picker::list(Kind::Project, self.root.clone(), items);
        p.stream(rx, cancel);
        self.overlay = Some(Overlay::Picker(Box::new(p)));
    }

    /// The identifier under (or right after) the cursor.
    fn word(&self) -> Option<String> {
        let b = self.current()?;
        let (l, c) = b.editor.cursor_chars();
        let buf = b.editor.buffer();
        let extra = word_chars(&b.path, buf.line(0));
        let is = |ch: &char| ch.is_alphanumeric() || *ch == '_' || extra.contains(ch);
        let chars: Vec<char> = buf.line(l).chars().collect();
        let start = (c..chars.len()).find(|&i| is(&chars[i]))?;
        let lo = chars[..start]
            .iter()
            .rposition(|ch| !is(ch))
            .map_or(0, |i| i + 1);
        Some(chars[lo..].iter().take_while(|ch| is(ch)).collect())
    }

    /// `gd`.
    pub(super) fn goto_definition(&mut self) {
        let (Some(word), Some(at)) = (self.word(), self.here()) else {
            self.msg = "no word under cursor".into();
            return;
        };
        self.cancel_definition();
        let (skip, found) = self.open_symbols(Some(&word));
        let cancel = Arc::new(AtomicBool::new(false));
        let rx = scan(self.root.clone(), skip, Some(word.clone()), cancel.clone());
        self.msg = format!("searching definition of {word}…");
        self.pending_def = Some(Pending {
            word,
            at,
            found,
            rx,
            cancel,
        });
    }

    fn cancel_definition(&mut self) {
        if let Some(p) = self.pending_def.take() {
            p.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Deliver a finished `gd`, unless the user moved on meanwhile.
    pub(super) fn definition_tick(&mut self) -> bool {
        let Some(mut p) = self.pending_def.take() else {
            return false;
        };
        loop {
            match p.rx.try_recv() {
                Ok(items) => p.found.extend(items),
                Err(mpsc::TryRecvError::Empty) => {
                    self.pending_def = Some(p);
                    return false;
                }
                Err(mpsc::TryRecvError::Disconnected) => break,
            }
        }
        let idle = self.overlay.is_none()
            && self.vim.mode == Mode::Normal
            && self.vim.bar.is_none()
            && !self.leader;
        if !idle || self.here().as_ref() != Some(&p.at) {
            return false;
        }
        match p.found.as_slice() {
            [] => self.msg = format!("no definition of {}", p.word),
            [one] => {
                let (path, line, col) = (one.path.clone(), one.line, one.col);
                self.record_jump();
                self.msg.clear();
                self.show(&path, line.saturating_sub(1), col);
            }
            _ => {
                self.msg.clear();
                let list = Picker::list(Kind::Definitions, self.root.clone(), p.found);
                self.overlay = Some(Overlay::Picker(Box::new(list)));
            }
        }
        true
    }

    /// `gr`: whole-word grep.
    pub(super) fn references(&mut self) {
        let Some(word) = self.word() else {
            self.msg = "no word under cursor".into();
            return;
        };
        let unsaved: Vec<(PathBuf, String)> = self
            .bufs
            .iter()
            .filter(|b| b.dirty())
            .map(|b| (b.path.clone(), b.editor.text()))
            .collect();
        let p = Picker::refs(self.root.clone(), word, &unsaved);
        self.overlay = Some(Overlay::Picker(Box::new(p)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(lang: Lang, text: &str) -> Vec<String> {
        symbols(lang, text).into_iter().map(|s| s.name).collect()
    }

    #[test]
    fn rust() {
        let t = "pub(crate) async fn a() {}\n// fn no\nstruct B;\nimpl B {\n    const C: u8 = 0;\n    pub const unsafe fn d() {}\n}\nmacro_rules! e {}\nlet f = 1;\n";
        assert_eq!(names(Lang::Rust, t), ["a", "B", "C", "d", "e"]);
        let s = &symbols(Lang::Rust, "fn é() {}")[0];
        assert_eq!((s.line, s.col), (1, 3));
    }

    #[test]
    fn scripts() {
        let t = "export default async function a() {}\nclass B {\n  private async c(x: number): void {\n    if (x) {\n      const y = 1;\n    }\n  }\n}\nexport const d = 1;\n  const e = () => 1;\ntype F = string;\ninterface G {}\n";
        assert_eq!(names(Lang::Ts, t), ["a", "B", "c", "d", "e", "F", "G"]);
    }

    #[test]
    fn others() {
        assert_eq!(
            names(Lang::Bash, "a() {\n}\nfunction b {\nexport C=1\n"),
            ["a", "b", "C"]
        );
        assert_eq!(
            names(Lang::Css, ".a:hover {\n  --b: 1;\n  color: #fff;\n}\n"),
            ["a", "--b"]
        );
        assert_eq!(names(Lang::Toml, "[x.y]\nk = 1\n"), ["x.y", "k"]);
        assert_eq!(names(Lang::Yaml, "a:\n  b: 1\n"), ["a"]);
        assert_eq!(
            names(Lang::Json, "{\n  \"a\": {\n    \"b\": 1\n  }\n}"),
            ["a"]
        );
        assert_eq!(names(Lang::Html, "<div id=\"m\">"), ["m"]);
    }
}
