//! Blitz view: the split preview pane (plan palette-7 lane B2 = design T10 (b)). List 328 wide,
//! detail 392 with a hairline divider; same typography as the full detail view. A stale preview
//! (selection moved, answer pending) is drawn dimmed. Content from the engine
//! (`palette_core::engine::preview::PreviewView`).

use blitz_dom::NodeId;
use cascivo_blitz::Dom;
use palette_core::engine::preview::PreviewView;
use palette_core::proto::PreviewFormat;

use super::detail::{escape, md_to_html};

/// List column width in split mode (CSS px, design plan 3 Detail / preview).
pub const LIST_W: f32 = 328.0;

pub fn html() -> &'static str {
    "<div id=\"v-prev\" class=\"off\"><div id=\"pv-title\"></div><div id=\"pv-body\"></div></div>"
}

/// The `kv` table (`key | value` rows) plus the optional paragraph.
pub fn kv_html(text: &str, kv: &[(String, String)]) -> String {
    let mut out = String::new();
    for (k, v) in kv {
        out.push_str(&format!(
            "<div class=\"kv\"><span class=\"k\">{}</span><span class=\"v\">{}</span></div>",
            escape(k),
            escape(v)
        ));
    }
    if !text.trim().is_empty() {
        out.push_str(&format!("<p>{}</p>", escape(text)));
    }
    out
}

type Drawn = (
    String,
    Option<String>,
    PreviewFormat,
    String,
    Vec<(String, String)>,
);

pub struct PreviewNodes {
    pub root: NodeId,
    title: NodeId,
    body: NodeId,
    /// What was last drawn: skips the inner HTML rebuild.
    last: Option<Drawn>,
    shown: bool,
}

impl PreviewNodes {
    pub fn lookup(dom: &Dom) -> Option<Self> {
        Some(Self {
            root: dom.query("#v-prev")?,
            title: dom.query("#pv-title")?,
            body: dom.query("#pv-body")?,
            last: None,
            shown: false,
        })
    }

    /// `split`: the pane is drawn; `p`: its content (none yet = empty pane).
    pub fn set(&mut self, dom: &mut Dom, split: bool, p: Option<&PreviewView>) {
        if split != self.shown {
            dom.set_class(self.root, "off", !split);
            self.shown = split;
        }
        if !split {
            return;
        }
        let Some(p) = p else {
            if self.last.take().is_some() {
                dom.set_text(self.title, "");
                dom.base().mutate().set_inner_html(self.body, "");
            }
            dom.set_attr(self.root, "class", "");
            return;
        };
        dom.set_attr(self.root, "class", if p.stale { "stale" } else { "" });
        let key = (
            p.item.clone(),
            p.title.clone(),
            p.format,
            p.text.clone(),
            p.kv.clone(),
        );
        if self.last.as_ref() == Some(&key) {
            return;
        }
        dom.set_text(self.title, p.title.as_deref().unwrap_or(""));
        let (class, html) = match p.format {
            PreviewFormat::Plain => ("plain", escape(&p.text)),
            PreviewFormat::Md => ("md", md_to_html(&p.text)),
            PreviewFormat::Kv => ("kvs", kv_html(&p.text, &p.kv)),
        };
        dom.set_attr(self.body, "class", class);
        dom.base().mutate().set_inner_html(self.body, &html);
        self.last = Some(key);
    }

    pub fn is_shown(&self) -> bool {
        self.shown
    }

    /// (title, body text, stale) as drawn.
    pub fn snapshot(&self, dom: &Dom) -> (String, String, bool) {
        (
            dom.text(self.title),
            dom.text(self.body),
            dom.has_class(self.root, "stale"),
        )
    }

    /// Key cells of the `kv` table as drawn.
    pub fn kv_keys(&self, dom: &Dom) -> Vec<String> {
        dom.query_all_in(self.body, ".k")
            .into_iter()
            .map(|n| dom.text(n))
            .collect()
    }
}
