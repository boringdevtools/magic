//! The editor: buffer + selection + undo + wrap + find + syntax + preedit, driven by [`Cmd`].
//! Owner: E1.2 (commands, undo), E1.3 (view), E1.4 (find, syntax, frame).

use crate::buffer::Buffer;
use crate::find::FindCmd;
use crate::frame::Frame;
use crate::pos::{Pos, Sel};
use crate::syntax::Syntax;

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
}

impl Editor {
    pub fn new(text: &str, opts: Options) -> Editor {
        Editor {
            buf: Buffer::from_text(text),
            sel: Sel::default(),
            opts,
            saved_rev: 0,
        }
    }

    /// Run one command. `now_ms` is the injected clock for undo coalescing.
    pub fn command(&mut self, cmd: Cmd, now_ms: u64) -> Outcome {
        let _ = (cmd, now_ms);
        Outcome::default()
    }

    /// Replace the whole text from outside (plugin push), as one undoable edit; the caret
    /// stays on the same line/column where it still exists.
    pub fn set_text(&mut self, text: &str) {
        self.buf.set_text(text);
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
        let _ = (line, col);
        self.sel = Sel::caret(Pos::default());
    }

    pub fn options(&self) -> Options {
        self.opts
    }

    pub fn set_syntax(&mut self, syntax: Syntax) {
        self.opts.syntax = syntax;
    }

    pub fn set_read_only(&mut self, read_only: bool) {
        self.opts.read_only = read_only;
    }

    /// Replace the options (syntax, wrap, size, read-only); rewraps as needed.
    pub fn set_options(&mut self, opts: Options) {
        self.opts = opts;
    }

    /// The selected text (`""` for a plain caret).
    pub fn selected_text(&self) -> String {
        String::new()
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
        Frame::default()
    }
}
