//! Blitz view: the panel document. `UiModel` in, DOM patches, resolve.
//!
//! Owner: T1.4 (docs/plans/palette-3-plan.md). Raw HTML + own theme CSS; 50 pooled row nodes and
//! every `NodeId` cached at build, so a key costs attribute/text writes and one `resolve`, no
//! selector matching. No transitions. The shell paints [`PaletteDoc::document`] as its own
//! document at (panel x, y) (spike T0.4: `paint_scene` offsets only add).

use anyhow::{Result, anyhow};
use blitz_dom::NodeId;
use cascivo_blitz::{App, ColorScheme, InteractiveDocument, Options, Viewport};
use palette_core::model::{MAX_ROWS, UiModel, View};

use super::detail::DetailNodes;
use super::list::ListNodes;
use super::prompt::{MAX_CHOICES, PromptNodes};
use super::rows::tone_name;
use super::theme::{self, Theme};

fn skeleton(theme: Theme) -> String {
    let row = "<div class=\"row off\"><div class=\"sec off\"></div><div class=\"main\">\
<span class=\"ico\"></span><span class=\"col\"><span class=\"t\"></span><span class=\"s off\"></span></span>\
<span class=\"bdg off\"></span><span class=\"hint off\"></span><span class=\"chev off\">&#8250;</span></div></div>";
    let rows = row.repeat(MAX_ROWS);
    let choices = "<div class=\"ch off\"></div>".repeat(MAX_CHOICES);
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><style>{css}</style></head><body>\
<div id=\"panel\">\
<div id=\"bar\"><span id=\"chip\" class=\"off\"></span><span id=\"pre\"></span>\
<span id=\"pe\" class=\"off\" style=\"text-decoration:underline\"></span><span id=\"caret\"></span>\
<span id=\"post\"></span><span id=\"ph\"></span></div>\
<div id=\"body\">\
<div id=\"v-list\">{rows}</div>\
<div id=\"v-prompt\" class=\"pane off\"><div id=\"p-title\"></div><div id=\"p-step\"></div>\
<div id=\"p-label\"></div><div id=\"p-err\" class=\"off\"></div>{choices}</div>\
<div id=\"v-detail\" class=\"pane off\"><div id=\"d-title\"></div><div id=\"d-body\"></div></div>\
</div>\
<div id=\"foot\"><span id=\"status\"></span><span id=\"toast\" class=\"off\"></span></div>\
</div></body></html>",
        css = theme::css(theme)
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shown {
    List,
    Prompt,
    Detail,
}

/// What the DOM currently says, read back from it (tests and `magic palette query` seam).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    pub view: String,
    pub prefix: String,
    /// Text before the caret + after the caret, as drawn (dots when masked).
    pub input_before: String,
    pub input_after: String,
    /// IME preedit drawn at the caret (empty: none).
    pub preedit: String,
    pub placeholder: String,
    pub rows: Vec<RowSnap>,
    pub status: String,
    pub toast: Option<(String, String)>,
    pub prompt_title: String,
    pub prompt_label: String,
    pub prompt_step: String,
    pub prompt_error: String,
    pub choices: Vec<(String, bool)>,
    pub detail_title: String,
    pub detail_text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RowSnap {
    pub section: String,
    pub title: String,
    pub subtitle: String,
    pub badge: Option<(String, String)>,
    pub selected: bool,
    pub bad: bool,
    pub children: bool,
    pub hint: String,
}

pub struct PaletteDoc {
    doc: InteractiveDocument,
    chip: NodeId,
    pre: NodeId,
    pe: NodeId,
    post: NodeId,
    ph: NodeId,
    status: NodeId,
    toast: NodeId,
    v_list: NodeId,
    v_prompt: NodeId,
    v_detail: NodeId,
    list: ListNodes,
    prompt: PromptNodes,
    detail: DetailNodes,
    shown: Shown,
}

impl PaletteDoc {
    /// `scale` is the output scale factor; the viewport is the panel in physical pixels.
    pub fn new(theme: Theme, scale: f32) -> Result<Self> {
        let scheme = match theme {
            Theme::Dark => ColorScheme::Dark,
            Theme::Light => ColorScheme::Light,
        };
        let opts = Options {
            color_scheme: scheme,
            viewport: Viewport::new(
                (theme::PANEL_W as f32 * scale) as u32,
                (theme::PANEL_H as f32 * scale) as u32,
                scale,
                scheme,
            ),
            lint: false,
            ..Options::default()
        };
        let mut doc = App::from_html(&skeleton(theme), opts)
            .build()
            .map_err(|e| anyhow!("palette document: {e}"))?;
        let dom = doc.dom();
        let q = |s: &str| {
            dom.query(s)
                .ok_or_else(|| anyhow!("palette document: missing {s}"))
        };
        let (chip, pre, post, ph) = (q("#chip")?, q("#pre")?, q("#post")?, q("#ph")?);
        let pe = q("#pe")?;
        let (status, toast) = (q("#status")?, q("#toast")?);
        let (v_list, v_prompt, v_detail) = (q("#v-list")?, q("#v-prompt")?, q("#v-detail")?);
        let list = ListNodes::lookup(&dom).ok_or_else(|| anyhow!("palette document: row pool"))?;
        let prompt =
            PromptNodes::lookup(&dom).ok_or_else(|| anyhow!("palette document: prompt"))?;
        let detail =
            DetailNodes::lookup(&dom).ok_or_else(|| anyhow!("palette document: detail"))?;
        let mut me = Self {
            doc,
            chip,
            pre,
            pe,
            post,
            ph,
            status,
            toast,
            v_list,
            v_prompt,
            v_detail,
            list,
            prompt,
            detail,
            shown: Shown::List,
        };
        me.apply(&UiModel::default());
        Ok(me)
    }

    /// The document the shell paints (already resolved after [`apply`](Self::apply)).
    pub fn document(&mut self) -> &mut InteractiveDocument {
        &mut self.doc
    }

    pub fn apply(&mut self, m: &UiModel) {
        self.patch(m);
        self.doc.resolve(0.0);
    }

    fn patch(&mut self, m: &UiModel) {
        let mut dom = self.doc.dom();
        // Input bar.
        let dots = |s: &str| "\u{2022}".repeat(s.chars().count());
        let text = if m.input.masked {
            dots(&m.input.text)
        } else {
            m.input.text.clone()
        };
        let at = text
            .char_indices()
            .nth(m.input.cursor)
            .map_or(text.len(), |(i, _)| i);
        dom.set_text(self.pre, &text[..at]);
        dom.set_text(self.post, &text[at..]);
        dom.set_class(self.chip, "off", m.input.prefix.is_empty());
        dom.set_text(self.chip, &m.input.prefix);
        let composing = !dom.has_class(self.pe, "off");
        let ph_on = m.input.text.is_empty() && !composing;
        dom.set_class(self.ph, "off", !ph_on);
        dom.set_text(self.ph, if ph_on { &m.input.placeholder } else { "" });
        // Body.
        let want = match &m.view {
            View::List | View::Editor(_) => Shown::List,
            View::Prompt(_) => Shown::Prompt,
            View::Detail(_) => Shown::Detail,
        };
        if want != self.shown {
            dom.set_class(self.v_list, "off", want != Shown::List);
            dom.set_class(self.v_prompt, "off", want != Shown::Prompt);
            dom.set_class(self.v_detail, "off", want != Shown::Detail);
            self.shown = want;
        }
        match &m.view {
            View::List | View::Editor(_) => self.list.set(&mut dom, &m.rows, m.selected),
            View::Prompt(p) => self.prompt.set(&mut dom, p, m.selected),
            View::Detail(d) => self.detail.set(&mut dom, &d.title, &d.text, d.format),
        }
        // Footer.
        dom.set_text(self.status, m.status.as_deref().unwrap_or(""));
        match &m.toast {
            Some(t) => {
                dom.set_attr(self.toast, "class", tone_name(t.tone));
                dom.set_text(self.toast, &t.text);
            }
            None => {
                dom.set_attr(self.toast, "class", "off");
                dom.set_text(self.toast, "");
            }
        }
    }

    /// IME preedit at the caret (empty clears it); call [`apply`](Self::apply) or
    /// `document().resolve` after.
    pub fn set_preedit(&mut self, text: &str) {
        let mut dom = self.doc.dom();
        dom.set_class(self.pe, "off", text.is_empty());
        dom.set_text(self.pe, text);
    }

    /// The model row under panel point `(x, y)` (logical px), list view only.
    pub fn row_at(&mut self, x: f32, y: f32) -> Option<usize> {
        if self.shown != Shown::List {
            return None;
        }
        let base: &blitz_dom::BaseDocument = &self.doc;
        let hit = base.element_from_point(x, y)?;
        self.list.row_of(base, hit)
    }

    /// Row range of the model currently drawn (list view).
    pub fn visible(&self) -> (usize, usize) {
        self.list.visible()
    }

    /// Read the DOM back. Slow path: for tests, `query --json` and debugging.
    pub fn snapshot(&mut self) -> Snapshot {
        let dom = self.doc.dom();
        let off = |n: NodeId| dom.has_class(n, "off");
        let view = match self.shown {
            Shown::List => "list",
            Shown::Prompt => "prompt",
            Shown::Detail => "detail",
        };
        let mut s = Snapshot {
            view: view.into(),
            prefix: if off(self.chip) {
                String::new()
            } else {
                dom.text(self.chip)
            },
            input_before: dom.text(self.pre),
            input_after: dom.text(self.post),
            preedit: if off(self.pe) {
                String::new()
            } else {
                dom.text(self.pe)
            },
            placeholder: if off(self.ph) {
                String::new()
            } else {
                dom.text(self.ph)
            },
            status: dom.text(self.status),
            ..Snapshot::default()
        };
        if !off(self.toast) {
            let tone = dom.attr(self.toast, "class").unwrap_or_default();
            s.toast = Some((dom.text(self.toast), tone));
        }
        match self.shown {
            Shown::List => {
                for n in dom.query_all_in(self.v_list, ".row") {
                    if dom.has_class(n, "off") {
                        continue;
                    }
                    let q = |sel: &str| dom.query_in(n, sel);
                    let text_of = |sel: &str| match q(sel) {
                        Some(c) if !dom.has_class(c, "off") => dom.text(c),
                        _ => String::new(),
                    };
                    let badge = q(".bdg").filter(|b| !dom.has_class(*b, "off")).map(|b| {
                        let tone = dom
                            .attr(b, "class")
                            .unwrap_or_default()
                            .split_whitespace()
                            .nth(1)
                            .unwrap_or("")
                            .to_string();
                        (dom.text(b), tone)
                    });
                    s.rows.push(RowSnap {
                        section: text_of(".sec"),
                        title: q(".t").map(|t| dom.text(t)).unwrap_or_default(),
                        subtitle: text_of(".s"),
                        badge,
                        selected: dom.has_class(n, "sel"),
                        bad: dom.has_class(n, "bad"),
                        children: q(".chev").is_some_and(|c| !dom.has_class(c, "off")),
                        hint: text_of(".hint"),
                    });
                }
            }
            Shown::Prompt => {
                let t = |sel: &str| dom.query(sel).map(|n| dom.text(n)).unwrap_or_default();
                s.prompt_title = t("#p-title");
                s.prompt_label = t("#p-label");
                s.prompt_step = t("#p-step");
                s.prompt_error = dom
                    .query("#p-err")
                    .filter(|n| !dom.has_class(*n, "off"))
                    .map(|n| dom.text(n))
                    .unwrap_or_default();
                for n in dom.query_all(".ch") {
                    if !dom.has_class(n, "off") {
                        s.choices.push((dom.text(n), dom.has_class(n, "sel")));
                    }
                }
            }
            Shown::Detail => {
                s.detail_title = dom
                    .query("#d-title")
                    .map(|n| dom.text(n))
                    .unwrap_or_default();
                s.detail_text = dom
                    .query("#d-body")
                    .map(|n| dom.text(n))
                    .unwrap_or_default();
            }
        }
        s
    }
}
