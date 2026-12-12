//! `EditDoc`: Blitz document of the built-in editor. A fixed pool of row nodes is patched from a
//! `palette_edit::Frame` (only rows that differ from what is drawn), plus a find bar, status
//! line, scroll thumb and a switcher overlay that reuses the palette list's row markup.
//! Owner: E2.1 (S2). Plan: `docs/plans/palette-editor-plan.md` section 2.2.
//!
//! Layout contract for the shell/host (CSS px, see `edit_css`): the text area starts at
//! `(PAD_X, PAD_Y)`, rows are `ROW_H` high, a display cell is `cell_px().0` wide. The find bar and
//! switcher float over the text, so row geometry never shifts.

use anyhow::{Result, anyhow};
use blitz_dom::NodeId;
use cascivo_blitz::{App, ColorScheme, InteractiveDocument, Options, Viewport};
use palette_core::model::Row;
use palette_edit::{FindBar, Frame, FrameRow, LineKind, SpanKind};

use super::edit_css::{self, FOOT_H, PAD_X, PAD_Y, ROW_H, THUMB_W};
use super::list::ListNodes;
use super::theme::Theme;

/// Row nodes in the pool; frames with more rows are cut.
pub const MAX_EDIT_ROWS: usize = 120;
/// Child slots per row: text pieces plus the caret.
const SLOTS: usize = 7;
/// Rows of the switcher overlay (`ui::list` pool size).
const SWITCHER_ROWS: usize = palette_core::model::MAX_ROWS;

/// What surrounds the text: everything the host decides, not the core.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Chrome {
    /// Status line text (`saved here`, `synced 12:03`, an error).
    pub status: String,
    pub read_only: bool,
    /// Shown while the text is empty.
    pub placeholder: String,
    /// Switcher overlay (plugin `list`); `None` = closed.
    pub switcher: Option<Switcher>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Switcher {
    pub rows: Vec<Row>,
    pub selected: Option<usize>,
}

/// One drawn child of a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Span(SpanKind),
    Caret,
}

type Piece = (Kind, String);

fn kind_class(k: Kind) -> &'static str {
    match k {
        Kind::Span(SpanKind::Text) => "t",
        Kind::Span(SpanKind::Selection) => "s",
        Kind::Span(SpanKind::Match) => "m",
        Kind::Span(SpanKind::MatchCurrent) => "mc",
        Kind::Span(SpanKind::Preedit) => "p",
        Kind::Caret => "c",
    }
}

fn class_kind(c: &str) -> Option<Kind> {
    Some(match c {
        "t" => Kind::Span(SpanKind::Text),
        "s" => Kind::Span(SpanKind::Selection),
        "m" => Kind::Span(SpanKind::Match),
        "mc" => Kind::Span(SpanKind::MatchCurrent),
        "p" => Kind::Span(SpanKind::Preedit),
        "c" => Kind::Caret,
        _ => return None,
    })
}

fn line_class(k: LineKind) -> &'static str {
    match k {
        LineKind::Plain => "",
        LineKind::H1 => "h1",
        LineKind::H2 => "h2",
        LineKind::H3 => "h3",
        LineKind::List => "li",
        LineKind::Quote => "q",
        LineKind::Fence => "f",
        LineKind::Code => "cd",
    }
}

fn class_line(c: &str) -> LineKind {
    match c {
        "h1" => LineKind::H1,
        "h2" => LineKind::H2,
        "h3" => LineKind::H3,
        "li" => LineKind::List,
        "q" => LineKind::Quote,
        "f" => LineKind::Fence,
        "cd" => LineKind::Code,
        _ => LineKind::Plain,
    }
}

