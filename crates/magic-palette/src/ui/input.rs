//! The input bar's text: wrapped lines, the caret, the height the bar needs.
//!
//! Blitz lays the text out; the caret is a bar of its own, put where that layout has the cursor.
//! So the text is resolved first when it changed, and the caret after it.

use blitz_dom::{BaseDocument, NodeId};
use cascivo_blitz::Dom;
use palette_core::model::Input;
use parley::{Affinity, Cursor, Layout};

use super::theme::Metrics;

/// The bar grows up to this many lines, then the text scrolls.
pub const MAX_LINES: usize = 5;
const CARET_W: f32 = 2.0;

pub struct InputNodes {
    bar: NodeId,
    field: NodeId,
    txt: NodeId,
    pub pre: NodeId,
    pub pe: NodeId,
    pub post: NodeId,
    pub caret: NodeId,
    line_h: f32,
    bar_h: f32,
    /// What the last layout was made for: before the caret, preedit, after it, chip, lines at most.
    laid: Option<(String, String, String, String, usize)>,
    /// Lines the bar shows, and text lines scrolled away above them.
    shown: usize,
    scroll: usize,
}

/// The layout of the drawn text; `None` while it is empty.
fn layout(doc: &BaseDocument, txt: NodeId) -> Option<(&str, &Layout<blitz_dom::node::TextBrush>)> {
    let el = doc.get_node(txt)?.element_data()?;
    let t = el.inline_layout_data.as_deref()?;
    (!t.text.is_empty()).then_some((t.text.as_str(), &t.layout))
}

/// Line and x (logical px) of the cursor at byte `at`, and the number of lines.
fn place(doc: &BaseDocument, txt: NodeId, at: usize) -> (usize, f32, usize) {
    let Some((_, l)) = layout(doc, txt) else {
        return (0, 0.0, 1);
    };
    let r = Cursor::from_byte_index(l, at, Affinity::Downstream).geometry(l, 0.0);
    let y = ((r.y0 + r.y1) / 2.0) as f32;
    let lines = l.len().max(1);
    let line = l
        .lines()
        .position(|n| y < n.metrics().block_max_coord)
        .unwrap_or(lines - 1);
    (line, r.x0 as f32 / l.scale(), lines)
}

impl InputNodes {
    pub fn lookup(dom: &Dom, m: Metrics) -> Option<Self> {
        Some(Self {
            bar: dom.query("#bar")?,
            field: dom.query("#in")?,
            txt: dom.query("#txt")?,
            pre: dom.query("#pre")?,
            pe: dom.query("#pe")?,
            post: dom.query("#post")?,
            caret: dom.query("#caret")?,
            line_h: m.in_lh,
            bar_h: m.bar_h,
            laid: None,
            shown: 1,
            scroll: 0,
        })
    }

    pub fn composing(&self, dom: &Dom) -> bool {
        !dom.has_class(self.pe, "off")
    }

    pub fn set_preedit(&self, dom: &mut Dom, text: &str) {
        dom.set_class(self.pe, "off", text.is_empty());
        dom.set_text(self.pe, text);
    }

    pub fn hide_caret(&self, dom: &mut Dom, hide: bool) {
        dom.set_class(self.caret, "off", hide);
    }

    pub fn lines(&self) -> usize {
        self.shown
    }

    /// Draw text and caret; `chip` is drawn beside them, `one` keeps the bar at one line.
    /// Returns the height the bar took beyond its usual one.
    pub fn set(&mut self, dom: &mut Dom, input: &Input, chip: &str, one: bool) -> f32 {
        let text = if input.masked {
            "\u{2022}".repeat(input.text.chars().count())
        } else {
            input.text.clone()
        };
        let at = text
            .char_indices()
            .nth(input.cursor)
            .map_or(text.len(), |(i, _)| i);
        let pe = if self.composing(dom) {
            dom.text(self.pe)
        } else {
            String::new()
        };
        let most = if one { 1 } else { MAX_LINES };
        let now = (
            text[..at].to_string(),
            pe,
            text[at..].to_string(),
            chip.to_string(),
            most,
        );
        if self.laid.as_ref() != Some(&now) {
            dom.set_text(self.pre, &now.0);
            dom.set_text(self.post, &now.2);
            dom.base().resolve(0.0);
            let (line, x, lines) = place(dom.base(), self.txt, now.0.len() + now.1.len());
            self.laid = Some(now);
            self.show(dom, line, x, lines, most);
        }
        (self.shown - 1) as f32 * self.line_h
    }

    fn show(&mut self, dom: &mut Dom, line: usize, x: f32, lines: usize, most: usize) {
        let shown = lines.min(most);
        // Scroll no further than the caret needs, and leave no empty line below the text.
        self.scroll = self.scroll.clamp((line + 1).saturating_sub(shown), line);
        self.scroll = self.scroll.min(lines - shown);
        // A space at the end of a full line hangs over the edge.
        let width = dom
            .base()
            .get_node(self.field)
            .map_or(0.0, |n| n.final_layout().size.width);
        let left = x.min(width - CARET_W).max(0.0);
        let top = (line - self.scroll) as f32 * self.line_h;
        dom.set_attr(self.caret, "style", &format!("left:{left}px;top:{top}px"));
        let up = self.scroll as f32 * self.line_h;
        dom.set_attr(self.txt, "style", &format!("top:-{up}px"));
        if shown != self.shown {
            self.shown = shown;
            let more = (shown - 1) as f32 * self.line_h;
            dom.set_class(self.bar, "ml", shown > 1);
            if shown > 1 {
                let pad = (self.bar_h - self.line_h) / 2.0;
                // `height` is the content's: what the padding takes is not in it.
                let h = self.bar_h + more - pad;
                dom.set_attr(
                    self.bar,
                    "style",
                    &format!("height:{h}px;padding-top:{pad}px"),
                );
            } else {
                dom.set_attr(self.bar, "style", "");
            }
            let h = self.line_h + more;
            dom.set_attr(self.field, "style", &format!("height:{h}px"));
        }
    }

    /// See `PaletteDoc::caret_line`.
    pub fn line(&self, doc: &BaseDocument, delta: isize) -> Option<usize> {
        let (pre, pe, ..) = self.laid.as_ref()?;
        if !pe.is_empty() {
            return None;
        }
        let (text, l) = layout(doc, self.txt)?;
        let (line, x, lines) = place(doc, self.txt, pre.len());
        let to = line.checked_add_signed(delta).filter(|t| *t < lines)?;
        let m = l.get(to)?;
        let m = m.metrics();
        let y = (m.block_min_coord + m.block_max_coord) / 2.0;
        let at = Cursor::from_point(l, x * l.scale(), y).index();
        Some(text.get(..at)?.chars().count())
    }

    pub fn caret_rect(&self, doc: &BaseDocument) -> (f32, f32, f32, f32) {
        doc.get_node(self.caret).map_or((0.0, 0.0, 0.0, 0.0), |n| {
            let p = n.absolute_position(0.0, 0.0);
            let s = n.final_layout().size;
            (p.x, p.y, s.width, s.height)
        })
    }
}
