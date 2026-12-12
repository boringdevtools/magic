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
    /// The same caret as a display cell from the row start (IME rect, pointer math). May equal
    /// the text-area width (caret after a full row, preedit at the row end): hosts clamp.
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

/// Inputs for one visual row, all byte offsets into the buffer line.
pub(crate) struct RowIn<'a> {
    pub line: &'a str,
    pub start: usize,
    pub end: usize,
    pub kind: LineKind,
    pub line_no: usize,
    pub continued: bool,
    /// Selected byte range within the line.
    pub sel: Option<(usize, usize)>,
    /// `(start, end, current)` matches within the line.
    pub matches: &'a [(usize, usize, bool)],
    /// Caret byte column in the line, if the caret is on this row.
    pub caret: Option<usize>,
    pub preedit: Option<(&'a str, Option<usize>)>,
}

fn expand(s: &str, out: &mut String) {
    for c in s.chars() {
        if c == '\t' {
            out.push_str(&" ".repeat(crate::TAB_CELLS));
        } else {
            out.push(c);
        }
    }
}

pub(crate) fn build_row(r: &RowIn) -> FrameRow {
    let (s, e) = (r.start, r.end);
    let mut cuts = vec![s, e];
    let mut clip = |x: usize| {
        if x > s && x < e {
            cuts.push(x);
        }
    };
    if let Some((a, b)) = r.sel {
        clip(a);
        clip(b);
    }
    for &(a, b, _) in r.matches {
        clip(a);
        clip(b);
    }
    if let Some(c) = r.caret {
        clip(c);
    }
    cuts.sort_unstable();
    cuts.dedup();
    let kind_of = |a: usize| {
        if r.sel.is_some_and(|(x, y)| a >= x && a < y) {
            return SpanKind::Selection;
        }
        match r.matches.iter().find(|&&(x, y, _)| a >= x && a < y) {
            Some(&(_, _, true)) => SpanKind::MatchCurrent,
            Some(_) => SpanKind::Match,
            None => SpanKind::Text,
        }
    };
    let mut spans: Vec<(SpanKind, String)> = Vec::new();
    let (mut caret, mut caret_cell) = (None, None);
    let mut placed = r.caret.is_none();
    let mut text_len = 0usize;
    let mut place = |spans: &mut Vec<(SpanKind, String)>, text_len: &mut usize, upto: usize| {
        let mut off = *text_len;
        let mut cell = crate::wrap::cells_between(r.line, s, upto);
        if let Some((p, cur)) = r.preedit {
            let c = cur.map_or(p.len(), |c| crate::pos::snap(p, c));
            spans.push((SpanKind::Preedit, p.to_string()));
            off += p[..c].len();
            cell += crate::wrap::str_cells(&p[..c]);
            *text_len += p.len();
        }
        caret = Some(off);
        caret_cell = Some(cell);
    };
    for w in cuts.windows(2) {
        let (a, b) = (w[0], w[1]);
        if !placed && r.caret == Some(a) {
            place(&mut spans, &mut text_len, a);
            placed = true;
        }
        let mut t = String::new();
        expand(&r.line[a..b], &mut t);
        text_len += t.len();
        let k = kind_of(a);
        match spans.last_mut() {
            Some((lk, lt)) if *lk == k => lt.push_str(&t),
            _ => spans.push((k, t)),
        }
    }
    if !placed {
        place(&mut spans, &mut text_len, e);
    }
    // Caret byte offset: the expanded text before the caret column.
    if let (Some(c), None) = (r.caret, r.preedit) {
        let mut pre = String::new();
        expand(&r.line[s..c.min(e).max(s)], &mut pre);
        caret = Some(pre.len());
    }
    FrameRow {
        spans,
        kind: r.kind,
        caret,
        caret_cell,
        line: r.line_no,
        continued: r.continued,
    }
}