/// A frame row as drawn: adjacent equal span kinds merged, the caret inserted at its byte
/// offset, at most `SLOTS` pieces (extra non-caret neighbours are merged, the later kind wins).
fn pieces(row: &FrameRow) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::new();
    let mut at = 0usize;
    let mut caret = row.caret;
    for (kind, text) in &row.spans {
        let mut rest = text.as_str();
        while let Some(c) = caret.filter(|c| *c >= at && *c < at + rest.len()) {
            let mut i = c - at;
            while !rest.is_char_boundary(i) {
                i -= 1;
            }
            push(&mut out, Kind::Span(*kind), &rest[..i]);
            out.push((Kind::Caret, String::new()));
            caret = None;
            at += i;
            rest = &rest[i..];
        }
        push(&mut out, Kind::Span(*kind), rest);
        at += rest.len();
    }
    if caret.is_some() {
        out.push((Kind::Caret, String::new()));
    }
    while out.len() > SLOTS {
        let Some(i) = (0..out.len() - 1)
            .rev()
            .find(|i| out[*i].0 != Kind::Caret && out[*i + 1].0 != Kind::Caret)
        else {
            out.truncate(SLOTS);
            break;
        };
        let (kind, text) = out.remove(i + 1);
        out[i].1.push_str(&text);
        out[i].0 = kind;
    }
    out
}

fn push(out: &mut Vec<Piece>, kind: Kind, text: &str) {
    if text.is_empty() {
        return;
    }
    match out.last_mut() {
        Some((k, t)) if *k == kind => t.push_str(text),
        _ => out.push((kind, text.to_string())),
    }
}

/// What a pool row currently shows (compared with the next frame's row: no write when equal).
#[derive(Debug, Clone, Default, PartialEq)]
struct Drawn {
    line: &'static str,
    pieces: Vec<Piece>,
}

struct RowNode {
    root: NodeId,
    slots: [NodeId; SLOTS],
    drawn: Option<Drawn>,
}

/// What the DOM says, read back from it (tests, `query --json`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EditSnap {
    pub rows: Vec<EditRowSnap>,
    pub status: String,
    pub read_only: bool,
    pub placeholder: String,
    pub find: Option<FindSnap>,
    /// Scroll thumb `(top %, height %)` of the track, when scrollable.
    pub thumb: Option<(u32, u32)>,
    pub switcher: Option<SwitcherSnap>,
    pub theme: Theme,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EditRowSnap {
    pub kind: LineKind,
    /// Text spans as drawn (equal kinds merged), without the caret.
    pub spans: Vec<(SpanKind, String)>,
    /// Caret as a byte offset into the row text.
    pub caret: Option<usize>,
}

