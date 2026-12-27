//! The editor: buffer + selection + undo + wrap + find + syntax + preedit, driven by [`Cmd`].
//! Owner: E1.2 (commands, undo), E1.3 (view), E1.4 (find, syntax, frame).

use crate::buffer::{Buffer, Edit};
use crate::find::{FindCmd, FindState};
use crate::frame::{Frame, FrameRow, RowIn, build_row};
use crate::pos::{Pos, Sel, prev_boundary, snap};
use crate::syntax::{FenceCache, LineKind, Syntax};
use crate::undo::{Group, Kind, Undo};
use crate::wrap::Layout;
use crate::{MAX_TEXT, TAB_CELLS, motion, view, word};
use unicode_segmentation::UnicodeSegmentation;

mod lines;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Motion {
    Left,
    Right,
    /// Visual rows, sticky column.
    Up,
    Down,
    WordLeft,
    WordRight,
    /// Start of the visual row, then of the line.
    Home,
    /// End of the visual row, then of the line.
    End,
    DocStart,
    DocEnd,
    PageUp,
    PageDown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    /// Typed or pasted text (may contain `\n`; replaces the selection).
    Insert(String),
    /// Keeps the indent of the current line.
    Newline,
    Backspace,
    Delete,
    DeleteWordBack,
    DeleteWordFwd,
    /// `extend` = shift held: move `head`, keep `anchor`.
    Move(Motion, bool),
    SelectAll,
    Undo,
    Redo,
    Indent,
    Outdent,
    /// Selection (or the caret's line) into [`Outcome::clipboard`].
    Copy,
    Cut,
    /// IME preedit; empty text clears it. `cursor` = byte offset into `text`.
    Preedit {
        text: String,
        cursor: Option<usize>,
    },
    /// Pointer press on visual row `row` (from the top of the frame), display cell `cell`.
    /// `count`: 1 = caret, 2 = select word, 3 = select line.
    Click {
        row: usize,
        cell: usize,
        extend: bool,
        count: u8,
    },
    /// Pointer moved with the button down.
    Drag {
        row: usize,
        cell: usize,
    },
    /// Visual rows; positive = down.
    Scroll(isize),
    /// Text area size in cells.
    Resize {
        cols: usize,
        rows: usize,
    },
    Find(FindCmd),
}

/// What a command changed (hosts repaint/emit only what is needed).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Changed {
    pub text: bool,
    pub cursor: bool,
    pub scroll: bool,
}

