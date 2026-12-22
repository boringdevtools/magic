//! `Space R` project replace: pattern, replacement, preview with per-hit toggle, apply.
//! A file is written only if it still has the bytes the preview was made from.

use super::picker::clip;
use super::popup::popup;
use super::style::Styles;
use super::vim::Mode;
use super::{App, Buf, Overlay, buf};
use crate::search::{self, WalkOpts};
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use regex::Regex;
use std::collections::HashSet;
use std::fs;
use std::io::{self, Read, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

const MAX_HITS: usize = 1000;
const MAX_FILE: u64 = 1 << 20;
/// File contents kept for the comparison at apply time.
const MAX_KEPT: usize = 64 << 20;
const MAX_WALK: usize = 200_000;
/// Chars shown before a match, and per snippet.
const LEAD: usize = 10;
const SNIPPET: usize = 80;

#[derive(Debug, Clone)]
struct Hit {
    /// Bytes of the match in the file.
    range: Range<usize>,
    with: String,
    line: usize,
    before: String,
    after: String,
    /// Where the match starts in both snippets, and its length in each.
    at: usize,
    old_len: usize,
    new_len: usize,
    on: bool,
}

#[derive(Debug, Clone)]
struct FileHits {
    path: PathBuf,
    content: String,
    hits: Vec<Hit>,
}

enum Msg {
    File(FileHits),
    Done { capped: bool, skipped: usize },
}

#[derive(Debug, Clone, Default)]
struct List {
    files: Vec<FileHits>,
    /// `(file, hit)` per row.
    rows: Vec<(usize, usize)>,
    sel: usize,
    /// Rows shown by the last draw.
    page: usize,
    rx: Option<Arc<Mutex<Receiver<Msg>>>>,
    cancel: Arc<AtomicBool>,
    capped: bool,
    /// Binary, non-UTF-8, oversize or unreadable files.
    skipped: usize,
}

#[derive(Debug, Clone)]
enum Step {
    Pattern,
    With(Regex),
    List(List),
    /// What was not written, after applying.
    Report(Vec<String>),
}

#[derive(Debug, Clone)]
pub struct Replace {
    step: Step,
    pattern: String,
    with: String,
}

impl Replace {
    /// Bottom bar text and cursor column.
    pub(super) fn bar(&self) -> (String, Option<u16>) {
        let t = match self.step {
            Step::Pattern => format!("replace pattern (regex): {}", self.pattern),
            Step::With(_) => format!("replace /{}/ with: {}", self.pattern, self.with),
            _ => return Default::default(),
        };
        let c = t.chars().count() as u16;
        (t, Some(c))
    }

    fn text(&mut self) -> Option<&mut String> {
        match self.step {
            Step::Pattern => Some(&mut self.pattern),
            Step::With(_) => Some(&mut self.with),
            _ => None,
        }
    }
}

fn snippet(parts: &[&str]) -> String {
    parts.concat().chars().take(SNIPPET).collect()
}

/// Matches of `re` line by line (the line ending and a BOM are never part of a match),
/// at most `room`; the flag says that there were more.
fn find(re: &Regex, with: &str, content: &str, room: usize) -> (Vec<Hit>, bool) {
    let mut out = Vec::new();
    let mut start = 0;
    for (n, full) in content.split_inclusive('\n').enumerate() {
        let mut line = full.strip_suffix('\n').unwrap_or(full);
        line = line.strip_suffix('\r').unwrap_or(line);
        let mut at = start;
        start += full.len();
        if n == 0
            && let Some(rest) = line.strip_prefix('\u{feff}')
        {
            at += line.len() - rest.len();
            line = rest;
        }
        for caps in re.captures_iter(line) {
            let Some(m) = caps.get(0) else { continue };
            let mut new = String::new();
            caps.expand(with, &mut new);
            if new == m.as_str() {
                continue;
            }
            if out.len() == room {
                return (out, true);
            }
            let lead = line[..m.start()]
                .char_indices()
                .rev()
                .nth(LEAD - 1)
                .map_or(0, |(i, _)| i);
            let dots = if lead > 0 { "…" } else { "" };
            let pre = &line[lead..m.start()];
            let post = &line[m.end()..];
            out.push(Hit {
                range: at + m.start()..at + m.end(),
                line: n + 1,
                before: snippet(&[dots, pre, m.as_str(), post]),
                after: snippet(&[dots, pre, &new, post]),
                at: dots.len() + pre.len(),
                old_len: m.len(),
                new_len: new.len(),
                with: new,
                on: true,
            });
        }
    }
    (out, false)
}

/// Text files only, as in grep.
fn read_text(path: &Path) -> Option<String> {
    let mut f = fs::File::open(path).ok()?;
    if f.metadata().ok()?.len() > MAX_FILE {
        return None;
    }
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes).ok()?;
    if bytes.iter().take(8192).any(|&b| b == 0) {
        return None;
    }
    String::from_utf8(bytes).ok()
}

