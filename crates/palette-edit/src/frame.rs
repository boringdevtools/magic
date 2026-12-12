//! What a host draws: the visible rows only, as styled spans. Owner: E1.4.

use std::ops::Range;

use crate::find::FindBar;
use crate::syntax::LineKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SpanKind {
    Text,
    Selection,
    Match,
    MatchCurrent,
    /// IME preedit, drawn inline at the caret.
    Preedit,
}

/// One visual row (a whole line or one soft-wrapped piece of it).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FrameRow {
    /// Concatenated, the spans are the row's text (tabs already expanded to spaces).
    pub spans: Vec<(SpanKind, String)>,
    pub kind: LineKind,
    /// Caret as a byte offset into the concatenated span text, if the caret is on this row.
    pub caret: Option<usize>,
    /// The same caret as a display cell from the row start (IME rect, pointer math).
    pub caret_cell: Option<usize>,
    /// Buffer line this row belongs to.
    pub line: usize,
    /// A soft-wrap continuation (not the line's first row).
    pub continued: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Frame {
    /// At most `Options::rows`.
    pub rows: Vec<FrameRow>,
    /// `(top, total)` in visual rows, for the scroll bar.
    pub scroll: (usize, usize),
    pub find: Option<FindBar>,
    /// Rows (indices into `rows`) that differ from the previous `frame()`; hosts patch only these.
    pub dirty_rows: Range<usize>,
}
