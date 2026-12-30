//! Blitz view: the panel document. `UiModel` in, DOM patches, resolve.
//!
//! Owner: T1.4 (docs/plans/palette-3-plan.md). Raw HTML + own theme CSS; 50 pooled row nodes and
//! every `NodeId` cached at build, so a key costs attribute/text writes and one `resolve`, no
//! selector matching. No transitions. The shell paints [`PaletteDoc::document`] as its own
//! document at (panel x, y) (spike T0.4: `paint_scene` offsets only add).

use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use blitz_dom::NodeId;
use cascivo_blitz::{App, ColorScheme, InteractiveDocument, Options, Viewport};
use palette_core::model::{MAX_ROWS, UiModel, View};
use palette_core::proto::Tone;

use super::actions::{self, ActionsNodes};
use super::detail::DetailNodes;
use super::ellipsis::{self, Fit};
use super::input::InputNodes;
use super::list::ListNodes;
use super::preview::{self, PreviewNodes};
use super::prompt::{MAX_CHOICES, PromptNodes};
use super::rows::{ROW_HTML, RowNodes, hint_parts, monogram, tone_name};
use super::theme::{self, Theme};

/// Loading shows nothing new for this long (no flash), then skeleton rows and `…`.
pub const LOADING_DELAY: Duration = Duration::from_millis(150);
/// Footer hint slots (label + up to two keycaps each).
const FOOT_HINTS: usize = 3;
const SKELETON_ROWS: usize = 3;
/// Sample for the measured average advance (ellipsis budget).
const MEASURE: &str = "The quick brown fox jumps over the lazy dog 0123";

fn skeleton(theme: &Theme) -> String {
    let rows = ROW_HTML.repeat(MAX_ROWS);
    let choices =
        "<div class=\"ch off\"><span class=\"bar\"></span><span class=\"ct\"></span></div>"
            .repeat(MAX_CHOICES);
    let sk = "<div class=\"sk\"><span class=\"ico\"></span><span class=\"col\">\
<span class=\"b1\"></span><span class=\"b2\"></span></span></div>"
        .repeat(SKELETON_ROWS);
    let fh = "<span class=\"fh off\"><span class=\"fl\"></span><span class=\"kc\"></span>\
<span class=\"kc off\"></span></span>";
    let fh = fh.repeat(FOOT_HINTS);
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><style>{css}</style></head><body>\
<div id=\"panel\">\
<div id=\"bar\"><span id=\"chip\" class=\"off\"></span><span id=\"csep\" class=\"off\">&#8250;</span>\
<div id=\"in\"><div id=\"txt\"><span id=\"pre\"></span>\
<span id=\"pe\" class=\"off\" style=\"text-decoration:underline\"></span>\
<span id=\"post\"></span></div><span id=\"ph\"></span><span id=\"caret\"></span></div><span id=\"cnt\" class=\"off\"></span></div>\
<div id=\"body\">\
<div id=\"v-list\">{rows}</div>\
<div id=\"empty\" class=\"off\"><div id=\"e-ico\"></div><div id=\"e-t\"></div><div id=\"e-s\"></div></div>\
<div id=\"skel\" class=\"off\">{sk}</div>\
<div id=\"v-prompt\" class=\"pane off\"><div id=\"p-title\"></div>\
<div id=\"p-label\"></div><div id=\"p-err\" class=\"off\"></div>{choices}</div>\
<div id=\"v-detail\" class=\"pane off\"><div id=\"d-title\"></div><div id=\"d-body\"></div></div>\
{prev}{actions}\
<span id=\"meas-t\" class=\"meas\">{meas}</span><span id=\"meas-s\" class=\"meas\">{meas}</span>\
</div>\
<div id=\"foot\"><span id=\"status\"></span><span id=\"toast\" class=\"off\"></span>\
<span id=\"fh\">{fh}<span id=\"fsep\" class=\"off\"></span><span id=\"fa\" class=\"fa off\">\
<span class=\"fl\">Actions</span><span class=\"kc\">Ctrl</span><span class=\"kc\">K</span></span></span></div>\
</div></body></html>",
        css = theme::css(theme),
        prev = preview::html(),
        actions = actions::html(),
        meas = MEASURE,
    )
}

