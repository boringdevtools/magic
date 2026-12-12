//! Line buffer: `Vec<String>`, `\n` only (CRLF normalised on load, flag kept for save), revision
//! counter. Owner: E1.1.

use crate::pos::Pos;

/// Replace the text in `start..end` with `text`. [`Buffer::apply`] returns the inverse edit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Edit {
    pub start: Pos,
    pub end: Pos,
    pub text: String,
}

impl Edit {
    pub fn insert(at: Pos, text: &str) -> Edit {
        Edit {
            start: at,
            end: at,
            text: text.to_string(),
        }
    }

    pub fn delete(start: Pos, end: Pos) -> Edit {
        Edit {
            start,
            end,
            text: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Buffer {
    lines: Vec<String>,
    rev: u64,
    crlf: bool,
}

impl Default for Buffer {
    fn default() -> Self {
        Buffer {
            lines: vec![String::new()],
            rev: 0,
            crlf: false,
        }
    }
}

impl Buffer {
    /// Load text (CRLF → LF, remembered for [`Buffer::text_for_save`]). Revision 0.
    pub fn from_text(text: &str) -> Buffer {
        let _ = text;
        Buffer::default()
    }

    /// The whole text, `\n` line ends.
    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    /// The whole text with the line ends it was loaded with.
    pub fn text_for_save(&self) -> String {
        self.text()
    }

    /// Replace everything; counts as one edit (revision +1).
    pub fn set_text(&mut self, text: &str) {
        let _ = text;
    }

    /// +1 per applied edit.
    pub fn rev(&self) -> u64 {
        self.rev
    }

    pub fn crlf(&self) -> bool {
        self.crlf
    }

    /// Always ≥ 1.
    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// Line `i` without its line end (`""` past the end).
    pub fn line(&self, i: usize) -> &str {
        self.lines.get(i).map_or("", String::as_str)
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// Bytes of [`Buffer::text`].
    pub fn len_bytes(&self) -> usize {
        self.lines.iter().map(String::len).sum::<usize>() + self.lines.len() - 1
    }

    /// Apply `e` (positions clamped to the buffer and to grapheme boundaries), revision +1;
    /// returns the inverse edit.
    pub fn apply(&mut self, e: Edit) -> Edit {
        e
    }
}