fn scan(root: &Path, re: &Regex, with: &str, cancel: &AtomicBool, tx: &Sender<Msg>) {
    let opts = WalkOpts {
        max_entries: MAX_WALK,
        ..WalkOpts::default()
    };
    let paths = search::walk(root, &opts);
    let mut capped = paths.len() >= MAX_WALK;
    let (mut room, mut kept, mut skipped) = (MAX_HITS, 0, 0);
    for path in paths {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let Some(content) = read_text(&path) else {
            skipped += 1;
            continue;
        };
        let (hits, more) = find(re, with, &content, room);
        if !hits.is_empty() {
            if kept + content.len() > MAX_KEPT {
                capped = true;
                break;
            }
            kept += content.len();
            room -= hits.len();
            let file = FileHits {
                path,
                content,
                hits,
            };
            if tx.send(Msg::File(file)).is_err() {
                return;
            }
        }
        if more {
            capped = true;
            break;
        }
    }
    let _ = tx.send(Msg::Done { capped, skipped });
}

/// `path` is still a plain file reached without any link.
fn check_target(root: &Path, path: &Path) -> Result<fs::Metadata, String> {
    let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    let real = fs::canonicalize(path).map_err(|e| e.to_string())?;
    if meta.file_type().is_symlink() || real != path || !real.starts_with(root) {
        return Err("is a link now".into());
    }
    if !meta.is_file() {
        return Err("not a regular file now".into());
    }
    Ok(meta)
}

fn unchanged(path: &Path, content: &str) -> Result<(), String> {
    let same = fs::metadata(path).is_ok_and(|m| m.len() == content.len() as u64)
        && fs::read(path).is_ok_and(|b| b == content.as_bytes());
    same.then_some(())
        .ok_or_else(|| "changed since preview".into())
}

/// Temp file + rename, keeping the mode; the content is compared right before the rename.
fn write_checked(root: &Path, path: &Path, old: &str, new: &str) -> Result<(), String> {
    let perms = check_target(root, path)?.permissions();
    unchanged(path, old)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let tmp = path.with_file_name(format!(".{name}.vvr{}", std::process::id()));
    let fail = |e: io::Error| format!("write failed: {e}");
    // `create_new` never follows or reuses what is already there.
    let mut f = buf::create_tmp(&tmp).map_err(fail)?;
    let done = f
        .write_all(new.as_bytes())
        .and_then(|()| f.flush())
        .and_then(|()| fs::set_permissions(&tmp, perms))
        .map_err(fail)
        .and_then(|()| check_target(root, path).map(drop))
        .and_then(|()| unchanged(path, old))
        .and_then(|()| fs::rename(&tmp, path).map_err(fail));
    if done.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    done
}

/// The file with its checked hits replaced.
fn replaced(f: &FileHits) -> String {
    let mut out = String::with_capacity(f.content.len());
    let mut done = 0;
    for h in f.hits.iter().filter(|h| h.on) {
        out.push_str(&f.content[done..h.range.start]);
        out.push_str(&h.with);
        done = h.range.end;
    }
    out.push_str(&f.content[done..]);
    out
}

/// What the apply thread did.
struct Applied {
    hits: usize,
    written: Vec<PathBuf>,
    skipped: Vec<String>,
}

/// An apply in the background.
pub(super) struct Apply {
    /// Buffers with unsaved changes, kept current by [`App::apply_tick`].
    dirty: Arc<Mutex<HashSet<PathBuf>>>,
    thread: JoinHandle<Applied>,
    done: Receiver<()>,
}