/// Footer hints for a frame: `(label, keys)`, left to right (design plan 3, Footer). Until the
/// engine supplies action hints (round 4 plan) they come from the selected row's `hint`.
pub fn foot_hints(m: &UiModel) -> Vec<(String, Vec<String>)> {
    let k = |s: &str| vec![s.to_string()];
    let esc = |m: &UiModel| {
        let label = if m.input.prefix.is_empty() {
            "Close"
        } else {
            "Back"
        };
        (label.to_string(), k("Esc"))
    };
    if m.panel.is_some() {
        return vec![("Run".into(), k("↵")), ("Close".into(), k("Esc"))];
    }
    match &m.view {
        View::Prompt(_) => vec![("Next".into(), k("↵")), ("Back".into(), k("Esc"))],
        View::Detail(_) => vec![("Back".into(), k("Esc"))],
        View::List | View::Editor(_) => {
            let mut out = Vec::new();
            if let Some(r) = m.selected.and_then(|i| m.rows.get(i)).filter(|r| !r.note) {
                if let Some(h) = &r.hint {
                    out.push(hint_parts(h));
                }
                if m.input.multiline && !m.input.text.is_empty() && out.len() < 2 && !r.children {
                    out.push(("New line".into(), vec!["⇧".into(), "↵".into()]));
                }
                if r.children && !out.iter().any(|(_, keys)| keys == &k("⇥")) {
                    out.push(("More".into(), k("⇥")));
                }
            }
            out.push(esc(m));
            out
        }
    }
}

/// The footer shows `Actions Ctrl K` (after the `#fsep` hairline): list view, panel closed, and
/// a selected row that is not the empty note (or the main search: Reset ranking).
pub fn actions_hint(m: &UiModel) -> bool {
    matches!(m.view, View::List)
        && m.panel.is_none()
        && (m.input.prefix.is_empty()
            || m.selected
                .and_then(|i| m.rows.get(i))
                .is_some_and(|r| !r.note))
}

/// The bar's mode chip and the footer status from the engine's status line
/// (`crumb · note`): in a mode the chip shows the crumb (mode title, `Title › parent`; the prefix
/// when there is none) and the footer keeps only the note. A prompt drops its crumb
/// (`Title · label (n/m)`, already in the pane and the bar's `n / m`) and keeps the values so far
/// and any note.
pub fn chip_and_status(m: &UiModel) -> (String, String) {
    let status = m.status.as_deref().unwrap_or("");
    if let View::Prompt(p) = &m.view {
        let step = format!(" ({}/{})", p.step + 1, p.steps);
        let rest = match status.find(&step) {
            Some(i) => {
                let r = &status[i + step.len()..];
                r.strip_prefix(" — ")
                    .or_else(|| r.strip_prefix(" · "))
                    .unwrap_or(r)
            }
            None => status,
        };
        return (String::new(), rest.to_string());
    }
    if m.input.prefix.is_empty() {
        return (String::new(), status.to_string());
    }
    let crumb = m.crumb.as_deref().unwrap_or("");
    if crumb.is_empty() {
        return (m.input.prefix.clone(), status.to_string());
    }
    let note = status
        .strip_prefix(crumb)
        .map(|r| r.strip_prefix(" · ").unwrap_or(r))
        .unwrap_or(status);
    (crumb.to_string(), note.to_string())
}

/// `true` while the engine says the list is loading (status `… Loading…`).
fn loading(m: &UiModel) -> bool {
    matches!(m.view, View::List) && m.status.as_deref().is_some_and(|s| s.ends_with("Loading…"))
}