impl EditRowSnap {
    pub fn text(&self) -> String {
        self.spans.iter().map(|(_, t)| t.as_str()).collect()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FindSnap {
    pub query: String,
    /// `3/12`, `no match` or the bare count.
    pub counter: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SwitcherSnap {
    pub titles: Vec<String>,
    pub selected: Option<usize>,
}

/// Write counters (tests: "only changed rows are patched").
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    pub applies: usize,
    pub rows_patched: usize,
}

pub struct EditDoc {
    doc: InteractiveDocument,
    theme: Theme,
    ed: NodeId,
    rows: Vec<RowNode>,
    ph: NodeId,
    thumb: NodeId,
    find: NodeId,
    fq: NodeId,
    fn_: NodeId,
    sw: NodeId,
    status: NodeId,
    ro: NodeId,
    probe: NodeId,
    switcher: ListNodes,
    /// Rows currently shown (pool rows past this are `off`).
    shown: usize,
    size: (u32, u32),
    scale: f32,
    stats: Stats,
}

fn skeleton(theme: &Theme) -> String {
    let slots = "<span class=\"off\"></span>".repeat(SLOTS);
    let rows = format!("<div class=\"r off\">{slots}</div>").repeat(MAX_EDIT_ROWS);
    let row = "<div class=\"row off\"><div class=\"sec off\"></div><div class=\"main\">\
<span class=\"ico\"></span><span class=\"col\"><span class=\"t\"></span><span class=\"s off\"></span></span>\
<span class=\"bdg off\"></span><span class=\"hint off\"></span><span class=\"chev off\">&#8250;</span></div></div>";
    let sw_rows = row.repeat(SWITCHER_ROWS);
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><style>{css}</style></head><body>\
<div id=\"ed\"><div id=\"main\"><div id=\"rows\">{rows}</div><div id=\"ph\" class=\"off\"></div>\
<div id=\"thumb\" class=\"off\"></div>\
<div id=\"fb\" class=\"off\"><span id=\"fq\"></span><span id=\"fn\"></span></div>\
<div id=\"sw\" class=\"off\"><div id=\"v-list\">{sw_rows}</div></div>\
<span id=\"probe\">0000000000</span></div>\
<div id=\"foot\"><span id=\"status\"></span><span id=\"ro\" class=\"off\">read-only</span></div></div>\
</body></html>",
        css = edit_css::css(theme)
    )
}

impl EditDoc {
    /// `w` x `h` is the window in CSS px; `scale` the output scale factor.
    pub fn new(theme: &Theme, w: u32, h: u32, scale: f32) -> Result<Self> {
        let scheme = if theme.dark {
            ColorScheme::Dark
        } else {
            ColorScheme::Light
        };
        let opts = Options {
            color_scheme: scheme,
            viewport: Viewport::new(
                (w as f32 * scale) as u32,
                (h as f32 * scale) as u32,
                scale,
                scheme,
            ),
            lint: false,
            ..Options::default()
        };
        let mut doc = App::from_html(&skeleton(theme), opts)
            .build()
            .map_err(|e| anyhow!("editor document: {e}"))?;
        let dom = doc.dom();
        let q = |s: &str| {
            dom.query(s)
                .ok_or_else(|| anyhow!("editor document: missing {s}"))
        };
        let root = q("#rows")?;
        let mut rows = Vec::with_capacity(MAX_EDIT_ROWS);
        for r in dom.query_all_in(root, ".r") {
            let kids = dom.query_all_in(r, "span");
            let slots: [NodeId; SLOTS] = kids
                .try_into()
                .map_err(|_| anyhow!("editor document: row slots"))?;
            rows.push(RowNode {
                root: r,
                slots,
                drawn: None,
            });
        }
        if rows.len() != MAX_EDIT_ROWS {
            return Err(anyhow!("editor document: row pool"));
        }
        let me = Self {
            ed: q("#ed")?,
            ph: q("#ph")?,
            thumb: q("#thumb")?,
            find: q("#fb")?,
            fq: q("#fq")?,
            fn_: q("#fn")?,
            sw: q("#sw")?,
            status: q("#status")?,
            ro: q("#ro")?,
            probe: q("#probe")?,
            switcher: ListNodes::lookup(&dom)
                .ok_or_else(|| anyhow!("editor document: switcher pool"))?,
            rows,
            doc,
            theme: theme.clone(),
            shown: MAX_EDIT_ROWS,
            size: (0, 0),
            scale,
            stats: Stats::default(),
        };
        let mut me = me;
        me.resize(w, h, scale);
        me.apply(&Frame::default(), &Chrome::default());
        Ok(me)
    }

    /// The document the shell paints (resolved after [`apply`](Self::apply) and
    /// [`resize`](Self::resize)).
    pub fn document(&mut self) -> &mut InteractiveDocument {
        &mut self.doc
    }

    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    pub fn stats(&self) -> Stats {
        self.stats
    }

    /// Window size in CSS px and scale; the root element is sized explicitly (no `100%` chain).
    pub fn resize(&mut self, w: u32, h: u32, scale: f32) {
        if self.size == (w, h) && (self.scale - scale).abs() < 1e-6 {
            return;
        }
        self.size = (w, h);
        self.scale = scale;
        let (pw, ph) = ((w as f32 * scale) as u32, (h as f32 * scale) as u32);
        crate::shell::buffers::set_viewport(&mut self.doc, pw, ph, scale as f64);
        self.doc
            .dom()
            .set_attr(self.ed, "style", &format!("width:{w}px;height:{h}px"));
        self.doc.resolve(0.0);
    }

    /// Size of one display cell and one row in CSS px, measured from a probe span of ten `0`.
    /// Falls back to a 0.6 em guess before the first layout.
    pub fn cell_px(&mut self) -> (f32, f32) {
        let w = self
            .doc
            .dom()
            .base()
            .get_node(self.probe)
            .map_or(0.0, |n| n.final_layout().size.width);
        // Blitz lays out in CSS px (the viewport scale only applies at paint).
        let css = w / 10.0;
        (if css > 0.5 { css } else { 0.6 * 14.0 }, ROW_H)
    }

