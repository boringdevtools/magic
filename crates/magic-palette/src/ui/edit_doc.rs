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

use super::edit_css::{self, FOOT_H, MAX_COLS, PAD_X, PAD_Y, ROW_H, ROW_LEAD, THUMB_W};
use super::list::ListNodes;
use super::theme::Theme;

/// Row nodes in the pool; frames with more rows are cut.
pub const MAX_EDIT_ROWS: usize = 120;
/// Child slots per row: text pieces plus the caret.
const SLOTS: usize = 7;
/// The same for code, where every token is a piece.
pub const CODE_SLOTS: usize = 40;
/// Footer hints there is room for.
const HINTS: usize = 4;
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
    /// Footer title (the view's title).
    pub title: String,
    /// Edited since the last save: `●` instead of `Saved`.
    pub unsaved: bool,
    /// Caret position, 1-based; `line == 0` = unknown (no position shown).
    pub line: usize,
    pub col: usize,
    pub words: usize,
    /// Footer position text instead of the one made from the three above.
    pub place: Option<String>,
    /// Footer hints as `(label, keycap)`; empty = the built-in view's.
    pub hints: Vec<(String, String)>,
    /// The bar at the top asks for something; the find bar is hidden meanwhile.
    pub prompt: Option<PromptBar>,
    /// Second line of the find bar: the replacement, and whether it has the caret.
    pub replace: Option<(String, bool)>,
}

/// `Go to line  12▏  of 340`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PromptBar {
    pub label: String,
    /// The typed text; `None` = a question answered with keys.
    pub input: Option<String>,
    pub note: String,
}

/// Token colours of one drawn row: byte ranges of its text and their CSS class.
pub type RowToks = Vec<(std::ops::Range<usize>, &'static str)>;

/// Where the text stands in the window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Shape {
    /// The whole width, with line numbers of this many digits; `None` = a centred column.
    pub numbers: Option<usize>,
}

/// Footer text `Ln 3, Col 14 · 124 words`; empty while the position is unknown.
pub fn position_text(line: usize, col: usize, words: usize) -> String {
    if line == 0 {
        return String::new();
    }
    let w = if words == 1 { "word" } else { "words" };
    format!("Ln {line}, Col {col} · {words} {w}")
}

/// Length in bytes of the leading markup of a line (`## `, `- `, `1. `, `> `), 0 for none.
fn marker_len(kind: LineKind, t: &str) -> usize {
    let b = t.as_bytes();
    match kind {
        LineKind::H1 | LineKind::H2 | LineKind::H3 => {
            let n = b.iter().take_while(|c| **c == b'#').count();
            n + usize::from(b.get(n) == Some(&b' '))
        }
        LineKind::Quote => {
            let n = b.iter().take_while(|c| **c == b'>' || **c == b' ').count();
            if n > 0 && b[0] == b'>' { n } else { 0 }
        }
        LineKind::List => {
            let ind = b.iter().take_while(|c| **c == b' ' || **c == b'\t').count();
            let rest = &b[ind..];
            let digits = rest.iter().take_while(|c| c.is_ascii_digit()).count();
            let m = if digits > 0 && matches!(rest.get(digits), Some(b'.' | b')')) {
                digits + 1
            } else if matches!(rest.first(), Some(b'-' | b'*' | b'+')) && rest.get(1) == Some(&b' ')
            {
                1
            } else {
                return 0;
            };
            ind + m + usize::from(rest.get(m) == Some(&b' '))
        }
        _ => 0,
    }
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
    /// Leading markdown markup, drawn `--dim` (reads back as text).
    Marker,
    Caret,
}