fn write_all(root: &Path, files: &[FileHits], dirty: &Mutex<HashSet<PathBuf>>) -> Applied {
    let mut out = Applied {
        hits: 0,
        written: Vec::new(),
        skipped: Vec::new(),
    };
    for f in files {
        let n = f.hits.iter().filter(|h| h.on).count();
        if n == 0 {
            continue;
        }
        let done = if dirty.lock().is_ok_and(|d| d.contains(&f.path)) {
            Err("unsaved changes in an open buffer".into())
        } else {
            write_checked(root, &f.path, &f.content, &replaced(f))
        };
        match done {
            Ok(()) => {
                out.hits += n;
                out.written.push(f.path.clone());
            }
            Err(why) => {
                let p = f.path.strip_prefix(root).unwrap_or(&f.path);
                out.skipped.push(format!("{}: {why}", p.display()));
            }
        }
    }
    out
}

impl App {
    pub(super) fn open_replace(&mut self) {
        if self.replacing() {
            self.msg = "still replacing".into();
            return;
        }
        self.overlay = Some(Overlay::Replace(Box::new(Replace {
            step: Step::Pattern,
            pattern: String::new(),
            with: String::new(),
        })));
    }

    pub(super) fn replace_paste(&mut self, s: &str) {
        if let Some(Overlay::Replace(r)) = &mut self.overlay
            && let Some(t) = r.text()
        {
            t.push_str(s);
        }
    }

    pub(super) fn replace_key(&mut self, k: KeyEvent) {
        let Some(Overlay::Replace(r)) = &mut self.overlay else {
            return;
        };
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if k.code == KeyCode::Esc {
            if let Step::List(l) = &r.step {
                l.cancel.store(true, Ordering::Relaxed);
            }
            self.overlay = None;
            return;
        }
        match &mut r.step {
            Step::Pattern | Step::With(_) => match k.code {
                KeyCode::Backspace => {
                    r.text().map(String::pop);
                }
                KeyCode::Char(c) if !ctrl => {
                    if let Some(t) = r.text() {
                        t.push(c);
                    }
                }
                KeyCode::Enter => self.replace_submit(),
                _ => {}
            },
            Step::List(l) => {
                let last = l.rows.len().saturating_sub(1);
                let page = l.page.max(1);
                match k.code {
                    KeyCode::Down | KeyCode::Char('j') => l.sel = (l.sel + 1).min(last),
                    KeyCode::Up | KeyCode::Char('k') => l.sel = l.sel.saturating_sub(1),
                    KeyCode::Char('n') if ctrl => l.sel = (l.sel + 1).min(last),
                    KeyCode::Char('p') if ctrl => l.sel = l.sel.saturating_sub(1),
                    KeyCode::PageDown => l.sel = (l.sel + page).min(last),
                    KeyCode::PageUp => l.sel = l.sel.saturating_sub(page),
                    KeyCode::Char(' ') => {
                        if let Some(&(f, h)) = l.rows.get(l.sel) {
                            l.files[f].hits[h].on ^= true;
                        }
                    }
                    KeyCode::Char('a') => {
                        let hits = l.files.iter_mut().flat_map(|f| &mut f.hits);
                        let on = l.rows.len() > hits.filter(|h| h.on).count();
                        for h in l.files.iter_mut().flat_map(|f| &mut f.hits) {
                            h.on = on;
                        }
                    }
                    KeyCode::Enter => self.replace_apply(),
                    _ => {}
                }
            }
            Step::Report(_) => {
                if k.code == KeyCode::Enter {
                    self.overlay = None;
                }
            }
        }
    }

    /// Enter in one of the two prompts.
    fn replace_submit(&mut self) {
        let Some(Overlay::Replace(r)) = &mut self.overlay else {
            return;
        };
        match &r.step {
            Step::Pattern if r.pattern.is_empty() => self.msg = "empty pattern".into(),
            Step::Pattern => match Regex::new(&r.pattern) {
                Ok(re) => r.step = Step::With(re),
                Err(e) => {
                    let e = e.to_string();
                    let why = e.lines().last().unwrap_or_default();
                    self.msg = format!("bad pattern: {why}");
                }
            },
            Step::With(re) => {
                let (tx, rx) = mpsc::channel();
                let list = List {
                    rx: Some(Arc::new(Mutex::new(rx))),
                    ..List::default()
                };
                let (root, re, with) = (self.root.clone(), re.clone(), r.with.clone());
                let cancel = list.cancel.clone();
                std::thread::spawn(move || scan(&root, &re, &with, &cancel, &tx));
                r.step = Step::List(list);
            }
            _ => {}
        }
    }