    /// Text area in display cells `(cols, rows)` for the current window: what to give
    /// `Editor::set_options`.
    pub fn text_area(&mut self) -> (usize, usize) {
        let (cw, rh) = self.cell_px();
        let w = self.size.0 as f32 - PAD_X - PAD_X - THUMB_W;
        let h = self.size.1 as f32 - PAD_Y - FOOT_H;
        (
            (w / cw).floor().max(1.0) as usize,
            ((h / rh).floor().max(1.0) as usize).min(MAX_EDIT_ROWS),
        )
    }

    /// Pointer position (CSS px, window coordinates) to `(visual row, display cell)`; `None`
    /// outside the text area.
    pub fn hit(&mut self, x: f32, y: f32) -> Option<(usize, usize)> {
        let (cw, rh) = self.cell_px();
        let (px, py) = (x - PAD_X, y - PAD_Y);
        if px < 0.0 || py < 0.0 || y >= self.size.1 as f32 - FOOT_H {
            return None;
        }
        Some(((py / rh) as usize, (px / cw) as usize))
    }

    /// Rectangle of display cell `cell` on visual row `row` as `(x, y, w, h)` in CSS px: the
    /// caret rectangle for the IME popup.
    pub fn cell_rect(&mut self, row: usize, cell: usize) -> (f32, f32, f32, f32) {
        let (cw, rh) = self.cell_px();
        (PAD_X + cell as f32 * cw, PAD_Y + row as f32 * rh, cw, rh)
    }

    /// Patch the document: rows that differ from what is drawn, find bar, status, thumb,
    /// switcher; one `resolve`.
    pub fn apply(&mut self, frame: &Frame, chrome: &Chrome) {
        self.stats.applies += 1;
        let n = frame.rows.len().min(MAX_EDIT_ROWS);
        let mut patched = 0;
        let mut dom = self.doc.dom();
        for (i, node) in self.rows.iter_mut().enumerate() {
            if i >= n {
                if node.drawn.take().is_some() || i < self.shown {
                    dom.set_attr(node.root, "class", "r off");
                    patched += 1;
                }
                continue;
            }
            let row = &frame.rows[i];
            let want = Drawn {
                line: line_class(row.kind),
                pieces: pieces(row),
            };
            if node.drawn.as_ref() == Some(&want) {
                continue;
            }
            patched += 1;
            let class = if want.line.is_empty() {
                "r".to_string()
            } else {
                format!("r {}", want.line)
            };
            dom.set_attr(node.root, "class", &class);
            for (s, slot) in node.slots.iter().enumerate() {
                match want.pieces.get(s) {
                    Some((k, t)) => {
                        dom.set_attr(*slot, "class", kind_class(*k));
                        dom.set_text(*slot, t);
                    }
                    None => {
                        dom.set_attr(*slot, "class", "off");
                        dom.set_text(*slot, "");
                    }
                }
            }
            node.drawn = Some(want);
        }
        self.shown = n;
        self.stats.rows_patched += patched;

        let empty = frame
            .rows
            .iter()
            .all(|r| r.spans.iter().all(|s| s.1.is_empty()));
        let show_ph = empty && !chrome.placeholder.is_empty();
        dom.set_class(self.ph, "off", !show_ph);
        dom.set_text(self.ph, if show_ph { &chrome.placeholder } else { "" });

        let (top, total) = frame.scroll;
        if total > n && n > 0 {
            let pct = |v: usize| (v * 100 / total) as u32;
            let h = pct(n).max(3);
            let t = pct(top.min(total)).min(100 - h);
            dom.set_class(self.thumb, "off", false);
            dom.set_attr(self.thumb, "style", &format!("top:{t}%;height:{h}%;"));
        } else {
            dom.set_class(self.thumb, "off", true);
        }

        match &frame.find {
            Some(f) => {
                dom.set_class(self.find, "off", false);
                dom.set_text(self.fq, &f.query);
                dom.set_text(self.fn_, &counter(f));
            }
            None => dom.set_class(self.find, "off", true),
        }

        dom.set_text(self.status, &chrome.status);
        dom.set_class(self.ro, "off", !chrome.read_only);
        match &chrome.switcher {
            Some(s) => {
                dom.set_class(self.sw, "off", false);
                self.switcher.set(&mut dom, &s.rows, s.selected);
            }
            None => dom.set_class(self.sw, "off", true),
        }
        self.doc.resolve(0.0);
    }