impl Changed {
    pub fn any(&self) -> bool {
        self.text || self.cursor || self.scroll
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    pub changed: Changed,
    /// Text for the clipboard (`Copy`, `Cut`).
    pub clipboard: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    pub syntax: Syntax,
    pub wrap: bool,
    /// Text area width in display cells.
    pub cols: usize,
    /// Visible rows.
    pub rows: usize,
    pub read_only: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            syntax: Syntax::Plain,
            wrap: true,
            cols: 80,
            rows: 24,
            read_only: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Editor {
    buf: Buffer,
    sel: Sel,
    opts: Options,
    saved_rev: u64,
    undo: Undo,
    layout: Layout,
    syn: FenceCache,
    top: usize,
    sticky: Option<usize>,
    preedit: Option<(String, Option<usize>)>,
    find: Option<FindState>,
    find_dirty: bool,
    prev_rows: Vec<FrameRow>,
    max_text: usize,
}

impl Editor {
    pub fn new(text: &str, opts: Options) -> Editor {
        let buf = Buffer::from_text(text);
        let syn = if opts.syntax == Syntax::Markdown {
            FenceCache::full(&buf)
        } else {
            FenceCache::default()
        };
        Editor {
            layout: Layout::new(opts.cols, opts.wrap),
            buf,
            sel: Sel::default(),
            opts,
            saved_rev: 0,
            undo: Undo::default(),
            syn,
            top: 0,
            sticky: None,
            preedit: None,
            find: None,
            find_dirty: false,
            prev_rows: Vec::new(),
            max_text: MAX_TEXT,
        }
    }

    /// Longest text edits may lead to, in bytes ([`MAX_TEXT`] unless set).
    pub fn set_max_text(&mut self, bytes: usize) {
        self.max_text = bytes;
    }

    /// Run one command. `now_ms` is the injected clock for undo coalescing.
    pub fn command(&mut self, cmd: Cmd, now_ms: u64) -> Outcome {
        let (rev0, sel0, top0) = (self.buf.rev(), self.sel, self.top);
        let pre0 = self.preedit.clone();
        self.find_dirty = false;
        let ro = self.opts.read_only;
        let keep_sticky = matches!(
            cmd,
            Cmd::Move(
                Motion::Up | Motion::Down | Motion::PageUp | Motion::PageDown,
                _
            )
        );
        let follow = !matches!(cmd, Cmd::Scroll(_) | Cmd::Find(_));
        let mut out = Outcome::default();
        match cmd {
            Cmd::Insert(t) if !ro => self.insert(&t, now_ms),
            Cmd::Newline if !ro => self.newline(now_ms),
            Cmd::Backspace if !ro => self.backspace(now_ms),
            Cmd::Delete if !ro => self.delete(now_ms),
            Cmd::DeleteWordBack if !ro => self.delete_word(false, now_ms),
            Cmd::DeleteWordFwd if !ro => self.delete_word(true, now_ms),
            Cmd::Move(m, extend) => self.do_move(m, extend),
            Cmd::SelectAll => {
                self.sel = Sel {
                    anchor: Pos::default(),
                    head: self.buf.end(),
                }
            }
            Cmd::Undo if !ro && !self.undo.in_group() => self.undo_redo(true),
            Cmd::Redo if !ro && !self.undo.in_group() => self.undo_redo(false),
            Cmd::Indent if !ro => self.indent(now_ms),
            Cmd::Outdent if !ro => self.outdent(now_ms),
            Cmd::Copy => out.clipboard = Some(self.copy_text().0),
            Cmd::Cut => {
                let (t, a, b) = self.copy_text();
                if !ro {
                    self.replace(a, b, "", Kind::Other, now_ms);
                }
                out.clipboard = Some(t);
            }
            Cmd::Preedit { text, cursor } if !ro => {
                self.preedit = if text.is_empty() {
                    None
                } else {
                    Some((text, cursor))
                };
            }
            Cmd::Click {
                row,
                cell,
                extend,
                count,
            } => self.click(row, cell, extend, count),
            Cmd::Drag { row, cell } => {
                let p = self.layout.pos_at(&self.buf, self.top + row, cell);
                self.sel.head = p;
            }
            Cmd::Scroll(n) => {
                let total = self.layout.total_rows(&self.buf);
                self.top = view::scrolled(self.top, n, total, self.opts.rows);
            }
            Cmd::Resize { cols, rows } => {
                let (cols, rows) = (cols.max(1), rows.max(1));
                if cols != self.opts.cols {
                    self.layout.reset(cols, self.opts.wrap);
                }
                self.opts.cols = cols;
                self.opts.rows = rows;
            }
            Cmd::Find(f) => self.find_cmd(f),
            _ => {}
        }
        if !keep_sticky {
            self.sticky = None;
        }
        if self.sel != sel0 && self.buf.rev() == rev0 {
            self.undo.seal();
        }
        if self.buf.rev() != rev0 {
            self.preedit = None;
            if let Some(f) = &mut self.find {
                f.invalidate();
            }
        }
        if follow {
            self.reveal();
        }
        let total = self.layout.total_rows(&self.buf);
        self.top = view::clamp_top(self.top, total, self.opts.rows);
        out.changed = Changed {
            text: self.buf.rev() != rev0,
            cursor: self.sel != sel0 || self.preedit != pre0 || self.find_dirty,
            scroll: self.top != top0,
        };
        out
    }

    /// Replace `a..b` (any order, clamped) with `text` as one undoable edit; the caret ends
    /// after the inserted text. No-op when read-only or the result would pass [`MAX_TEXT`].
    pub fn replace_range(&mut self, a: Pos, b: Pos, text: &str, now_ms: u64) -> Outcome {
        let mut out = Outcome::default();
        let (a, b) = Sel {
            anchor: self.buf.clamp(a),
            head: self.buf.clamp(b),
        }
        .ordered();
        let removed = self.buf.slice(a, b).len();
        if self.opts.read_only || self.buf.len_bytes() - removed + text.len() > self.max_text {
            return out;
        }
        let (rev0, sel0, top0) = (self.buf.rev(), self.sel, self.top);
        self.replace(a, b, text, Kind::Other, now_ms);
        if self.buf.rev() == rev0 {
            return out;
        }
        self.sticky = None;
        self.preedit = None;
        self.find_after_edit();
        self.reveal();
        let total = self.layout.total_rows(&self.buf);
        self.top = view::clamp_top(self.top, total, self.opts.rows);
        out.changed = Changed {
            text: true,
            cursor: self.sel != sel0,
            scroll: self.top != top0,
        };
        out
    }

    /// Every edit until the matching [`Editor::end_group`] undoes and redoes as one step, which
    /// restores the selection from before this call. Nests; `Undo`/`Redo` are ignored inside.
    pub fn begin_group(&mut self) {
        self.undo.begin_group(self.sel);
    }

    /// Close [`Editor::begin_group`]; a group without edits adds nothing.
    pub fn end_group(&mut self) {
        self.undo.end_group(self.sel);
    }

    /// Set the selection (clamped) and scroll the head into view.
    pub fn set_sel(&mut self, sel: Sel) {
        let sel = Sel {
            anchor: self.buf.clamp(sel.anchor),
            head: self.buf.clamp(sel.head),
        };
        if sel != self.sel {
            self.sel = sel;
            self.sticky = None;
            self.undo.seal();
            self.reveal();
        }
    }

    /// [`Editor::set_sel`], but scroll `show` into view instead of the selection's head
    /// (a selected newline ends at the start of the next line).
    pub fn set_sel_showing(&mut self, sel: Sel, show: Pos) {
        let top = self.top;
        self.set_sel(sel);
        let (row, _) = self.layout.locate_pos(&self.buf, self.buf.clamp(show));
        self.top = view::keep_visible(top, row, self.opts.rows);
    }

    /// First visible visual row.
    pub fn top(&self) -> usize {
        self.top
    }

    /// Visual row of the caret (from the start of the text).
    pub fn caret_row(&mut self) -> usize {
        self.layout.locate_pos(&self.buf, self.sel.head).0
    }

    /// Byte range `(start, end)` of the line shown on visual row `row` of the view.
    fn row_range(&mut self, row: usize) -> (usize, usize) {
        let (line, r) = self.layout.locate(&self.buf, self.top + row);
        self.layout.row_span(&self.buf, line, r)
    }

    /// Byte column where view row `row` starts (0 unless wrapped).
    pub fn row_start(&mut self, row: usize) -> usize {
        self.row_range(row).0
    }

    /// Byte column where view row `row` ends.
    pub fn row_end(&mut self, row: usize) -> usize {
        self.row_range(row).1
    }

    /// Position under display cell `cell` of view row `row`, clamped to the text.
    pub fn pos_at(&mut self, row: usize, cell: usize) -> Pos {
        self.layout.pos_at(&self.buf, self.top + row, cell)
    }

    /// Scroll so the caret's visual row is `row_in_view` rows below the top (clamped to the
    /// view and the text).
    pub fn scroll_caret_to(&mut self, row_in_view: usize) {
        let (row, _) = self.layout.locate_pos(&self.buf, self.sel.head);
        let top = row.saturating_sub(row_in_view.min(self.opts.rows - 1));
        let total = self.layout.total_rows(&self.buf);
        self.top = view::clamp_top(top, total, self.opts.rows);
    }

    /// Replace the whole text from outside (plugin push), as one undoable edit; the caret
    /// stays on the same line/column where it still exists.
    pub fn set_text(&mut self, text: &str) {
        let end = self.buf.end();
        let head = self.sel.head;
        let before = self.sel;
        self.undo.begin(Kind::Other, before, 0);
        let inv = self.apply_edit(Edit {
            start: Pos::default(),
            end,
            text: text.to_string(),
        });
        self.undo.push(inv);
        let p = self.buf.clamp(head);
        self.sel = Sel::caret(p);
        self.undo.end(self.sel, 0);
        self.undo.seal();
        self.preedit = None;
        self.find_after_edit();
        let total = self.layout.total_rows(&self.buf);
        self.top = view::clamp_top(self.top, total, self.opts.rows);
    }

    pub fn text(&self) -> String {
        self.buf.text()
    }

    pub fn buffer(&self) -> &Buffer {
        &self.buf
    }

    /// Buffer revision (+1 per edit).
    pub fn rev(&self) -> u64 {
        self.buf.rev()
    }

    pub fn sel(&self) -> Sel {
        self.sel
    }

    /// Caret as `(line, col in chars)` (the protocol's `cursor`).
    pub fn cursor_chars(&self) -> (usize, usize) {
        let h = self.sel.head;
        let col = self
            .buf
            .line(h.line)
            .get(..h.col)
            .map_or(0, |s| s.chars().count());
        (h.line, col)
    }

    /// Put the caret at `(line, col in chars)`, clamped; clears the selection.
    pub fn set_cursor_chars(&mut self, line: usize, col: usize) {
        let line = line.min(self.buf.line_count() - 1);
        let l = self.buf.line(line);
        let byte = l.char_indices().nth(col).map_or(l.len(), |(i, _)| i);
        self.sel = Sel::caret(Pos::new(line, snap(l, byte)));
        self.undo.seal();
        self.reveal();
    }

    pub fn options(&self) -> Options {
        self.opts
    }

    pub fn set_syntax(&mut self, syntax: Syntax) {
        let o = Options {
            syntax,
            ..self.opts
        };
        self.set_options(o);
    }

    pub fn set_read_only(&mut self, read_only: bool) {
        self.opts.read_only = read_only;
    }

    /// Replace the options (syntax, wrap, size, read-only); rewraps as needed.
    pub fn set_options(&mut self, opts: Options) {
        let old = self.opts;
        self.opts = Options {
            cols: opts.cols.max(1),
            rows: opts.rows.max(1),
            ..opts
        };
        if old.cols != self.opts.cols || old.wrap != self.opts.wrap {
            self.layout.reset(self.opts.cols, self.opts.wrap);
        }
        if old.syntax != self.opts.syntax {
            self.syn = if self.opts.syntax == Syntax::Markdown {
                FenceCache::full(&self.buf)
            } else {
                FenceCache::default()
            };
        }
        let total = self.layout.total_rows(&self.buf);
        self.top = view::clamp_top(self.top, total, self.opts.rows);
        self.reveal();
    }

    /// The selected text (`""` for a plain caret).
    pub fn selected_text(&self) -> String {
        let (a, b) = self.sel.ordered();
        self.buf.slice(a, b)
    }

    /// Remember the current revision as saved (plugin `changed`/`save` sent, file written).
    pub fn mark_saved(&mut self) {
        self.saved_rev = self.buf.rev();
    }

    /// Edited since the last [`Editor::mark_saved`] (or since `new`).
    pub fn is_dirty(&self) -> bool {
        self.buf.rev() != self.saved_rev
    }

    /// The visible rows (builds only those).
    pub fn frame(&mut self) -> Frame {
        let total = self.layout.total_rows(&self.buf);
        self.top = view::clamp_top(self.top, total, self.opts.rows);
        let (a, b) = self.sel.ordered();
        let (caret_row, _) = self.layout.locate_pos(&self.buf, self.sel.head);
        let head = self.sel.head;
        let md = self.opts.syntax == Syntax::Markdown;
        let mut rows = Vec::with_capacity(self.opts.rows);
        let cur = self.find.as_ref().and_then(|f| f.current);
        let all: &[(Pos, Pos)] = match &mut self.find {
            Some(f) => f.matches(&self.buf),
            None => &[],
        };
        for g in self.top..(self.top + self.opts.rows).min(total) {
            let (ln, r) = self.layout.locate(&self.buf, g);
            let (s, e) = self.layout.row_span(&self.buf, ln, r);
            let line = self.buf.line(ln);
            let sel = (ln >= a.line && ln <= b.line)
                .then_some({
                    (
                        if ln == a.line { a.col } else { 0 },
                        if ln == b.line { b.col } else { line.len() },
                    )
                })
                .filter(|(x, y)| x < y);
            let from = all.partition_point(|m| m.0.line < ln);
            let ms: Vec<(usize, usize, bool)> = all[from..]
                .iter()
                .enumerate()
                .take_while(|(_, m)| m.0.line == ln)
                .filter(|(_, m)| m.0.col < e && m.1.col > s)
                .map(|(i, m)| (m.0.col, m.1.col, cur == Some(from + i)))
                .collect();
            let on_caret = g == caret_row;
            rows.push(build_row(&RowIn {
                line,
                start: s,
                end: e,
                kind: if md {
                    self.syn.kind(ln, line)
                } else {
                    LineKind::Plain
                },
                line_no: ln,
                continued: r > 0,
                sel,
                matches: &ms,
                caret: on_caret.then_some(head.col),
                preedit: if on_caret {
                    self.preedit.as_ref().map(|(t, c)| (t.as_str(), *c))
                } else {
                    None
                },
            }));
        }
        let n = rows.len().max(self.prev_rows.len());
        let differs = |i: usize| rows.get(i) != self.prev_rows.get(i);
        let dirty_rows = match (0..n).find(|&i| differs(i)) {
            Some(first) => first..(0..n).rev().find(|&i| differs(i)).map_or(first, |l| l + 1),
            None => 0..0,
        };
        self.prev_rows.clone_from(&rows);
        let find = self.find.as_mut().map(|f| f.bar(&self.buf));
        Frame {
            rows,
            scroll: (self.top, total),
            find,
            dirty_rows,
        }
    }

    // ---- internals -------------------------------------------------------------------

    fn apply_edit(&mut self, e: Edit) -> Edit {
        self.apply_edit_with(e, true)
    }

    fn apply_edit_with(&mut self, e: Edit, snap: bool) -> Edit {
        let inv = if snap {
            self.buf.apply(e)
        } else {
            self.buf.apply_exact(e)
        };
        let old = inv.text.matches('\n').count() + 1;
        let new = inv.end.line - inv.start.line + 1;
        self.layout.splice(inv.start.line, old, new);
        if self.opts.syntax == Syntax::Markdown {
            self.syn.splice(&self.buf, inv.start.line, old, new);
        }
        inv
    }

    fn find_after_edit(&mut self) {
        if let Some(f) = &mut self.find {
            f.invalidate();
        }
    }

    /// One undoable edit; the caret ends after the inserted text.
    fn replace(&mut self, a: Pos, b: Pos, text: &str, kind: Kind, now: u64) {
        if a == b && text.is_empty() {
            return;
        }
        self.undo.begin(kind, self.sel, now);
        let inv = self.apply_edit(Edit {
            start: a,
            end: b,
            text: text.to_string(),
        });
        let end = inv.end;
        self.undo.push(inv);
        self.sel = Sel::caret(end);
        self.undo.end(self.sel, now);
    }

    fn reveal(&mut self) {
        let (row, _) = self.layout.locate_pos(&self.buf, self.sel.head);
        self.top = view::keep_visible(self.top, row, self.opts.rows);
    }

    fn insert(&mut self, text: &str, now: u64) {
        if text.is_empty() {
            return;
        }
        let (a, b) = self.sel.ordered();
        let removed = self.buf.slice(a, b).len();
        if self.buf.len_bytes() - removed + text.len() > self.max_text {
            return;
        }
        let single = !text.contains(['\n', '\r']) && text.graphemes(true).count() == 1;
        let kind = if single {
            Kind::Typing {
                ws: text.trim().is_empty(),
            }
        } else {
            Kind::Other
        };
        self.replace(a, b, text, kind, now);
    }

    fn newline(&mut self, now: u64) {
        let (a, b) = self.sel.ordered();
        let line = self.buf.line(a.line);
        let indent: String = line[..a.col]
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        let text = format!("\n{indent}");
        if self.buf.len_bytes() + text.len() > self.max_text {
            return;
        }
        self.replace(a, b, &text, Kind::Other, now);
    }

    fn backspace(&mut self, now: u64) {
        let (a, b) = self.sel.ordered();
        if a != b {
            return self.replace(a, b, "", Kind::Other, now);
        }
        let start = if a.col > 0 {
            Pos::new(a.line, prev_boundary(self.buf.line(a.line), a.col))
        } else if a.line > 0 {
            Pos::new(a.line - 1, self.buf.line(a.line - 1).len())
        } else {
            return;
        };
        self.replace(start, a, "", Kind::Back, now);
    }

    fn delete(&mut self, now: u64) {
        let (a, b) = self.sel.ordered();
        if a != b {
            return self.replace(a, b, "", Kind::Other, now);
        }
        let end = motion::right(&self.buf, a);
        self.replace(a, end, "", Kind::Del, now);
    }

    fn delete_word(&mut self, fwd: bool, now: u64) {
        let (a, b) = self.sel.ordered();
        if a != b {
            return self.replace(a, b, "", Kind::Other, now);
        }
        if fwd {
            let end = word::word_right(&self.buf, a);
            self.replace(a, end, "", Kind::Other, now);
        } else {
            let start = word::word_left(&self.buf, a);
            self.replace(start, a, "", Kind::Other, now);
        }
    }

    fn cell_of_head(&mut self) -> usize {
        self.layout.locate_pos(&self.buf, self.sel.head).1
    }

    fn do_move(&mut self, m: Motion, extend: bool) {
        let head = self.sel.head;
        let (lo, hi) = self.sel.ordered();
        let collapse = !extend && !self.sel.is_empty();
        let new = match m {
            Motion::Left if collapse => lo,
            Motion::Right if collapse => hi,
            Motion::Left => motion::left(&self.buf, head),
            Motion::Right => motion::right(&self.buf, head),
            Motion::Up | Motion::Down | Motion::PageUp | Motion::PageDown => {
                let cell = match self.sticky {
                    Some(c) => c,
                    None => self.cell_of_head(),
                };
                self.sticky = Some(cell);
                let page = view::page(self.opts.rows) as isize;
                let delta = match m {
                    Motion::Up => -1,
                    Motion::Down => 1,
                    Motion::PageUp => -page,
                    _ => page,
                };
                if matches!(m, Motion::PageUp | Motion::PageDown) {
                    let total = self.layout.total_rows(&self.buf);
                    self.top = view::scrolled(self.top, delta, total, self.opts.rows);
                }
                motion::vertical(&self.buf, &mut self.layout, head, delta, cell)
            }
            Motion::WordLeft => word::word_left(&self.buf, head),
            Motion::WordRight => word::word_right(&self.buf, head),
            Motion::Home => motion::home(&self.buf, &mut self.layout, head),
            Motion::End => motion::end(&self.buf, &mut self.layout, head),
            Motion::DocStart => Pos::default(),
            Motion::DocEnd => self.buf.end(),
        };
        self.sel = if extend {
            Sel {
                anchor: self.sel.anchor,
                head: new,
            }
        } else {
            Sel::caret(new)
        };
    }

    /// `(text, start, end)` to copy or cut: the selection, else the caret's line with `\n`.
    fn copy_text(&self) -> (String, Pos, Pos) {
        let (a, b) = self.sel.ordered();
        if a != b {
            return (self.buf.slice(a, b), a, b);
        }
        let l = a.line;
        let n = self.buf.line_count();
        let text = format!("{}\n", self.buf.line(l));
        let (s, e) = if l + 1 < n {
            (Pos::new(l, 0), Pos::new(l + 1, 0))
        } else if l > 0 {
            (
                Pos::new(l - 1, self.buf.line(l - 1).len()),
                Pos::new(l, self.buf.line(l).len()),
            )
        } else {
            (Pos::new(0, 0), Pos::new(0, self.buf.line(0).len()))
        };
        (text, s, e)
    }

    fn click(&mut self, row: usize, cell: usize, extend: bool, count: u8) {
        let p = self.layout.pos_at(&self.buf, self.top + row, cell);
        self.sel = match count {
            0 | 1 if extend => Sel {
                anchor: self.sel.anchor,
                head: p,
            },
            0 | 1 => Sel::caret(p),
            2 => {
                let (s, e) = word::word_at(self.buf.line(p.line), p.col);
                Sel {
                    anchor: Pos::new(p.line, s),
                    head: Pos::new(p.line, e),
                }
            }
            _ => Sel {
                anchor: Pos::new(p.line, 0),
                head: if p.line + 1 < self.buf.line_count() {
                    Pos::new(p.line + 1, 0)
                } else {
                    self.buf.end()
                },
            },
        };
    }

    fn undo_redo(&mut self, undo: bool) {
        let g = if undo {
            self.undo.pop_undo()
        } else {
            self.undo.redo.pop()
        };
        let Some(g) = g else { return };
        let mut edits = Vec::with_capacity(g.edits.len());
        for e in g.edits.iter().rev() {
            edits.push(self.apply_edit_with(e.clone(), false));
        }
        self.sel = Sel {
            anchor: self.buf.clamp(g.before.anchor),
            head: self.buf.clamp(g.before.head),
        };
        let r: Group = Undo::reverted(&g, edits);
        if undo {
            self.undo.redo.push(r);
        } else {
            self.undo.push_undo(r);
        }
        self.undo.seal();
        self.preedit = None;
    }

    fn line_range(&self) -> (usize, usize) {
        let (a, b) = self.sel.ordered();
        // A selection that ends at column 0 of a later line does not include that line.
        let hi = if b.col == 0 && b.line > a.line {
            b.line - 1
        } else {
            b.line
        };
        (a.line, hi)
    }

    fn shift_sel(&mut self, deltas: &[(usize, isize)]) {
        let fix = |p: &mut Pos| {
            if let Some(&(_, d)) = deltas.iter().find(|(l, _)| *l == p.line) {
                p.col = p.col.saturating_add_signed(d);
            }
        };
        fix(&mut self.sel.anchor);
        fix(&mut self.sel.head);
        self.sel = Sel {
            anchor: self.buf.clamp(self.sel.anchor),
            head: self.buf.clamp(self.sel.head),
        };
    }

    fn indent(&mut self, now: u64) {
        let (lo, hi) = self.line_range();
        let (a, b) = self.sel.ordered();
        let unit = " ".repeat(TAB_CELLS);
        if a.line == b.line {
            return self.replace(a, b, &unit, Kind::Other, now);
        }
        if self.buf.len_bytes() + unit.len() * (hi - lo + 1) > self.max_text {
            return;
        }
        self.undo.begin(Kind::Other, self.sel, now);
        let mut deltas = Vec::new();
        for l in lo..=hi {
            if self.buf.line(l).is_empty() {
                continue;
            }
            let inv = self.apply_edit(Edit::insert(Pos::new(l, 0), &unit));
            self.undo.push(inv);
            deltas.push((l, unit.len() as isize));
        }
        self.shift_sel(&deltas);
        self.undo.end(self.sel, now);
    }

    fn outdent(&mut self, now: u64) {
        let (lo, hi) = self.line_range();
        let mut cuts = Vec::new();
        for l in lo..=hi {
            let t = self.buf.line(l);
            let n = if t.starts_with('\t') {
                1
            } else {
                t.bytes().take(TAB_CELLS).take_while(|&b| b == b' ').count()
            };
            if n > 0 {
                cuts.push((l, n));
            }
        }
        if cuts.is_empty() {
            return;
        }
        self.undo.begin(Kind::Other, self.sel, now);
        let mut deltas = Vec::new();
        for (l, n) in cuts {
            let inv = self.apply_edit(Edit::delete(Pos::new(l, 0), Pos::new(l, n)));
            self.undo.push(inv);
            deltas.push((l, -(n as isize)));
        }
        self.shift_sel(&deltas);
        self.undo.end(self.sel, now);
    }

    fn reveal_match(&mut self, i: Option<usize>) {
        let Some(i) = i else { return };
        let Some(f) = &mut self.find else { return };
        let Some(&(s, _)) = f.matches(&self.buf).get(i) else {
            return;
        };
        let (row, _) = self.layout.locate_pos(&self.buf, s);
        self.top = view::keep_visible(self.top, row, self.opts.rows);
    }

    fn find_cmd(&mut self, cmd: FindCmd) {
        self.find_dirty = true;
        match cmd {
            FindCmd::Open => {
                let (a, b) = self.sel.ordered();
                let selected = (a.line == b.line && a != b).then(|| self.buf.slice(a, b));
                let query = selected
                    .or_else(|| self.find.as_ref().map(|f| f.query.clone()))
                    .unwrap_or_default();
                let mut f = FindState::new(query);
                f.current = f.first_from(&self.buf, a);
                let cur = f.current;
                self.find = Some(f);
                self.reveal_match(cur);
            }
            FindCmd::Query(q) => {
                let from = self.sel.ordered().0;
                let f = self.find.get_or_insert_with(FindState::default);
                f.query = q;
                f.invalidate();
                f.current = f.first_from(&self.buf, from);
                let cur = f.current;
                self.reveal_match(cur);
            }
            FindCmd::Next | FindCmd::Prev => {
                let Some(f) = &mut self.find else { return };
                let cur = f.step(&self.buf, cmd == FindCmd::Next);
                self.reveal_match(cur);
            }
            FindCmd::Accept => {
                if let Some(mut f) = self.find.take() {
                    let hit = f.current.and_then(|i| f.matches(&self.buf).get(i).copied());
                    if let Some((s, e)) = hit {
                        self.sel = Sel { anchor: s, head: e };
                    }
                }
                self.reveal();
            }
            FindCmd::Close => self.find = None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::SpanKind;

    fn ed(text: &str) -> Editor {
        Editor::new(
            text,
            Options {
                cols: 8,
                rows: 4,
                ..Options::default()
            },
        )
    }

    fn run(e: &mut Editor, cmds: Vec<Cmd>) {
        for c in cmds {
            e.command(c, 0);
        }
    }

    fn ins(s: &str) -> Cmd {
        Cmd::Insert(s.into())
    }

    fn mv(m: Motion) -> Cmd {
        Cmd::Move(m, false)
    }

    fn caret(e: &Editor) -> (usize, usize) {
        let h = e.sel().head;
        (h.line, h.col)
    }

    fn row_text(f: &Frame, i: usize) -> String {
        f.rows[i].spans.iter().map(|(_, t)| t.as_str()).collect()
    }

    #[test]
    fn editor_edit_table() {
        // (initial, commands, expected text, expected caret)
        type Case<'a> = (&'a str, Vec<Cmd>, &'a str, (usize, usize));
        let cases: Vec<Case> = vec![
            ("", vec![ins("ab")], "ab", (0, 2)),
            ("ab", vec![mv(Motion::DocEnd), Cmd::Backspace], "a", (0, 1)),
            (
                "a\nb",
                vec![mv(Motion::Down), mv(Motion::Home), Cmd::Backspace],
                "ab",
                (0, 1),
            ),
            ("ab", vec![Cmd::Delete], "b", (0, 0)),
            ("a\nb", vec![mv(Motion::End), Cmd::Delete], "ab", (0, 1)),
            (
                "  ab",
                vec![mv(Motion::DocEnd), Cmd::Newline],
                "  ab\n  ",
                (1, 2),
            ),
            ("ab", vec![Cmd::SelectAll, ins("x")], "x", (0, 1)),
            (
                "foo bar",
                vec![mv(Motion::DocEnd), Cmd::DeleteWordBack],
                "foo ",
                (0, 4),
            ),
            ("foo bar", vec![Cmd::DeleteWordFwd], "bar", (0, 0)),
            (
                "a\u{1F468}\u{200D}\u{1F469}b",
                vec![mv(Motion::Right), mv(Motion::Right), Cmd::Backspace],
                "ab",
                (0, 1),
            ),
            ("ab\ncd", vec![Cmd::Cut], "cd", (0, 0)),
            ("ab\ncd", vec![mv(Motion::Down), Cmd::Cut], "ab", (0, 2)),
            ("ab", vec![ins("x\ny")], "x\nyab", (1, 1)),
            (
                "ab\ncd",
                vec![
                    mv(Motion::DocEnd),
                    Cmd::Move(Motion::DocStart, true),
                    ins("z"),
                ],
                "z",
                (0, 1),
            ),
            ("ab", vec![Cmd::Indent], "    ab", (0, 4)),
            (
                "a\nb",
                vec![Cmd::SelectAll, Cmd::Indent],
                "    a\n    b",
                (1, 5),
            ),
            (
                "    a\n  b",
                vec![Cmd::SelectAll, Cmd::Outdent],
                "a\nb",
                (1, 1),
            ),
            ("\tx", vec![Cmd::Outdent], "x", (0, 0)),
        ];
        for (init, cmds, want, c) in cases {
            let mut e = ed(init);
            run(&mut e, cmds);
            assert_eq!((e.text().as_str(), caret(&e)), (want, c), "{init:?}");
        }
    }

    #[test]
    fn editor_clipboard_and_read_only() {
        let mut e = ed("ab\ncd");
        assert_eq!(e.command(Cmd::Copy, 0).clipboard.as_deref(), Some("ab\n"));
        run(&mut e, vec![Cmd::SelectAll]);
        assert_eq!(e.command(Cmd::Copy, 0).clipboard.as_deref(), Some("ab\ncd"));
        assert_eq!(e.selected_text(), "ab\ncd");
        e.set_read_only(true);
        let out = e.command(Cmd::Cut, 0);
        assert_eq!(
            (out.clipboard.as_deref(), e.text().as_str()),
            (Some("ab\ncd"), "ab\ncd")
        );
        assert!(!e.command(ins("x"), 0).changed.any());
        assert!(!e.command(Cmd::Undo, 0).changed.any());
        assert!(!e.is_dirty());
    }

    #[test]
    fn editor_motion_selection_and_sticky() {
        let mut e = ed("abcdef\nx\nabcdef");
        run(
            &mut e,
            vec![mv(Motion::Right), mv(Motion::Right), mv(Motion::Right)],
        );
        run(&mut e, vec![mv(Motion::Down)]);
        assert_eq!(caret(&e), (1, 1));
        run(&mut e, vec![mv(Motion::Down)]);
        assert_eq!(caret(&e), (2, 3), "sticky column survives the short line");
        run(&mut e, vec![mv(Motion::Left)]);
        run(&mut e, vec![mv(Motion::Up), mv(Motion::Up)]);
        assert_eq!(caret(&e), (0, 2), "a horizontal move resets it");
        run(
            &mut e,
            vec![
                Cmd::Move(Motion::Right, true),
                Cmd::Move(Motion::Right, true),
            ],
        );
        assert_eq!(e.selected_text(), "cd");
        run(&mut e, vec![mv(Motion::Left)]);
        assert_eq!(caret(&e), (0, 2), "left collapses to the start");
        run(&mut e, vec![Cmd::Move(Motion::WordRight, true)]);
        assert_eq!(e.selected_text(), "cdef");
        run(&mut e, vec![mv(Motion::DocEnd), mv(Motion::DocStart)]);
        assert_eq!(caret(&e), (0, 0));
    }

    #[test]
    fn editor_wrapped_rows_and_paging() {
        let text: String = (0..30).map(|i| format!("l{i}\n")).collect();
        let mut e = ed(&text);
        assert!(e.command(mv(Motion::PageDown), 0).changed.scroll);
        assert_eq!((caret(&e), e.frame().scroll.0), ((3, 0), 3));
        e.command(mv(Motion::PageUp), 0);
        assert_eq!((caret(&e), e.frame().scroll.0), ((0, 0), 0));
        // wrapped line: Down moves by visual row
        let mut e = ed("abcdefghijkl");
        e.command(mv(Motion::Down), 0);
        assert_eq!(caret(&e), (0, 8));
        e.command(Cmd::Scroll(5), 0);
        assert_eq!(
            e.frame().scroll,
            (0, 2),
            "fewer rows than the view: no scroll"
        );
        let f = e.frame();
        assert!(!f.rows[0].continued && f.rows[1].continued && f.rows[1].line == 0);
    }

    #[test]
    fn editor_scroll_keeps_caret_visible_and_resize() {
        let text: String = (0..20).map(|i| format!("{i}\n")).collect();
        let mut e = ed(&text);
        e.command(mv(Motion::DocEnd), 0);
        let f = e.frame();
        assert_eq!(f.scroll, (17, 21));
        assert!(f.rows.iter().any(|r| r.caret.is_some()));
        e.command(Cmd::Resize { cols: 8, rows: 10 }, 0);
        let f = e.frame();
        assert_eq!(f.rows.len(), 10);
        assert!(f.rows.iter().any(|r| r.caret.is_some()));
        e.command(Cmd::Scroll(-100), 0);
        assert_eq!(e.frame().scroll.0, 0);
    }

    #[test]
    fn editor_click_drag_counts() {
        let mut e = ed("foo bar\nbaz");
        let click = |row, cell, extend, count| Cmd::Click {
            row,
            cell,
            extend,
            count,
        };
        e.command(click(0, 5, false, 1), 0);
        assert_eq!(caret(&e), (0, 5));
        e.command(click(0, 5, true, 1), 0);
        e.command(Cmd::Drag { row: 1, cell: 2 }, 0);
        assert_eq!(e.sel().anchor, e.sel().anchor);
        e.command(click(0, 5, false, 2), 0);
        assert_eq!(e.selected_text(), "bar");
        e.command(click(0, 1, false, 3), 0);
        assert_eq!(e.selected_text(), "foo bar\n");
        e.command(click(1, 1, false, 3), 0);
        assert_eq!(e.selected_text(), "baz");
        e.command(click(9, 99, false, 1), 0);
        assert_eq!(caret(&e), (1, 3), "clamped");
    }

    #[test]
    fn undo_coalescing_with_fake_clock() {
        let mut e = ed("");
        let t = |e: &mut Editor, s: &str, now| e.command(ins(s), now);
        for (i, c) in "hello".chars().enumerate() {
            t(&mut e, &c.to_string(), i as u64 * 100);
        }
        t(&mut e, " ", 500);
        t(&mut e, "w", 600);
        t(&mut e, "x", 700);
        t(&mut e, "y", 2000); // > 1 s later: own group
        assert_eq!(e.text(), "hello wxy");
        e.command(Cmd::Undo, 0);
        assert_eq!(e.text(), "hello wx");
        e.command(Cmd::Undo, 0);
        assert_eq!(e.text(), "hello ");
        e.command(Cmd::Undo, 0);
        assert_eq!(e.text(), "");
        e.command(Cmd::Redo, 0);
        assert_eq!(e.text(), "hello ");
        e.command(Cmd::Redo, 0);
        e.command(Cmd::Redo, 0);
        assert_eq!(e.text(), "hello wxy");
        assert!(!e.command(Cmd::Redo, 0).changed.any());
        // edit clears redo
        e.command(Cmd::Undo, 0);
        t(&mut e, "z", 9000);
        assert!(!e.command(Cmd::Redo, 0).changed.any());
    }

    #[test]
    fn undo_groups_paste_newline_backspace() {
        let mut e = ed("");
        e.command(ins("ab"), 0); // 2 chars = paste, own group
        e.command(Cmd::Newline, 10);
        e.command(ins("c"), 20);
        e.command(Cmd::Backspace, 30);
        e.command(Cmd::Backspace, 40);
        assert_eq!(e.text(), "ab");
        e.command(Cmd::Undo, 60);
        assert_eq!(e.text(), "ab\nc", "backspaces are one group");
        e.command(Cmd::Undo, 60);
        assert_eq!(e.text(), "ab\n");
        e.command(Cmd::Undo, 60);
        assert_eq!(e.text(), "ab");
        e.command(Cmd::Undo, 60);
        assert_eq!(e.text(), "");
    }

    #[test]
    fn undo_restores_selection_and_set_text() {
        let mut e = ed("hello world");
        e.command(Cmd::SelectAll, 0);
        e.command(ins("x"), 0);
        e.command(Cmd::Undo, 0);
        assert_eq!(e.selected_text(), "hello world");
        e.set_cursor_chars(0, 5);
        e.set_text("hello\nthere");
        assert_eq!((e.text().as_str(), caret(&e)), ("hello\nthere", (0, 5)));
        e.set_text("hi");
        assert_eq!(caret(&e), (0, 2), "clamped");
        e.command(Cmd::Undo, 0);
        assert_eq!(e.text(), "hello\nthere");
        assert!(e.is_dirty());
        e.mark_saved();
        assert!(!e.is_dirty());
        assert_eq!(e.cursor_chars(), (0, 5));
    }

    #[test]
    fn undo_combining_mark_and_caret_moves() {
        let mut e = ed("xe");
        e.command(Cmd::Move(Motion::DocEnd, false), 0);
        e.command(ins("\u{301}"), 0);
        e.command(Cmd::Undo, 0);
        assert_eq!(e.text(), "xe");
        e.command(Cmd::Redo, 0);
        assert_eq!(e.text(), "xe\u{301}");
        let mut e = ed("");
        e.command(ins("a"), 0);
        e.command(Cmd::Move(Motion::Home, false), 10);
        e.command(Cmd::Move(Motion::End, false), 20);
        e.command(ins("b"), 30);
        e.command(Cmd::Undo, 40);
        assert_eq!(e.text(), "a");
    }

    #[test]
    fn find_current_follows_edits() {
        let mut e = ed("ab ab ab");
        e.command(Cmd::Find(FindCmd::Query("ab".into())), 0);
        e.command(Cmd::Find(FindCmd::Next), 0);
        e.command(Cmd::Find(FindCmd::Next), 0);
        e.command(Cmd::Move(Motion::DocStart, false), 0);
        e.command(ins("zz "), 1);
        let f = e.frame();
        assert_eq!(f.find.map(|b| (b.count, b.current)), Some((3, Some(2))));
    }

    #[test]
    fn undo_cap_groups() {
        let mut e = ed("");
        for i in 0..1100u64 {
            e.command(ins("ab"), i * 5000);
        }
        let mut n = 0;
        while e.command(Cmd::Undo, 0).changed.text {
            n += 1;
        }
        assert_eq!(n, crate::undo::MAX_GROUPS);
    }

    #[test]
    fn undo_property_random_commands_then_undo_all() {
        let mut state = 0x2545F4914F6CDD1Du64;
        let mut rnd = move |n: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % n as u64) as usize
        };
        let start = "alpha beta\n\n  gamma\u{4e2d}\u{6587}\ndelta";
        for _ in 0..100 {
            let mut e = ed(start);
            let mut now = 0;
            for _ in 0..60 {
                now += rnd(1500) as u64;
                let m = [
                    Motion::Left,
                    Motion::Right,
                    Motion::Up,
                    Motion::Down,
                    Motion::WordLeft,
                    Motion::WordRight,
                    Motion::Home,
                    Motion::End,
                    Motion::DocStart,
                    Motion::DocEnd,
                    Motion::PageUp,
                    Motion::PageDown,
                ][rnd(12)];
                let cmd = match rnd(14) {
                    0 => ins("x"),
                    1 => ins("yz "),
                    2 => ins("p\nq"),
                    3 => Cmd::Newline,
                    4 => Cmd::Backspace,
                    5 => Cmd::Delete,
                    6 => Cmd::DeleteWordBack,
                    7 => Cmd::DeleteWordFwd,
                    8 => Cmd::Cut,
                    9 => Cmd::Indent,
                    10 => Cmd::Outdent,
                    11 => Cmd::SelectAll,
                    12 => Cmd::Move(m, rnd(2) == 0),
                    _ => Cmd::Move(m, false),
                };
                e.command(cmd, now);
            }
            while e.command(Cmd::Undo, now).changed.text {}
            assert_eq!(e.text(), start);
            while e.command(Cmd::Redo, now).changed.text {}
            while e.command(Cmd::Undo, now).changed.text {}
            assert_eq!(e.text(), start);
        }
    }

    #[test]
    fn editor_max_text_refuses_insert() {
        let mut e = ed(&"a".repeat(crate::MAX_TEXT - 1));
        assert!(!e.command(ins("bb"), 0).changed.any());
        assert!(e.command(ins("b"), 0).changed.text);
        assert!(!e.command(Cmd::Newline, 0).changed.any());
    }

    #[test]
    fn frame_spans_selection_matches_preedit() {
        let mut e = ed("foo bar foo");
        e.command(Cmd::Find(FindCmd::Query("foo".into())), 0);
        let f = e.frame();
        let kinds: Vec<SpanKind> = f.rows[0].spans.iter().map(|s| s.0).collect();
        assert_eq!(kinds, [SpanKind::MatchCurrent, SpanKind::Text]);
        assert_eq!(row_text(&f, 0), "foo bar ");
        assert_eq!(
            f.find.as_ref().map(|b| (b.count, b.current)),
            Some((2, Some(0)))
        );
        e.command(Cmd::Find(FindCmd::Next), 0);
        let f = e.frame();
        assert_eq!(f.rows[1].spans[0], (SpanKind::MatchCurrent, "foo".into()));
        e.command(Cmd::Find(FindCmd::Accept), 0);
        assert_eq!(e.selected_text(), "foo");
        assert!(e.frame().find.is_none());
        e.command(Cmd::Move(Motion::DocStart, false), 0);
        e.command(Cmd::Move(Motion::Right, true), 0);
        e.command(Cmd::Move(Motion::Right, true), 0);
        let f = e.frame();
        assert_eq!(f.rows[0].spans[0], (SpanKind::Selection, "fo".into()));
        assert_eq!((f.rows[0].caret, f.rows[0].caret_cell), (Some(2), Some(2)));
        e.command(Cmd::Move(Motion::DocStart, false), 0);
        e.command(Cmd::Move(Motion::Right, false), 0);
        e.command(
            Cmd::Preedit {
                text: "中x".into(),
                cursor: Some(3),
            },
            0,
        );
        let f = e.frame();
        assert_eq!(f.rows[0].spans[1], (SpanKind::Preedit, "中x".into()));
        assert_eq!(row_text(&f, 0), "f中xoo bar ");
        assert_eq!((f.rows[0].caret, f.rows[0].caret_cell), (Some(4), Some(3)));
        e.command(
            Cmd::Preedit {
                text: String::new(),
                cursor: None,
            },
            0,
        );
        assert_eq!(row_text(&e.frame(), 0), "foo bar ");
    }

    #[test]
    fn frame_tabs_markdown_and_dirty_rows() {
        let mut e = Editor::new(
            "# T\n- a\n```\n# c\n```\n\tx",
            Options {
                syntax: Syntax::Markdown,
                cols: 20,
                rows: 6,
                ..Options::default()
            },
        );
        let f = e.frame();
        let kinds: Vec<LineKind> = f.rows.iter().map(|r| r.kind).collect();
        assert_eq!(
            kinds,
            [
                LineKind::H1,
                LineKind::List,
                LineKind::Fence,
                LineKind::Code,
                LineKind::Fence,
                LineKind::Plain
            ]
        );
        assert_eq!(row_text(&f, 5), "    x");
        assert_eq!(f.dirty_rows, 0..6);
        assert_eq!(e.frame().dirty_rows, 0..0);
        e.command(Cmd::Move(Motion::DocEnd, false), 0);
        assert_eq!(
            e.frame().dirty_rows,
            0..6,
            "caret moved off row 0 onto row 5"
        );
        e.command(ins("y"), 0);
        assert_eq!(e.frame().dirty_rows, 5..6);
        // closing the fence early changes the kinds below it
        e.command(Cmd::Move(Motion::DocStart, false), 0);
        e.command(Cmd::Move(Motion::Down, false), 0);
        e.command(Cmd::Move(Motion::Down, false), 0);
        e.command(Cmd::DeleteWordFwd, 0);
        let kinds: Vec<LineKind> = e.frame().rows.iter().map(|r| r.kind).collect();
        assert_eq!(kinds[3], LineKind::H1, "fence gone: no longer code");
        assert_eq!(kinds[5], LineKind::Code, "the closing fence now opens one");
        e.command(Cmd::Undo, 0);
        assert_eq!(e.frame().rows[2].kind, LineKind::Fence);
        e.set_syntax(Syntax::Plain);
        assert_eq!(e.frame().rows[0].kind, LineKind::Plain);
    }

    #[test]
    fn frame_wide_and_changed_flags() {
        let mut e = ed("中中中中中");
        let f = e.frame();
        assert_eq!((row_text(&f, 0).as_str(), f.rows.len()), ("中中中中", 2));
        let out = e.command(mv(Motion::Right), 0);
        assert_eq!(
            out.changed,
            Changed {
                text: false,
                cursor: true,
                scroll: false
            }
        );
        let out = e.command(ins("a"), 0);
        assert!(out.changed.text && out.changed.cursor);
        assert_eq!(e.cursor_chars(), (0, 2));
    }

    #[test]
    fn editor_replace_range_one_step() {
        let mut e = ed("abc\ndef");
        let o = e.replace_range(Pos::new(1, 1), Pos::new(0, 2), "X\nYZ", 0);
        assert!(o.changed.text);
        assert_eq!(e.text(), "abX\nYZef");
        assert_eq!(e.sel(), Sel::caret(Pos::new(1, 2)));
        e.command(Cmd::Undo, 0);
        assert_eq!(e.text(), "abc\ndef");
        let big = "x".repeat(MAX_TEXT);
        assert!(
            !e.replace_range(Pos::default(), Pos::default(), &big, 0)
                .changed
                .any()
        );
        e.set_read_only(true);
        assert!(
            !e.replace_range(Pos::default(), Pos::new(0, 1), "", 0)
                .changed
                .any()
        );
        assert_eq!(e.text(), "abc\ndef");
    }

    #[test]
    fn undo_group_is_one_step_and_nests() {
        let mut e = ed("one two");
        let before = Sel {
            anchor: Pos::new(0, 0),
            head: Pos::new(0, 3),
        };
        e.set_sel(before);
        e.begin_group();
        e.replace_range(Pos::new(0, 0), Pos::new(0, 3), "", 0);
        e.begin_group();
        run(&mut e, vec![ins("a"), ins(" "), ins("b")]);
        e.end_group();
        e.command(Cmd::Undo, 0); // ignored while a group is open
        e.command(Cmd::Newline, 9_000);
        e.end_group();
        let after = e.sel();
        assert_eq!(e.text(), "a b\n two");
        e.command(Cmd::Undo, 9_000);
        assert_eq!((e.text().as_str(), e.sel()), ("one two", before));
        e.command(Cmd::Redo, 9_000);
        assert_eq!((e.text().as_str(), e.sel()), ("a b\n two", after));
        // Typing after a group is its own step.
        e.command(ins("c"), 9_001);
        e.command(Cmd::Undo, 9_001);
        assert_eq!(e.text(), "a b\n two");
    }

    #[test]
    fn undo_group_empty_adds_nothing() {
        let mut e = ed("");
        e.command(ins("a"), 0);
        e.command(Cmd::Undo, 0);
        e.begin_group();
        e.replace_range(Pos::default(), Pos::default(), "", 0);
        e.end_group();
        e.end_group(); // unbalanced: no-op
        e.command(Cmd::Redo, 0);
        assert_eq!(e.text(), "a", "redo survives an empty group");
    }

    #[test]
    fn editor_set_sel_top_and_scroll_caret_to() {
        let text = (0..100)
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        let mut e = ed(&text);
        e.command(Cmd::Resize { cols: 20, rows: 10 }, 0);
        e.set_sel(Sel::caret(Pos::new(50, 99)));
        assert_eq!(e.sel(), Sel::caret(Pos::new(50, 2)));
        assert_eq!(e.top(), 41);
        e.scroll_caret_to(0);
        assert_eq!(e.top(), 50);
        e.scroll_caret_to(5);
        assert_eq!(e.top(), 45);
        e.scroll_caret_to(99);
        assert_eq!(e.top(), 41);
        e.set_sel(Sel::caret(Pos::new(99, 0)));
        e.scroll_caret_to(0);
        assert_eq!(e.top(), 90);
    }
}