    /// Drain the scan; true when a redraw is needed.
    pub(super) fn replace_tick(&mut self) -> bool {
        let Some(Overlay::Replace(r)) = &mut self.overlay else {
            return false;
        };
        let Step::List(l) = &mut r.step else {
            return false;
        };
        let Some(rx) = l.rx.clone() else { return false };
        let Ok(rx) = rx.lock() else { return false };
        let mut changed = false;
        loop {
            match rx.try_recv() {
                Ok(Msg::File(f)) => {
                    let n = l.files.len();
                    l.rows.extend((0..f.hits.len()).map(|h| (n, h)));
                    l.files.push(f);
                }
                Ok(Msg::Done { capped, skipped }) => {
                    l.capped = capped;
                    l.skipped = skipped;
                    l.rx = None;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    // Gone without `Done`: the list is not complete.
                    l.capped |= l.rx.take().is_some();
                    changed = true;
                    break;
                }
            }
            changed = true;
        }
        changed
    }

    fn replace_apply(&mut self) {
        let Some(Overlay::Replace(r)) = &mut self.overlay else {
            return;
        };
        let Step::List(l) = &mut r.step else { return };
        if l.rx.is_some() {
            self.msg = "still scanning".into();
            return;
        }
        if !l.files.iter().flat_map(|f| &f.hits).any(|h| h.on) {
            self.msg = "nothing checked".into();
            return;
        }
        let files = std::mem::take(&mut l.files);
        self.overlay = None;
        let dirty = Arc::new(Mutex::new(self.dirty_paths()));
        let (tx, done) = mpsc::channel();
        let (root, seen) = (self.root.clone(), dirty.clone());
        let thread = std::thread::spawn(move || {
            let out = write_all(&root, &files, &seen);
            let _ = tx.send(());
            out
        });
        self.apply = Some(Apply {
            dirty,
            thread,
            done,
        });
        self.msg = "replacing…".into();
    }

    fn dirty_paths(&self) -> HashSet<PathBuf> {
        let dirty = self.bufs.iter().filter(|b| b.dirty());
        dirty.map(|b| b.path.clone()).collect()
    }

    /// An apply is still writing.
    pub fn replacing(&self) -> bool {
        self.apply.is_some()
    }

    /// Tell the thread what became dirty; take its result when it is done.
    pub(super) fn apply_tick(&mut self) -> bool {
        let Some(a) = &self.apply else { return false };
        if let Ok(mut d) = a.dirty.lock() {
            *d = self.dirty_paths();
        }
        if a.done.try_recv() == Err(TryRecvError::Empty) {
            return false;
        }
        self.finish_apply();
        true
    }

    /// Wait for the writes (also on quit: a half-done replace would be worse).
    pub(crate) fn finish_apply(&mut self) {
        let Some(a) = self.apply.take() else { return };
        let Ok(done) = a.thread.join() else {
            self.msg = "replace failed".into();
            return;
        };
        let mut msg = format!("replaced {} in {} files", done.hits, done.written.len());
        self.reload_written(&done.written);
        if !done.skipped.is_empty() {
            msg = format!("{msg}, skipped {}", done.skipped.len());
            if self.overlay.is_none() {
                self.overlay = Some(Overlay::Replace(Box::new(Replace {
                    step: Step::Report(done.skipped),
                    pattern: String::new(),
                    with: String::new(),
                })));
            }
        }
        self.msg = msg;
    }

    /// Clean buffers of written files take the new content; the cursor stays.
    fn reload_written(&mut self, written: &[PathBuf]) {
        for i in 0..self.bufs.len() {
            let b = &mut self.bufs[i];
            if b.dirty() || !written.contains(&b.path) {
                continue;
            }
            if let Ok((mut new, _)) = Buf::open(&b.path) {
                let (line, col) = b.editor.cursor_chars();
                new.editor.set_cursor_chars(line, col);
                new.hscroll = b.hscroll;
                *b = new;
                if i == self.cur && self.vim.mode == Mode::Visual {
                    self.reset_modal();
                }
            }
        }
    }