    /// Read the DOM back. Slow path: tests and debugging.
    pub fn snapshot(&mut self) -> EditSnap {
        let dom = self.doc.dom();
        let off = |n: NodeId| dom.has_class(n, "off");
        let mut s = EditSnap {
            status: dom.text(self.status),
            read_only: !off(self.ro),
            placeholder: if off(self.ph) {
                String::new()
            } else {
                dom.text(self.ph)
            },
            theme: self.theme.clone(),
            ..EditSnap::default()
        };
        for node in &self.rows {
            if off(node.root) {
                continue;
            }
            let class = dom.attr(node.root, "class").unwrap_or_default();
            let mut row = EditRowSnap {
                kind: class_line(class.split_whitespace().nth(1).unwrap_or("")),
                ..EditRowSnap::default()
            };
            let mut len = 0;
            for slot in node.slots {
                let c = dom.attr(slot, "class").unwrap_or_default();
                match class_kind(&c) {
                    Some(Kind::Caret) => row.caret = Some(len),
                    Some(Kind::Span(k)) => {
                        let t = dom.text(slot);
                        len += t.len();
                        match row.spans.last_mut() {
                            Some((lk, lt)) if *lk == k => lt.push_str(&t),
                            _ => row.spans.push((k, t)),
                        }
                    }
                    None => {}
                }
            }
            s.rows.push(row);
        }
        if !off(self.find) {
            s.find = Some(FindSnap {
                query: dom.text(self.fq),
                counter: dom.text(self.fn_),
            });
        }
        if !off(self.thumb) {
            let style = dom.attr(self.thumb, "style").unwrap_or_default();
            let num = |key: &str| {
                style
                    .split(key)
                    .nth(1)
                    .and_then(|r| r.split('%').next())
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0)
            };
            s.thumb = Some((num("top:"), num("height:")));
        }
        if !off(self.sw) {
            let list = dom.query("#v-list").expect("switcher list");
            let mut sn = SwitcherSnap::default();
            for n in dom.query_all_in(list, ".row") {
                if dom.has_class(n, "off") {
                    continue;
                }
                sn.titles.push(
                    dom.query_in(n, ".t")
                        .map(|t| dom.text(t))
                        .unwrap_or_default(),
                );
                if dom.has_class(n, "sel") {
                    sn.selected = Some(sn.titles.len() - 1);
                }
            }
            s.switcher = Some(sn);
        }
        s
    }
}