type Piece = (Kind, &'static str, String);

fn kind_class(k: Kind) -> &'static str {
    match k {
        Kind::Span(SpanKind::Text) => "t",
        Kind::Span(SpanKind::Selection) => "s",
        Kind::Span(SpanKind::Match) => "m",
        Kind::Span(SpanKind::MatchCurrent) => "mc",
        Kind::Span(SpanKind::Preedit) => "p",
        Kind::Marker => "k",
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
        "k" => Kind::Marker,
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

/// A frame row as drawn: adjacent equal pieces merged, the caret inserted at its byte offset, at
/// most `slots` pieces (extra non-caret neighbours are merged, the later kind wins).
fn pieces(row: &FrameRow, toks: &RowToks, slots: usize) -> Vec<Piece> {
    let mut src: Vec<(Kind, &'static str, &str)> = Vec::with_capacity(row.spans.len() + 1);
    let mut from = 0usize;
    for (i, (kind, text)) in row.spans.iter().enumerate() {
        let n = if i == 0 && *kind == SpanKind::Text && toks.is_empty() {
            marker_len(row.kind, text)
        } else {
            0
        };
        if n > 0 {
            src.push((Kind::Marker, "", &text[..n]));
        }
        let end = from + text.len();
        let mut at = from + n;
        for (r, class) in toks.iter().filter(|(r, _)| r.end > from && r.start < end) {
            let (a, b) = (r.start.max(at), r.end.min(end));
            if a >= b || !text.is_char_boundary(a - from) || !text.is_char_boundary(b - from) {
                continue;
            }
            src.push((Kind::Span(*kind), "", &text[at - from..a - from]));
            src.push((Kind::Span(*kind), class, &text[a - from..b - from]));
            at = b;
        }
        src.push((Kind::Span(*kind), "", &text[at - from..]));
        from = end;
    }
    let mut out: Vec<Piece> = Vec::new();
    let mut at = 0usize;
    let mut caret = row.caret;
    for (kind, tok, text) in src {
        let mut rest = text;
        while let Some(c) = caret.filter(|c| *c >= at && *c < at + rest.len()) {
            let mut i = c - at;
            while !rest.is_char_boundary(i) {
                i -= 1;
            }
            push(&mut out, kind, tok, &rest[..i]);
            out.push((Kind::Caret, "", String::new()));
            caret = None;
            at += i;
            rest = &rest[i..];
        }
        push(&mut out, kind, tok, rest);
        at += rest.len();
    }
    if caret.is_some() {
        out.push((Kind::Caret, "", String::new()));
    }
    while out.len() > slots {
        let Some(i) = (0..out.len() - 1)
            .rev()
            .find(|i| out[*i].0 != Kind::Caret && out[*i + 1].0 != Kind::Caret)
        else {
            out.truncate(slots);
            break;
        };
        let (kind, tok, text) = out.remove(i + 1);
        out[i].2.push_str(&text);
        (out[i].0, out[i].1) = (kind, tok);
    }
    out
}

fn push(out: &mut Vec<Piece>, kind: Kind, tok: &'static str, text: &str) {
    if text.is_empty() {
        return;
    }
    match out.last_mut() {
        Some((k, c, t)) if *k == kind && *c == tok => t.push_str(text),
        _ => out.push((kind, tok, text.to_string())),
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
    slots: Vec<NodeId>,
    /// Its line number.
    num: NodeId,
    num_text: String,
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
    /// Prompt bar as `(label, input, note)`.
    pub prompt: Option<(String, String, String)>,
    /// Line numbers drawn, top to bottom.
    pub numbers: Vec<String>,
    pub theme: Theme,
    /// Footer: title, save state (`●`, `Saved`, empty when read-only), position text and hints
    /// as `(label, keycap)`.
    pub title: String,
    pub save: String,
    pub pos: String,
    pub hints: Vec<(String, String)>,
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
    /// The replacement field, when open.
    pub replace: Option<String>,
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
    rows_root: NodeId,
    ph: NodeId,
    thumb: NodeId,
    find: NodeId,
    fq: NodeId,
    fn_: NodeId,
    rb: NodeId,
    rq: NodeId,
    pb: NodeId,
    pl: NodeId,
    pq: NodeId,
    pn: NodeId,
    nums: NodeId,
    hints: Vec<(NodeId, NodeId)>,
    sw: NodeId,
    status: NodeId,
    title: NodeId,
    sv: NodeId,
    pos: NodeId,
    ro: NodeId,
    probe: NodeId,
    switcher: ListNodes,
    /// Rows currently shown (pool rows past this are `off`).
    shown: usize,
    size: (u32, u32),
    scale: f32,
    shape: Shape,
    stats: Stats,
}

fn skeleton(theme: &Theme, slots: usize) -> String {
    let slots = "<span class=\"off\"></span>".repeat(slots);
    let rows = format!("<div class=\"r off\">{slots}</div>").repeat(MAX_EDIT_ROWS);
    let nums = "<div class=\"g\"></div>".repeat(MAX_EDIT_ROWS);
    let hints = "<span class=\"hn\"></span><span class=\"kc\"></span>".repeat(HINTS);
    let sw_rows = super::rows::ROW_HTML.repeat(SWITCHER_ROWS);
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><style>{css}</style></head><body>\
<div id=\"ed\"><div id=\"main\"><div id=\"nums\" class=\"off\">{nums}</div>\
<div id=\"rows\">{rows}</div><div id=\"ph\" class=\"off\"></div>\
<div id=\"thumb\" class=\"off\"></div>\
<div id=\"fb\" class=\"off\"><div class=\"fl\"><span id=\"fq\"></span><span id=\"fn\"></span></div>\
<div id=\"rb\" class=\"fl off\"><span id=\"rq\"></span></div></div>\
<div id=\"pb\" class=\"off\"><span id=\"pl\"></span><span id=\"pq\"></span><span id=\"pn\"></span></div>\
<div id=\"sw\" class=\"off\"><div id=\"v-list\">{sw_rows}</div></div>\
<span id=\"probe\">0000000000</span></div>\
<div id=\"foot\"><div id=\"fl\"><span id=\"title\"></span><span id=\"sv\"></span>\
<span id=\"ro\" class=\"off\">read-only</span><span id=\"status\"></span></div>\
<div id=\"fr\"><span id=\"pos\"></span>{hints}</div></div></div>\
</body></html>",
        css = edit_css::css(theme)
    )
}

impl EditDoc {
    /// `w` x `h` is the window in CSS px; `scale` the output scale factor.
    pub fn new(theme: &Theme, w: u32, h: u32, scale: f32) -> Result<Self> {
        Self::with_slots(theme, w, h, scale, SLOTS)
    }

    /// `slots` = pieces a row can be drawn in ([`CODE_SLOTS`] for token colours).
    pub fn with_slots(theme: &Theme, w: u32, h: u32, scale: f32, slots: usize) -> Result<Self> {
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
        let mut doc = App::from_html(&skeleton(theme, slots), opts)
            .build()
            .map_err(|e| anyhow!("editor document: {e}"))?;
        let dom = doc.dom();
        let q = |s: &str| {
            dom.query(s)
                .ok_or_else(|| anyhow!("editor document: missing {s}"))
        };
        let root = q("#rows")?;
        let mut rows = Vec::with_capacity(MAX_EDIT_ROWS);
        let nums = q("#nums")?;
        let num_nodes = dom.element_children(nums);
        for (r, num) in dom.element_children(root).into_iter().zip(num_nodes) {
            rows.push(RowNode {
                root: r,
                slots: dom.element_children(r),
                num,
                num_text: String::new(),
                drawn: None,
            });
        }
        let foot = q("#fr")?;
        let hints = dom
            .query_all_in(foot, ".hn")
            .into_iter()
            .zip(dom.query_all_in(foot, ".kc"))
            .collect();
        if rows.len() != MAX_EDIT_ROWS {
            return Err(anyhow!("editor document: row pool"));
        }
        let me = Self {
            ed: q("#ed")?,
            rows_root: root,
            ph: q("#ph")?,
            thumb: q("#thumb")?,
            find: q("#fb")?,
            fq: q("#fq")?,
            fn_: q("#fn")?,
            rb: q("#rb")?,
            rq: q("#rq")?,
            pb: q("#pb")?,
            pl: q("#pl")?,
            pq: q("#pq")?,
            pn: q("#pn")?,
            nums,
            hints,
            sw: q("#sw")?,
            status: q("#status")?,
            title: q("#title")?,
            sv: q("#sv")?,
            pos: q("#pos")?,
            ro: q("#ro")?,
            probe: q("#probe")?,
            switcher: ListNodes::lookup(&dom, theme.metrics())
                .ok_or_else(|| anyhow!("editor document: switcher pool"))?,
            rows,
            doc,
            theme: theme.clone(),
            shown: MAX_EDIT_ROWS,
            size: (0, 0),
            scale,
            shape: Shape::default(),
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
        self.layout();
    }

    /// Centred column or full width with line numbers; `true` if that changed (the text area did).
    pub fn set_shape(&mut self, shape: Shape) -> bool {
        if self.shape == shape {
            return false;
        }
        self.shape = shape;
        self.layout();
        true
    }

    /// Left edge of the text column in CSS px: after the line numbers, or `PAD_X`, moved right to
    /// centre a column capped at `MAX_COLS` cells when the window is wider.
    pub fn text_left(&mut self) -> f32 {
        let cw = self.cell_px().0;
        if let Some(digits) = self.shape.numbers {
            return (PAD_X + (digits as f32 + 2.0) * cw).floor();
        }
        let avail = self.size.0 as f32 - PAD_X - PAD_X - THUMB_W;
        let col = MAX_COLS as f32 * cw;
        PAD_X + ((avail - col) / 2.0).max(0.0).floor()
    }

    /// Place `#rows` and the placeholder on the text column (after the cell width is known).
    fn layout(&mut self) {
        let (cw, _) = self.cell_px();
        let left = self.text_left();
        let avail = self.size.0 as f32 - left - PAD_X - THUMB_W;
        let width = match self.shape.numbers {
            Some(_) => avail.max(cw),
            None => (MAX_COLS as f32 * cw).min(avail.max(cw)),
        };
        let numbers = self.shape.numbers;
        let mut dom = self.doc.dom();
        dom.set_attr(
            self.rows_root,
            "style",
            &format!(
                "left:{}px;right:auto;width:{}px",
                left - ROW_LEAD,
                width + ROW_LEAD
            ),
        );
        dom.set_class(self.nums, "off", numbers.is_none());
        if let Some(digits) = numbers {
            let w = (digits as f32 * cw).ceil();
            dom.set_attr(self.nums, "style", &format!("left:{PAD_X}px;width:{w}px"));
        }
        dom.set_attr(self.ph, "style", &format!("left:{left}px"));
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
        let (left, max) = match self.shape.numbers {
            Some(_) => (self.text_left(), usize::MAX),
            None => (PAD_X, MAX_COLS),
        };
        let w = self.size.0 as f32 - left - PAD_X - THUMB_W;
        let h = self.size.1 as f32 - PAD_Y - FOOT_H;
        (
            ((w / cw).floor().max(1.0) as usize).min(max),
            ((h / rh).floor().max(1.0) as usize).min(MAX_EDIT_ROWS),
        )
    }

    /// Pointer position (CSS px, window coordinates) to `(visual row, display cell)`; `None`
    /// outside the text area.
    pub fn hit(&mut self, x: f32, y: f32) -> Option<(usize, usize)> {
        let (cw, rh) = self.cell_px();
        let (px, py) = (x - self.text_left(), y - PAD_Y);
        if px < 0.0 || py < 0.0 || y >= self.size.1 as f32 - FOOT_H {
            return None;
        }
        Some(((py / rh) as usize, (px / cw) as usize))
    }

    /// Rectangle of display cell `cell` on visual row `row` as `(x, y, w, h)` in CSS px: the
    /// caret rectangle for the IME popup.
    pub fn cell_rect(&mut self, row: usize, cell: usize) -> (f32, f32, f32, f32) {
        let (cw, rh) = self.cell_px();
        (
            self.text_left() + cell as f32 * cw,
            PAD_Y + row as f32 * rh,
            cw,
            rh,
        )
    }

    /// Patch the document: rows that differ from what is drawn, find bar, status, thumb,
    /// switcher; one `resolve`.
    pub fn apply(&mut self, frame: &Frame, chrome: &Chrome) {
        self.apply_code(frame, chrome, &[]);
    }

    /// [`EditDoc::apply`] with token colours per row (rows past the slice have none).
    pub fn apply_code(&mut self, frame: &Frame, chrome: &Chrome, toks: &[RowToks]) {
        let none = RowToks::new();
        let numbers = self.shape.numbers.is_some();
        self.stats.applies += 1;
        let n = frame.rows.len().min(MAX_EDIT_ROWS);
        let mut patched = 0;
        let mut dom = self.doc.dom();
        for (i, node) in self.rows.iter_mut().enumerate() {
            if i >= n {
                if node.drawn.take().is_some() || i < self.shown {
                    dom.set_attr(node.root, "class", "r off");
                    node.num_text.clear();
                    dom.set_text(node.num, "");
                    patched += 1;
                }
                continue;
            }
            let row = &frame.rows[i];
            if numbers {
                let n = match row.continued {
                    true => String::new(),
                    false => (row.line + 1).to_string(),
                };
                if node.num_text != n {
                    dom.set_text(node.num, &n);
                    node.num_text = n;
                }
            }
            let want = Drawn {
                line: line_class(row.kind),
                pieces: pieces(row, toks.get(i).unwrap_or(&none), node.slots.len()),
            };
            if node.drawn.as_ref() == Some(&want) {
                continue;
            }
            patched += 1;
            let cur = want.pieces.iter().any(|p| p.0 == Kind::Caret);
            let mut class = String::from("r");
            if !want.line.is_empty() {
                class.push(' ');
                class.push_str(want.line);
            }
            if cur {
                class.push_str(" cur");
            }
            dom.set_attr(node.root, "class", &class);
            for (s, slot) in node.slots.iter().enumerate() {
                match want.pieces.get(s) {
                    Some((k, "", t)) => {
                        dom.set_attr(*slot, "class", kind_class(*k));
                        dom.set_text(*slot, t);
                    }
                    Some((k, tok, t)) => {
                        dom.set_attr(*slot, "class", &format!("{} {tok}", kind_class(*k)));
                        dom.set_text(*slot, t);
                    }
                    // Slots past the last drawn piece are hidden already.
                    None if node.drawn.as_ref().is_some_and(|d| s >= d.pieces.len()) => break,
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

        dom.set_class(self.pb, "off", chrome.prompt.is_none());
        dom.set_class(self.sw, "low", chrome.prompt.is_some());
        if let Some(p) = &chrome.prompt {
            dom.set_text(self.pl, &p.label);
            dom.set_class(self.pq, "off", p.input.is_none());
            dom.set_text(self.pq, p.input.as_deref().unwrap_or_default());
            dom.set_text(self.pn, &p.note);
        }
        let find = frame.find.as_ref().filter(|_| chrome.prompt.is_none());
        dom.set_class(self.rb, "off", chrome.replace.is_none());
        if let Some((text, focused)) = &chrome.replace {
            dom.set_text(self.rq, text);
            dom.set_class(self.rq, "on", *focused);
        }
        let in_replace = chrome.replace.as_ref().is_some_and(|r| r.1);
        dom.set_class(self.fq, "on", !in_replace);
        match find {
            Some(f) => {
                dom.set_class(self.find, "off", false);
                dom.set_text(self.fq, &f.query);
                dom.set_text(self.fn_, &counter(f));
            }
            None => dom.set_class(self.find, "off", true),
        }

        dom.set_text(self.status, &chrome.status);
        dom.set_text(self.title, &chrome.title);
        dom.set_text(
            self.pos,
            &chrome
                .place
                .clone()
                .unwrap_or_else(|| position_text(chrome.line, chrome.col, chrome.words)),
        );
        let own = [("Find", "Ctrl F"), ("$EDITOR", "Ctrl E")];
        for (i, (label, cap)) in self.hints.iter().enumerate() {
            let hint = match chrome.hints.is_empty() {
                true => own.get(i).copied(),
                false => chrome.hints.get(i).map(|h| (h.0.as_str(), h.1.as_str())),
            };
            let (l, c) = hint.unwrap_or_default();
            dom.set_class(*label, "off", hint.is_none());
            dom.set_class(*cap, "off", hint.is_none());
            dom.set_text(*label, l);
            dom.set_text(*cap, c);
        }
        dom.set_class(self.ro, "off", !chrome.read_only);
        dom.set_class(self.sv, "off", chrome.read_only);
        dom.set_class(self.sv, "dirty", chrome.unsaved);
        dom.set_text(self.sv, if chrome.unsaved { "●" } else { "Saved" });
        match &chrome.switcher {
            Some(s) => {
                dom.set_class(self.sw, "off", false);
                self.switcher
                    .set(&mut dom, &s.rows, s.selected, "", false, None);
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
            title: dom.text(self.title),
            save: if off(self.sv) {
                String::new()
            } else {
                dom.text(self.sv)
            },
            pos: dom.text(self.pos),
            hints: {
                let foot = dom.query("#fr").expect("footer hints");
                let hn = dom.query_all_in(foot, ".hn");
                let kc = dom.query_all_in(foot, ".kc");
                hn.iter()
                    .zip(kc.iter())
                    .filter(|(a, _)| !off(**a))
                    .map(|(a, b)| (dom.text(*a), dom.text(*b)))
                    .collect()
            },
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
            if !off(self.nums) {
                s.numbers.push(dom.text(node.num));
            }
            for &slot in &node.slots {
                let c = dom.attr(slot, "class").unwrap_or_default();
                match class_kind(c.split(' ').next().unwrap_or("")) {
                    Some(Kind::Caret) => row.caret = Some(len),
                    Some(k @ (Kind::Span(_) | Kind::Marker)) => {
                        let k = match k {
                            Kind::Span(k) => k,
                            _ => SpanKind::Text,
                        };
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
                replace: (!off(self.rb)).then(|| dom.text(self.rq)),
                query: dom.text(self.fq),
                counter: dom.text(self.fn_),
            });
        }
        if !off(self.pb) {
            s.prompt = Some((dom.text(self.pl), dom.text(self.pq), dom.text(self.pn)));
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
                if dom.query_in(n, ".main.sel").is_some() {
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
                    replace: None,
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
            ..Chrome::default()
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
        let left0 = d.text_left();
        assert_eq!(d.hit(left0 + cw * 3.5, PAD_Y + rh * 2.5), Some((2, 3)));
        assert_eq!(d.hit(1.0, 1.0), None, "left of the text");
        assert_eq!(d.hit(100.0, 515.0), None, "status line");
        let (x, y, w, h) = d.cell_rect(2, 3);
        assert_eq!((x, y, h), (d.text_left() + 3.0 * cw, PAD_Y + 2.0 * rh, rh));
        assert!((w - cw).abs() < 1e-3);
    }

    #[test]
    fn edit_doc_footer_text() {
        let mut d = doc();
        let f = frame(vec![text("x")]);
        let ch = Chrome {
            title: "Notes".into(),
            unsaved: true,
            line: 3,
            col: 14,
            words: 124,
            status: "saved here".into(),
            ..Chrome::default()
        };
        d.apply(&f, &ch);
        let s = d.snapshot();
        assert_eq!(s.title, "Notes");
        assert_eq!(s.save, "●");
        assert_eq!(s.pos, "Ln 3, Col 14 · 124 words");
        assert_eq!(s.status, "saved here");
        assert_eq!(
            s.hints,
            vec![
                ("Find".to_string(), "Ctrl F".to_string()),
                ("$EDITOR".to_string(), "Ctrl E".to_string())
            ]
        );
        d.apply(
            &f,
            &Chrome {
                unsaved: false,
                line: 1,
                col: 1,
                words: 1,
                ..ch.clone()
            },
        );
        let s = d.snapshot();
        assert_eq!(
            (s.save.as_str(), s.pos.as_str()),
            ("Saved", "Ln 1, Col 1 · 1 word")
        );
        assert!(!s.read_only);
        d.apply(
            &f,
            &Chrome {
                read_only: true,
                ..ch
            },
        );
        let s = d.snapshot();
        assert!(s.read_only);
        assert_eq!(s.save, "", "read-only replaces the save state");
        assert_eq!(snap(&mut d, &f).pos, "", "unknown position shows nothing");
    }

    #[test]
    fn edit_doc_marker_lens() {
        use LineKind::*;
        let cases = [
            (H1, "# T", 2),
            (H2, "## T", 3),
            (H3, "###", 3),
            (H1, "#nospace", 1),
            (List, "- a", 2),
            (List, "  * a", 4),
            (List, "12. a", 4),
            (List, "-x", 0),
            (Quote, "> q", 2),
            (Quote, "> > q", 4),
            (Plain, "# no", 0),
        ];
        for (k, t, n) in cases {
            assert_eq!(marker_len(k, t), n, "{k:?} {t:?}");
        }
    }

    #[test]
    fn edit_doc_marker_is_its_own_piece() {
        let mut r = text("## Title");
        r.kind = LineKind::H2;
        r.caret = Some(4);
        let p = pieces(&r, &RowToks::new(), SLOTS);
        let want: Vec<(Kind, &str)> = vec![
            (Kind::Marker, "## "),
            (Kind::Span(SpanKind::Text), "T"),
            (Kind::Caret, ""),
            (Kind::Span(SpanKind::Text), "itle"),
        ];
        let got: Vec<_> = p.iter().map(|(k, _, t)| (*k, t.as_str())).collect();
        assert_eq!(got, want);
        // reads back as one text span with the caret at the same byte offset
        let mut d = doc();
        let s = snap(&mut d, &frame(vec![r]));
        assert_eq!(
            s.rows[0].spans,
            vec![(SpanKind::Text, "## Title".to_string())]
        );
        assert_eq!(s.rows[0].caret, Some(4));
    }

    #[test]
    fn edit_doc_css_classes_for_markdown() {
        let css = edit_css::css(&Theme::dark());
        for want in [
            ".r .k{color:var(--dim)}",
            ".r.h1{color:var(--accent-t);font-weight:600}",
            ".r.h2{color:var(--fg);font-weight:600}",
            ".r.h3{color:var(--fg);font-weight:600}",
            ".r.q{color:var(--dim);border-left:2px solid var(--edge)",
            ".r.cd{color:var(--ok-t);background:var(--bg2)}",
            ".r.f{color:var(--dim)}",
            ".r.cur{background:var(--hov)}",
            "#title{color:var(--accent-t)",
        ] {
            assert!(css.contains(want), "{want}");
        }
        // flat (kaihuman): code in fg, accent stays for h1 and the title
        assert!(css.contains(".r.cd{color:var(--fg)}"));
        let card = edit_css::css(&Theme::named("dark").unwrap());
        assert!(!card.contains(".r.cd{color:var(--fg)}"));
        // a caret row gets `cur`, a quote row its class
        let mut q = text("> q");
        q.kind = LineKind::Quote;
        let mut d = doc();
        d.apply(
            &frame(vec![q, row(&[(SpanKind::Text, "x")], Some(0))]),
            &Chrome::default(),
        );
        let class = |d: &mut EditDoc, i: usize| {
            let n = d.rows[i].root;
            d.doc.dom().attr(n, "class").unwrap_or_default()
        };
        assert_eq!(class(&mut d, 0), "r q");
        assert_eq!(class(&mut d, 1), "r cur");
    }

    #[test]
    fn edit_doc_wide_window_centres_the_column() {
        let mut d = EditDoc::new(&Theme::dark(), 1600, 400, 1.0).unwrap();
        let (cw, _) = d.cell_px();
        assert_eq!(d.text_area().0, MAX_COLS);
        let left = d.text_left();
        assert!(left > PAD_X + 100.0, "left {left}");
        let (x, _, _, _) = d.cell_rect(0, 0);
        assert_eq!(x, left);
        assert_eq!(d.hit(left + cw * 2.5, PAD_Y + 1.0), Some((0, 2)));
        assert!(d.hit(left - 2.0, PAD_Y + 1.0).is_none());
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

    #[test]
    fn edit_doc_token_pieces() {
        let toks: RowToks = vec![(0..3, "tk"), (8..11, "tn")];
        let mut r = row(
            &[(SpanKind::Text, "let x = "), (SpanKind::Selection, "123;")],
            Some(1),
        );
        let got = |r: &FrameRow, slots| {
            pieces(r, &toks, slots)
                .into_iter()
                .map(|(k, c, t)| (kind_class(k), c, t))
                .collect::<Vec<_>>()
        };
        let p = |k: &'static str, c: &'static str, t: &str| (k, c, t.to_string());
        assert_eq!(
            got(&r, CODE_SLOTS),
            vec![
                p("t", "tk", "l"),
                p("c", "", ""),
                p("t", "tk", "et"),
                p("t", "", " x = "),
                p("s", "tn", "123"),
                p("s", "", ";"),
            ]
        );
        // Too many pieces for the row: the text survives.
        let all: String = got(&r, 3).into_iter().map(|x| x.2).collect();
        assert_eq!(all, "let x = 123;");
        // A range that ends inside a character is left out.
        r.spans = vec![(SpanKind::Text, "aé".into())];
        r.caret = None;
        assert_eq!(
            pieces(&r, &vec![(0..2, "tk")], 9),
            vec![(Kind::Span(SpanKind::Text), "", "aé".to_string())]
        );
    }

    #[test]
    fn edit_doc_line_numbers_shape_and_bars() {
        let mut d = EditDoc::with_slots(&Theme::dark(), 1400, 520, 1.0, CODE_SLOTS).unwrap();
        let (narrow, left) = (d.text_area().0, d.text_left());
        assert_eq!(narrow, MAX_COLS);
        assert!(d.set_shape(Shape { numbers: Some(3) }));
        assert!(!d.set_shape(Shape { numbers: Some(3) }));
        assert!(d.text_area().0 > narrow && d.text_left() < left);
        let mut wrapped = text("more");
        (wrapped.line, wrapped.continued) = (0, true);
        let mut second = text("b");
        second.line = 1;
        let f = Frame {
            find: Some(FindBar {
                query: "a".into(),
                ..FindBar::default()
            }),
            ..frame(vec![text("a"), wrapped, second])
        };
        let mut c = Chrome {
            replace: Some(("new".into(), true)),
            hints: vec![("Save".into(), "Ctrl S".into())],
            place: Some("Rust".into()),
            ..Chrome::default()
        };
        d.apply_code(&f, &c, &[vec![(0..1, "tk")]]);
        let s = d.snapshot();
        assert_eq!(s.numbers, ["1", "", "2"]);
        assert_eq!((s.rows[0].text().as_str(), s.pos.as_str()), ("a", "Rust"));
        assert_eq!(s.find.unwrap().replace.as_deref(), Some("new"));
        assert_eq!(s.hints, vec![("Save".to_string(), "Ctrl S".to_string())]);
        // A prompt takes the place of the find bar.
        c.prompt = Some(PromptBar {
            label: "Go to line".into(),
            input: Some("12".into()),
            note: "of 40".into(),
        });
        d.apply_code(&f, &c, &[]);
        let s = d.snapshot();
        assert_eq!(s.find, None);
        assert_eq!(
            s.prompt,
            Some(("Go to line".into(), "12".into(), "of 40".into()))
        );
        assert_eq!(s.rows[0].text(), "a");
    }
}