    /// The preview list or the skip report over `body`.
    pub(super) fn draw_replace(&mut self, f: &mut Frame, body: Rect) {
        let st = self.styles;
        let root = &self.root;
        let Some(Overlay::Replace(r)) = &mut self.overlay else {
            return;
        };
        let (title, hints) = match r.step {
            Step::Pattern | Step::With(_) => return,
            Step::Report(_) => ("Not written", "Enter/Esc close"),
            Step::List(_) => ("Replace", "Space toggle  a all  Enter apply  Esc cancel"),
        };
        let area = popup(f, &st, body, title, hints);
        let width = area.width as usize;
        let row = |t: String, style| Line::from(Span::styled(clip(&t, width), style));
        let mut lines = Vec::new();
        match &mut r.step {
            Step::Pattern | Step::With(_) => {}
            Step::Report(skipped) => {
                lines.extend(skipped.iter().map(|s| row(s.clone(), st.fg)));
            }
            Step::List(l) => {
                let all = l.files.iter().flat_map(|f| &f.hits);
                let checked = all.filter(|h| h.on).count();
                let busy = if l.rx.is_some() { "  scanning…" } else { "" };
                lines.push(row(
                    format!(
                        "/{}/ -> {}   {} hits, {checked} checked{busy}",
                        r.pattern,
                        r.with,
                        l.rows.len()
                    ),
                    st.bold,
                ));
                let mut notes = Vec::new();
                if l.capped {
                    notes.push("capped: only the listed hits are replaced".to_string());
                }
                if l.skipped > 0 {
                    notes.push(format!(
                        "{} files not searched (binary, not UTF-8, too large)",
                        l.skipped
                    ));
                }
                if !notes.is_empty() {
                    lines.push(row(notes.join("; "), st.warn));
                }
                l.page = (area.height as usize).saturating_sub(lines.len());
                let start = l.sel.saturating_sub(l.page.saturating_sub(1));
                for (i, &(fi, hi)) in l.rows.iter().enumerate().skip(start).take(l.page) {
                    let file = &l.files[fi];
                    let p = file.path.strip_prefix(root).unwrap_or(&file.path);
                    lines.push(hit_line(&st, p, &file.hits[hi], i == l.sel, width));
                }
            }
        }
        f.render_widget(Paragraph::new(lines), area);
    }
}

/// `▌[x] dir/name:line  before -> after`, the match tinted as removed and added.
fn hit_line(st: &Styles, path: &Path, h: &Hit, selected: bool, width: usize) -> Line<'static> {
    let base = if selected { st.sel } else { Style::new() };
    // Muted text may be unreadable on the selection.
    let muted = if selected { base } else { st.muted };
    let name = path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let mut dir = path.display().to_string();
    dir.truncate(dir.len().saturating_sub(name.len()));
    let check = match h.on {
        true if selected => ("[x] ", base),
        true => ("[x] ", st.ok),
        false => ("[ ] ", muted),
    };
    let mut spans = vec![
        if selected {
            Span::styled("▌", base.patch(st.bar))
        } else {
            Span::raw(" ")
        },
        Span::styled(check.0, check.1),
        Span::styled(clip(&dir, width), muted),
        Span::styled(clip(&format!("{name}:{}", h.line), width), base),
        Span::styled("  ", base),
    ];
    let used: usize = spans.iter().map(Span::width).sum();
    let half = width.saturating_sub(used + 4) / 2;
    // Without tints (16 colours) the text itself takes the state colour.
    let tint = |bg: Style, fg: Style| base.patch(if bg.bg.is_some() { bg } else { fg });
    let mut side = |text: &str, len: usize, style: Style| {
        let a = h.at.min(text.len());
        let b = (h.at + len).min(text.len());
        let mut room = half;
        for (part, style) in [(&text[..a], base), (&text[a..b], style), (&text[b..], base)] {
            let part = clip(part, room);
            room = room.saturating_sub(Span::raw(part.as_str()).width());
            spans.push(Span::styled(part, style));
        }
        spans.push(Span::styled(" -> ", muted));
    };
    side(&h.before, h.old_len, tint(st.del_bg, st.danger));
    side(&h.after, h.new_len, tint(st.add_bg, st.ok));
    spans.pop();
    let used: usize = spans.iter().map(Span::width).sum();
    spans.push(Span::styled(" ".repeat(width.saturating_sub(used)), base));
    Line::from(spans)
}