fn counter(f: &FindBar) -> String {
    match f.current {
        Some(i) => format!("{}/{}", i + 1, f.count),
        None if f.count == 0 && !f.query.is_empty() => "no match".into(),
        None => f.count.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::buffers::Painter;

    fn doc() -> EditDoc {
        EditDoc::new(&Theme::dark(), 760, 520, 1.0).expect("document builds")
    }

    fn row(spans: &[(SpanKind, &str)], caret: Option<usize>) -> FrameRow {
        FrameRow {
            spans: spans.iter().map(|(k, t)| (*k, t.to_string())).collect(),
            caret,
            ..FrameRow::default()
        }
    }

    fn text(s: &str) -> FrameRow {
        row(&[(SpanKind::Text, s)], None)
    }

    fn frame(rows: Vec<FrameRow>) -> Frame {
        Frame {
            rows,
            ..Frame::default()
        }
    }

    fn snap(d: &mut EditDoc, f: &Frame) -> EditSnap {
        d.apply(f, &Chrome::default());
        d.snapshot()
    }

    #[test]
    fn edit_doc_rows_text_and_kinds() {
        let mut d = doc();
        let mut h = text("# Title");
        h.kind = LineKind::H1;
        let mut c = text("let x = 1;");
        c.kind = LineKind::Code;
        let s = snap(&mut d, &frame(vec![h, text("plain"), c, text("")]));
        let got: Vec<_> = s.rows.iter().map(|r| (r.kind, r.text())).collect();
        assert_eq!(
            got,
            vec![
                (LineKind::H1, "# Title".to_string()),
                (LineKind::Plain, "plain".to_string()),
                (LineKind::Code, "let x = 1;".to_string()),
                (LineKind::Plain, String::new()),
            ]
        );
        assert_eq!(s.rows.len(), 4, "pool rows past the frame are hidden");
    }

    #[test]
    fn edit_doc_every_line_kind_round_trips() {
        let kinds = [
            LineKind::Plain,
            LineKind::H1,
            LineKind::H2,
            LineKind::H3,
            LineKind::List,
            LineKind::Quote,
            LineKind::Fence,
            LineKind::Code,
        ];
        let rows = kinds
            .iter()
            .map(|k| FrameRow {
                kind: *k,
                ..text("x")
            })
            .collect();
        let s = snap(&mut doc(), &frame(rows));
        let got: Vec<_> = s.rows.iter().map(|r| r.kind).collect();
        assert_eq!(got, kinds);
    }

    #[test]
    fn edit_doc_caret_position_table() {
        // (spans, caret offset) -> (drawn spans, drawn caret)
        let t = SpanKind::Text;
        type Case<'a> = (Vec<(SpanKind, &'a str)>, Option<usize>);
        let cases: Vec<Case> = vec![
            (vec![(t, "hello")], Some(0)),
            (vec![(t, "hello")], Some(2)),
            (vec![(t, "hello")], Some(5)),
            (vec![(t, "héllo")], Some(3)),
            (vec![], Some(0)),
            (vec![(t, "ab"), (SpanKind::Selection, "cd")], Some(2)),
            (vec![(t, "ab"), (SpanKind::Selection, "cd")], Some(3)),
            (vec![(t, "a"), (SpanKind::Preedit, "ni"), (t, "b")], Some(2)),
            (vec![(t, "abc")], None),
        ];
        for (spans, caret) in cases {
            let want: Vec<_> = spans.iter().map(|(k, s)| (*k, s.to_string())).collect();
            let s = snap(&mut doc(), &frame(vec![row(&spans, caret)]));
            let r = &s.rows[0];
            assert_eq!(r.spans, want, "{spans:?} {caret:?}");
            assert_eq!(r.caret, caret, "{spans:?} {caret:?}");
        }
    }

    #[test]
    fn edit_doc_selection_and_match_spans() {
        let spans = [
            (SpanKind::Text, "a "),
            (SpanKind::Selection, "sel"),
            (SpanKind::Text, " b "),
            (SpanKind::Match, "hit"),
            (SpanKind::Text, " "),
            (SpanKind::MatchCurrent, "cur"),
        ];
        let s = snap(&mut doc(), &frame(vec![row(&spans, None)]));
        let want: Vec<_> = spans.iter().map(|(k, t)| (*k, t.to_string())).collect();
        assert_eq!(s.rows[0].spans, want);
        assert_eq!(s.rows[0].caret, None);
    }

    #[test]
    fn edit_doc_merges_equal_adjacent_spans_and_overflow_keeps_text() {
        let t = SpanKind::Text;
        let s = snap(
            &mut doc(),
            &frame(vec![row(&[(t, "ab"), (t, ""), (t, "cd")], None)]),
        );
        assert_eq!(s.rows[0].spans, vec![(t, "abcd".to_string())]);
        // more pieces than slots: text and caret survive, the pieces merge
        let many: Vec<(SpanKind, &str)> = (0..12)
            .map(|i| {
                if i % 2 == 0 {
                    (SpanKind::Text, "x")
                } else {
                    (SpanKind::Match, "y")
                }
            })
            .collect();
        let s = snap(&mut doc(), &frame(vec![row(&many, Some(3))]));
        assert_eq!(s.rows[0].text(), "xyxyxyxyxyxy");
        assert_eq!(s.rows[0].caret, Some(3));
        assert!(s.rows[0].spans.len() < SLOTS);
    }

    #[test]
    fn edit_doc_find_bar() {
        let mut d = doc();
        let mut f = frame(vec![text("abc")]);
        assert_eq!(snap(&mut d, &f).find, None);
        let bar = |query: &str, count, current| FindBar {
            query: query.into(),
            count,
            current,
        };
        let cases = [
            (bar("ab", 12, Some(2)), "ab", "3/12"),
            (bar("zz", 0, None), "zz", "no match"),
            (bar("", 0, None), "", "0"),
            (bar("a", 4, None), "a", "4"),
        ];
        for (b, q, c) in cases {
            f.find = Some(b);
            let s = snap(&mut d, &f);
            assert_eq!(
                s.find,
                Some(FindSnap {
                    query: q.into(),
                    counter: c.into()
                })
            );
        }
        f.find = None;
        assert_eq!(snap(&mut d, &f).find, None, "closing hides the bar");
    }

    #[test]
    fn edit_doc_status_read_only_placeholder() {
        let mut d = doc();
        let ch = Chrome {
            status: "saved here".into(),
            read_only: true,
            placeholder: "type…".into(),
            switcher: None,
        };
        d.apply(&frame(vec![text("")]), &ch);
        let s = d.snapshot();
        assert_eq!(s.status, "saved here");
        assert!(s.read_only);
        assert_eq!(s.placeholder, "type…", "empty text shows the placeholder");
        d.apply(&frame(vec![text("x")]), &Chrome::default());
        let s = d.snapshot();
        assert_eq!((s.status.as_str(), s.read_only), ("", false));
        assert_eq!(s.placeholder, "", "text hides the placeholder");
    }

    #[test]
    fn edit_doc_scroll_thumb() {
        let mut d = doc();
        let mut f = frame((0..10).map(|_| text("x")).collect());
        f.scroll = (0, 10);
        assert_eq!(snap(&mut d, &f).thumb, None, "everything fits: no thumb");
        f.scroll = (50, 100);
        assert_eq!(snap(&mut d, &f).thumb, Some((50, 10)));
        f.scroll = (99, 100);
        assert_eq!(
            snap(&mut d, &f).thumb,
            Some((90, 10)),
            "thumb stays in the track"
        );
        f.scroll = (0, 10_000);
        assert_eq!(
            snap(&mut d, &f).thumb,
            Some((0, 3)),
            "thumb never thinner than 3%"
        );
    }

    #[test]
    fn edit_doc_switcher_overlay() {
        let mut d = doc();
        let rows = ["one", "two", "three"].map(|t| Row {
            title: t.into(),
            ..Row::default()
        });
        let ch = Chrome {
            switcher: Some(Switcher {
                rows: rows.to_vec(),
                selected: Some(1),
            }),
            ..Chrome::default()
        };
        d.apply(&frame(vec![text("abc")]), &ch);
        let s = d.snapshot();
        assert_eq!(
            s.switcher,
            Some(SwitcherSnap {
                titles: vec!["one".into(), "two".into(), "three".into()],
                selected: Some(1)
            })
        );
        assert_eq!(s.rows[0].text(), "abc", "text stays under the overlay");
        d.apply(&frame(vec![text("abc")]), &Chrome::default());
        assert_eq!(d.snapshot().switcher, None);
    }

    #[test]
    fn edit_doc_patches_changed_rows_only() {
        let mut d = doc();
        let mut f = frame((0..30).map(|i| text(&format!("line {i}"))).collect());
        let before = d.stats();
        d.apply(&f, &Chrome::default());
        assert_eq!(d.stats().rows_patched - before.rows_patched, 30);
        // identical frame: no row write
        let n = d.stats().rows_patched;
        d.apply(&f, &Chrome::default());
        assert_eq!(d.stats().rows_patched, n);
        // one typed row
        f.rows[7] = text("line 7!");
        d.apply(&f, &Chrome::default());
        assert_eq!(d.stats().rows_patched, n + 1);
        // caret moves from row 7 to row 8: two rows
        f.rows[7].caret = Some(2);
        d.apply(&f, &Chrome::default());
        let n = d.stats().rows_patched;
        f.rows[7].caret = None;
        f.rows[8].caret = Some(1);
        d.apply(&f, &Chrome::default());
        assert_eq!(d.stats().rows_patched, n + 2);
        // shrinking hides exactly the rows that were shown
        let n = d.stats().rows_patched;
        f.rows.truncate(20);
        d.apply(&f, &Chrome::default());
        assert_eq!(d.stats().rows_patched, n + 10);
        assert_eq!(d.snapshot().rows.len(), 20);
        // frames larger than the pool are cut
        let big = frame((0..MAX_EDIT_ROWS + 30).map(|_| text("x")).collect());
        assert_eq!(snap(&mut d, &big).rows.len(), MAX_EDIT_ROWS);
    }

    #[test]
    fn edit_doc_cell_px_is_scale_independent() {
        let mut a = doc();
        let (w1, h1) = a.cell_px();
        let mut b = EditDoc::new(&Theme::dark(), 760, 520, 2.0).unwrap();
        let (w2, h2) = b.cell_px();
        assert!(w1 > 4.0 && w1 < 14.0, "cell width {w1}");
        assert!((w1 - w2).abs() < 0.3, "{w1} vs {w2}");
        assert_eq!((h1, h2), (ROW_H, ROW_H));
        let (cols, rows) = a.text_area();
        assert!(cols > 60 && cols < 140, "cols {cols}");
        assert_eq!(rows, ((520.0 - PAD_Y - FOOT_H) / ROW_H) as usize);
    }

    #[test]
    fn edit_doc_hit_and_cell_rect() {
        let mut d = doc();
        let (cw, rh) = d.cell_px();
        assert_eq!(d.hit(PAD_X + cw * 3.5, PAD_Y + rh * 2.5), Some((2, 3)));
        assert_eq!(d.hit(1.0, 1.0), None, "left of the text");
        assert_eq!(d.hit(100.0, 515.0), None, "status line");
        let (x, y, w, h) = d.cell_rect(2, 3);
        assert_eq!((x, y, h), (PAD_X + 3.0 * cw, PAD_Y + 2.0 * rh, rh));
        assert!((w - cw).abs() < 1e-3);
    }

    fn corner(theme: &Theme) -> [u8; 4] {
        let mut d = EditDoc::new(theme, 200, 120, 1.0).unwrap();
        d.apply(&frame(vec![text("x")]), &Chrome::default());
        let mut p = Painter::default();
        let rgba = p.paint(d.document(), 200, 120, 1.0);
        let at = (60 * 200 + 150) * 4; // empty area, no text
        [rgba[at], rgba[at + 1], rgba[at + 2], rgba[at + 3]]
    }

    #[test]
    fn edit_doc_closed_find_bar_and_switcher_paint_nothing() {
        let mut d = EditDoc::new(&Theme::dark(), 400, 200, 1.0).unwrap();
        let mut f = frame(vec![text("x")]);
        f.find = Some(FindBar {
            query: "q".into(),
            count: 1,
            current: Some(0),
        });
        d.apply(&f, &Chrome::default());
        let mut p = Painter::default();
        let at = |rgba: &[u8]| {
            let i = (16 * 400 + 340) * 4; // inside the find bar
            [rgba[i], rgba[i + 1], rgba[i + 2]]
        };
        let open = at(p.paint(d.document(), 400, 200, 1.0));
        f.find = None;
        d.apply(&f, &Chrome::default());
        let closed = at(p.paint(d.document(), 400, 200, 1.0));
        let bg = Theme::dark().color("bg").unwrap();
        assert_eq!(closed, bg[..3], "closed bar leaves the background");
        assert_ne!(open, closed, "open bar is painted");
    }

    #[test]
    fn edit_doc_light_and_dark_paint() {
        let dark = corner(&Theme::dark());
        let light = corner(&Theme::light());
        assert_eq!(Some(dark), Theme::dark().color("bg"), "dark --bg");
        assert_eq!(Some(light), Theme::light().color("bg"), "light --bg");
        let (mid, _) = Theme::from_setting(
            Some(&palette_core::theme::ThemeSetting::Name("midnight".into())),
            || None,
        );
        assert_eq!(Some(corner(&mid)), mid.color("bg"), "named theme --bg");
    }
}