/// The list shows the empty state: only the engine's "No matches" note. No rows at all (the main
/// search still waiting for its sources) draws nothing: no flash.
fn empty_note(m: &UiModel) -> Option<&str> {
    match m.rows.as_slice() {
        [r] if r.note && r.tone != Some(Tone::Bad) => Some(r.title.as_str()),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hover {
    Row(usize),
    Action(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shown {
    List,
    Prompt,
    Detail,
}

/// Width of the list column (CSS px): the panel minus borders, or the split column.
fn list_w(split: bool) -> f32 {
    if split {
        preview::LIST_W
    } else {
        theme::PANEL_W as f32 - 2.0
    }
}

/// What the DOM currently says, read back from it (tests and `magic palette query` seam).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    pub view: String,
    /// The mode prefix (`b`), empty in the main search; [`Snapshot::crumb`] is what the chip draws.
    pub prefix: String,
    /// The bar's mode chip text (mode title, else the prefix); empty when hidden.
    pub crumb: String,
    /// Text before the caret + after the caret, as drawn (dots when masked).
    pub input_before: String,
    pub input_after: String,
    /// IME preedit drawn at the caret (empty: none).
    pub preedit: String,
    pub placeholder: String,
    pub rows: Vec<RowSnap>,
    pub status: String,
    pub toast: Option<(String, String)>,
    /// Footer hints as drawn (`Copy ↵`).
    pub foot_hints: Vec<String>,
    /// Bar right slot (`2 of 7`, `…`, prompt `2 / 3`); empty when hidden.
    pub count: String,
    /// List body state: `rows`, `empty` (with its title) or `loading` (skeleton).
    pub body: String,
    pub empty_title: String,
    pub prompt_title: String,
    pub prompt_label: String,
    pub prompt_step: String,
    pub prompt_error: String,
    pub choices: Vec<(String, bool)>,
    pub detail_title: String,
    pub detail_text: String,
    /// Actions panel: header, filter, rows (title, selected, destructive, keycaps).
    pub actions_title: String,
    pub actions_filter: String,
    pub actions: Vec<(String, bool, bool, String)>,
    /// The caret is drawn in the panel's filter field (not the input bar).
    pub caret_in_filter: bool,
    /// Split preview pane drawn; its title, text, stale flag and `kv` keys.
    pub split: bool,
    pub preview_title: String,
    pub preview_text: String,
    pub preview_stale: bool,
    pub preview_keys: Vec<String>,
    /// Rows carrying the hover fill (`--hov`).
    pub hovered: Vec<usize>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RowSnap {
    pub section: String,
    /// Count right of the section header; empty when hidden.
    pub section_count: String,
    /// Meter fill style (`width:55%`); empty when hidden.
    pub meter: String,
    pub title: String,
    pub subtitle: String,
    pub badge: Option<(String, String)>,
    pub selected: bool,
    /// The section header sits inside the selected rect (bug F1; must stay false).
    pub section_selected: bool,
    pub icon: String,
    /// Tone dot before the title (`ok`, `warn`, `bad`, `info`); empty when hidden.
    pub dot: String,
    pub bad: bool,
    pub children: bool,
    pub hint: String,
}

pub struct PaletteDoc {
    doc: InteractiveDocument,
    chip: NodeId,
    csep: NodeId,
    /// `UiModel.input.prefix` of the last frame (the chip shows the crumb instead).
    prefix: String,
    input: InputNodes,
    ph: NodeId,
    status: NodeId,
    toast: NodeId,
    cnt: NodeId,
    empty: NodeId,
    e_ico: NodeId,
    e_t: NodeId,
    e_s: NodeId,
    skel: NodeId,
    fh: Vec<(NodeId, NodeId, [NodeId; 2])>,
    fsep: NodeId,
    fa: NodeId,
    body: NodeId,
    actions: ActionsNodes,
    preview: PreviewNodes,
    fit: Fit,
    split: bool,
    /// Node carrying `hov` (list `.main` or a panel row) and what it is.
    hovered: Option<(NodeId, Hover)>,
    v_list: NodeId,
    v_prompt: NodeId,
    v_detail: NodeId,
    list: ListNodes,
    prompt: PromptNodes,
    detail: DetailNodes,
    shown: Shown,
    /// When the current loading began (skeleton after [`LOADING_DELAY`]), and whether the late
    /// look (skeleton, `…`) is drawn.
    loading_since: Option<Instant>,
    late_shown: bool,
}

impl PaletteDoc {
    /// `scale` is the output scale factor; the viewport is the panel in physical pixels.
    pub fn new(theme: &Theme, scale: f32) -> Result<Self> {
        let scheme = if theme.dark {
            ColorScheme::Dark
        } else {
            ColorScheme::Light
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
        // Clipboard history images in the preview pane (`file://` blobs only).
        let blobs = palette_core::paths::Paths::from_env()
            .state
            .join("clipboard");
        doc.dom()
            .base()
            .set_net_provider(std::sync::Arc::new(super::img_net::FileImages::new(blobs)));
        let dom = doc.dom();
        let q = |s: &str| {
            dom.query(s)
                .ok_or_else(|| anyhow!("palette document: missing {s}"))
        };
        let (chip, ph) = (q("#chip")?, q("#ph")?);
        let input = InputNodes::lookup(&dom, theme.metrics())
            .ok_or_else(|| anyhow!("palette document: input"))?;
        let csep = q("#csep")?;
        let (status, toast) = (q("#status")?, q("#toast")?);
        let (v_list, v_prompt, v_detail) = (q("#v-list")?, q("#v-prompt")?, q("#v-detail")?);
        let list = ListNodes::lookup(&dom, theme.metrics())
            .ok_or_else(|| anyhow!("palette document: row pool"))?;
        let (cnt, empty, skel, fsep) = (q("#cnt")?, q("#empty")?, q("#skel")?, q("#fsep")?);
        let (e_ico, e_t, e_s) = (q("#e-ico")?, q("#e-t")?, q("#e-s")?);
        let mut fh = Vec::with_capacity(FOOT_HINTS);
        for n in dom.query_all(".fh") {
            let kc = dom.query_all_in(n, ".kc");
            let fl = dom.query_in(n, ".fl");
            if let (Some(fl), [a, b]) = (fl, kc.as_slice()) {
                fh.push((n, fl, [*a, *b]));
            }
        }
        if fh.len() != FOOT_HINTS {
            return Err(anyhow!("palette document: footer hints"));
        }
        let prompt =
            PromptNodes::lookup(&dom).ok_or_else(|| anyhow!("palette document: prompt"))?;
        let detail =
            DetailNodes::lookup(&dom).ok_or_else(|| anyhow!("palette document: detail"))?;
        let actions =
            ActionsNodes::lookup(&dom).ok_or_else(|| anyhow!("palette document: actions"))?;
        let preview =
            PreviewNodes::lookup(&dom).ok_or_else(|| anyhow!("palette document: preview"))?;
        let (fa, body) = (q("#fa")?, q("#body")?);
        let (meas_t, meas_s) = (q("#meas-t")?, q("#meas-s")?);
        let mut me = Self {
            doc,
            chip,
            csep,
            prefix: String::new(),
            input,
            ph,
            status,
            toast,
            cnt,
            empty,
            e_ico,
            e_t,
            e_s,
            skel,
            fh,
            fsep,
            fa,
            body,
            actions,
            preview,
            fit: Fit::new(0.0, 0.0, list_w(false), theme.row_chrome()),
            split: false,
            hovered: None,
            v_list,
            v_prompt,
            v_detail,
            list,
            prompt,
            detail,
            shown: Shown::List,
            loading_since: None,
            late_shown: false,
        };
        me.apply(&UiModel::default());
        // Average advances of the title / small text: the ellipsis budget (U8).
        let cols = ellipsis::width(MEASURE) as f32;
        let adv = |n: NodeId| {
            let base: &blitz_dom::BaseDocument = &me.doc;
            base.get_node(n)
                .map_or(0.0, |x| x.final_layout().size.width / cols)
        };
        let fs = theme.font_size;
        let (t, s) = (adv(meas_t), adv(meas_s));
        me.fit.adv_t = if t > 0.0 { t } else { fs * 0.55 };
        me.fit.adv_s = if s > 0.0 { s } else { fs * 0.48 };
        {
            let mut dom = me.doc.dom();
            dom.set_class(meas_t, "off", true);
            dom.set_class(meas_s, "off", true);
        }
        Ok(me)
    }

    /// The document the shell paints (already resolved after [`apply`](Self::apply)).
    pub fn document(&mut self) -> &mut InteractiveDocument {
        &mut self.doc
    }

    pub fn apply(&mut self, m: &UiModel) {
        self.apply_at(m, Instant::now());
    }

    /// [`apply`](Self::apply) with an explicit clock (tests).
    pub fn apply_at(&mut self, m: &UiModel, now: Instant) {
        self.loading_since = if loading(m) {
            Some(self.loading_since.unwrap_or(now))
        } else {
            None
        };
        let late = self
            .loading_since
            .is_some_and(|t| now.duration_since(t) >= LOADING_DELAY);
        self.late_shown = late;
        self.patch(m, late);
        // Images the patch asked for (`img_net` answers inside the mutation).
        self.doc.dom().base().handle_messages();
        self.doc.resolve(0.0);
    }

    /// Measured average advances (title, small text), px per column (tests, perf).
    pub fn advances(&self) -> (f32, f32) {
        (self.fit.adv_t, self.fit.adv_s)
    }

    /// Ellipsis cache hits (tests).
    pub fn fit_hits(&self) -> u64 {
        self.fit.hits()
    }

    /// The loading delay ran out but the late look is not drawn yet: apply again.
    pub fn due(&self, now: Instant) -> bool {
        !self.late_shown
            && self
                .loading_since
                .is_some_and(|t| now.duration_since(t) >= LOADING_DELAY)
    }

    /// When the loading skeleton is due (the caller repaints then); `None`: nothing pending.
    pub fn deadline(&self, now: Instant) -> Option<Instant> {
        let at = self.loading_since? + LOADING_DELAY;
        (at > now).then_some(at)
    }

    fn patch(&mut self, m: &UiModel, late: bool) {
        let mut dom = self.doc.dom();
        // Input bar.
        let (crumb, status) = chip_and_status(m);
        dom.set_class(self.chip, "off", crumb.is_empty());
        dom.set_class(self.csep, "off", crumb.is_empty());
        dom.set_text(self.chip, &crumb);
        if self.prefix != m.input.prefix {
            self.prefix.clone_from(&m.input.prefix);
        }
        let composing = self.input.composing(&dom);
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
            dom.set_class(self.v_prompt, "off", want != Shown::Prompt);
            dom.set_class(self.v_detail, "off", want != Shown::Detail);
            self.shown = want;
        }
        let list = matches!(m.view, View::List | View::Editor(_));
        let split = list && m.split;
        if split != self.split {
            dom.set_class(self.body, "split", split);
            self.split = split;
            self.fit.split = split;
            self.fit.list_w = list_w(split);
            // every row's budget changed: redraw the texts
            self.list.clear(&mut dom);
        }
        // The bar grows with the text and the list gets the rest; the open actions panel needs
        // the whole body.
        let panel = list && m.panel.is_some();
        self.list.less = self.input.set(&mut dom, &m.input, &crumb, panel);
        self.preview.set(&mut dom, split, m.preview.as_ref());
        self.actions
            .set(&mut dom, m.panel.as_ref().filter(|_| list));
        self.input.hide_caret(&mut dom, self.actions.is_shown());
        let empty = if list && !loading(m) {
            empty_note(m)
        } else {
            None
        };
        let skeleton = list && late && m.rows.is_empty();
        let mut count = String::new();
        match &m.view {
            View::List | View::Editor(_) => {
                if empty.is_some() || skeleton {
                    self.list.clear(&mut dom);
                } else {
                    self.list.set(
                        &mut dom,
                        &m.rows,
                        m.selected,
                        &m.input.prefix,
                        m.first == 0 && m.rows.len() >= m.total,
                        Some(&mut self.fit),
                    );
                    let (a, b) = self.list.visible();
                    let total = m.total.max(m.rows.len());
                    if let Some(sel) = m.selected.filter(|_| b - a < total) {
                        count = format!("{} of {total}", m.first + sel + 1);
                    }
                }
                if late {
                    count = "…".into();
                }
            }
            View::Prompt(p) => {
                self.prompt.set(&mut dom, p, m.selected);
                if p.steps > 1 {
                    count = format!("{} / {}", p.step + 1, p.steps);
                }
            }
            View::Detail(d) => self.detail.set(&mut dom, &d.title, &d.text, d.format),
        }
        dom.set_class(self.v_list, "off", !list || empty.is_some() || skeleton);
        dom.set_class(self.skel, "off", !skeleton);
        dom.set_class(self.empty, "off", empty.is_none());
        if let Some(t) = empty {
            let tile = monogram(
                &palette_core::model::Row {
                    title: "?".into(),
                    ..Default::default()
                },
                &m.input.prefix,
                None,
            );
            dom.set_text(self.e_ico, &tile);
            dom.set_text(self.e_t, t);
            let tip = if m.input.prefix.is_empty() {
                "Type ? for modes and help"
            } else {
                "Backspace on an empty input leaves the mode"
            };
            dom.set_text(self.e_s, tip);
        }
        dom.set_class(self.cnt, "off", count.is_empty());
        dom.set_text(self.cnt, &count);
        // Footer.
        dom.set_text(self.status, &status);
        // A toast replaces the status; a tone glyph keeps tone from being colour only.
        dom.set_class(self.status, "off", m.toast.is_some());
        match &m.toast {
            Some(t) => {
                let glyph = match t.tone {
                    Tone::Ok => "✓",
                    Tone::Warn => "!",
                    Tone::Bad => "✕",
                    Tone::Info => "i",
                };
                dom.set_attr(self.toast, "class", tone_name(t.tone));
                dom.set_text(self.toast, &format!("{glyph} {}", t.text));
            }
            None => {
                dom.set_attr(self.toast, "class", "off");
                dom.set_text(self.toast, "");
            }
        }
        let hints = foot_hints(m);
        for (i, (n, fl, kc)) in self.fh.iter().enumerate() {
            let h = hints.get(i);
            dom.set_class(*n, "off", h.is_none());
            let (label, keys) = h.cloned().unwrap_or_default();
            dom.set_text(*fl, &label);
            for (j, k) in kc.iter().enumerate() {
                dom.set_class(*k, "off", j >= keys.len());
                dom.set_text(*k, keys.get(j).map_or("", String::as_str));
            }
        }
        let fa = actions_hint(m);
        dom.set_class(self.fsep, "off", !fa);
        dom.set_class(self.fa, "off", !fa);
        // a hover node may have been re-used for another row: drop the fill on view changes
        if let Some((n, h)) = self.hovered
            && (matches!(h, Hover::Action(_)) && !self.actions.is_shown()
                || matches!(h, Hover::Row(_)) && (!list || self.actions.is_shown()))
        {
            dom.set_class(n, "hov", false);
            self.hovered = None;
        }
        // `set` rewrote the row classes: put the fill back on the node under the pointer
        if let Some((n, _)) = self.hovered {
            dom.set_class(n, "hov", true);
        }
    }

    /// Drop the hover fill (palette shown / hidden: the pointer is elsewhere by then). `true`
    /// when a fill was drawn.
    pub fn clear_hover(&mut self) -> bool {
        let Some((n, _)) = self.hovered.take() else {
            return false;
        };
        self.doc.dom().set_class(n, "hov", false);
        self.doc.resolve(0.0);
        true
    }

    /// Pointer motion at panel point `(x, y)`: the row (or panel action) under it gets the
    /// hover fill; the selection never moves. `true` when the drawn hover changed (repaint).
    pub fn hover(&mut self, x: f32, y: f32) -> bool {
        let want = if self.actions.is_shown() {
            self.action_at(x, y)
                .and_then(|i| Some((self.actions.node_of(i)?, Hover::Action(i))))
        } else {
            self.row_at(x, y)
                .and_then(|i| Some((self.list.main_of(i)?, Hover::Row(i))))
        };
        if want.map(|w| w.0) == self.hovered.map(|h| h.0) {
            return false;
        }
        let mut dom = self.doc.dom();
        if let Some((n, _)) = self.hovered {
            dom.set_class(n, "hov", false);
        }
        if let Some((n, _)) = want {
            dom.set_class(n, "hov", true);
        }
        self.hovered = want;
        self.doc.resolve(0.0);
        true
    }

    /// The actions panel row (index into `PanelView::rows`) under `(x, y)`.
    pub fn action_at(&mut self, x: f32, y: f32) -> Option<usize> {
        if !self.actions.is_shown() {
            return None;
        }
        let base: &blitz_dom::BaseDocument = &self.doc;
        let hit = base.element_from_point(x, y)?;
        self.actions.row_of(base, hit)
    }

    /// A link (`<a href>`) of the preview or detail pane under `(x, y)`.
    pub fn link_at(&mut self, x: f32, y: f32) -> Option<String> {
        if self.actions.is_shown() {
            return None;
        }
        let base: &blitz_dom::BaseDocument = &self.doc;
        let mut n = base.element_from_point(x, y);
        while let Some(id) = n {
            let node = base.get_node(id)?;
            if let Some(el) = node.element_data()
                && &*el.name.local == "a"
            {
                return el.attr(blitz_dom::local_name!("href")).map(str::to_string);
            }
            n = node.parent;
        }
        None
    }

    /// IME preedit at the caret (empty clears it); call [`apply`](Self::apply) or
    /// `document().resolve` after.
    pub fn set_preedit(&mut self, text: &str) {
        let mut dom = self.doc.dom();
        self.input.set_preedit(&mut dom, text);
    }

    /// Up / Down in text of several drawn lines: the char index one line up (`-1`) or down (`1`).
    /// `None` on the first / last line, so the key moves the selection there.
    pub fn caret_line(&self, delta: isize) -> Option<usize> {
        self.input.line(&self.doc, delta)
    }

    /// The caret's rect in the panel (logical px) when it is drawn in the input bar.
    pub fn caret_rect(&self) -> (f32, f32, f32, f32) {
        self.input.caret_rect(&self.doc)
    }

    /// Drawn lines of the input bar (tests).
    pub fn input_lines(&self) -> usize {
        self.input.lines()
    }

    /// The model row under panel point `(x, y)` (logical px), list view only.
    pub fn row_at(&mut self, x: f32, y: f32) -> Option<usize> {
        if self.shown != Shown::List || self.actions.is_shown() {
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
            prefix: self.prefix.clone(),
            crumb: if off(self.chip) {
                String::new()
            } else {
                dom.text(self.chip)
            },
            input_before: dom.text(self.input.pre),
            input_after: dom.text(self.input.post),
            preedit: if off(self.input.pe) {
                String::new()
            } else {
                dom.text(self.input.pe)
            },
            placeholder: if off(self.ph) {
                String::new()
            } else {
                dom.text(self.ph)
            },
            status: if off(self.status) {
                String::new()
            } else {
                dom.text(self.status)
            },
            count: if off(self.cnt) {
                String::new()
            } else {
                dom.text(self.cnt)
            },
            ..Snapshot::default()
        };
        for (n, _, _) in &self.fh {
            if !off(*n) {
                let parts: Vec<String> = dom
                    .query_all_in(*n, "span")
                    .into_iter()
                    .filter(|c| !off(*c) && !dom.text(*c).is_empty())
                    .map(|c| dom.text(c))
                    .collect();
                s.foot_hints.push(parts.join(" "));
            }
        }
        if !off(self.fa) {
            s.foot_hints.push("Actions Ctrl K".into());
        }
        s.actions = self.actions.snapshot(&dom);
        if !s.actions.is_empty() || self.actions.is_shown() {
            s.actions_title = self.actions.title(&dom);
            s.actions_filter = self.actions.filter(&dom);
        }
        s.caret_in_filter = self.actions.is_shown() && off(self.input.caret);
        s.split = self.preview.is_shown();
        if s.split {
            (s.preview_title, s.preview_text, s.preview_stale) = self.preview.snapshot(&dom);
            s.preview_keys = self.preview.kv_keys(&dom);
        }
        if let Some((n, Hover::Row(i))) = self.hovered
            && dom.has_class(n, "hov")
        {
            s.hovered.push(i);
        }
        s.body = if !off(self.skel) {
            "loading".into()
        } else if !off(self.empty) {
            s.empty_title = dom.text(self.e_t);
            "empty".into()
        } else {
            "rows".into()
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
                    let sec = q(".sec").filter(|c| !dom.has_class(*c, "off"));
                    // Ancestors of the header: the row root (and the list, never `sel`).
                    let section_selected = sec.is_some() && dom.has_class(n, "sel");
                    s.rows.push(RowSnap {
                        section: if text_of(".sec").is_empty() {
                            String::new()
                        } else {
                            q(".sn").map(|t| dom.text(t)).unwrap_or_default()
                        },
                        section_count: text_of(".sc"),
                        meter: q(".mtr")
                            .filter(|c| !dom.has_class(*c, "off"))
                            .and_then(|_| q(".mf"))
                            .and_then(|f| dom.attr(f, "style"))
                            .unwrap_or_default(),
                        title: q(".t").map(|t| dom.text(t)).unwrap_or_default(),
                        subtitle: text_of(".s"),
                        badge,
                        selected: q(".main").is_some_and(|c| dom.has_class(c, "sel")),
                        section_selected,
                        icon: q(".ico").map(|t| dom.text(t)).unwrap_or_default(),
                        dot: q(".dot")
                            .filter(|c| !dom.has_class(*c, "off"))
                            .and_then(|c| dom.attr(c, "class"))
                            .and_then(|c| c.split_whitespace().nth(1).map(String::from))
                            .unwrap_or_default(),
                        bad: dom.has_class(n, "bad"),
                        children: q(".chev").is_some_and(|c| !dom.has_class(c, "off")),
                        hint: RowNodes::hint_text(&dom, n),
                    });
                }
            }
            Shown::Prompt => {
                let t = |sel: &str| dom.query(sel).map(|n| dom.text(n)).unwrap_or_default();
                s.prompt_title = t("#p-title");
                s.prompt_label = t("#p-label");
                s.prompt_step = s.count.clone();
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
