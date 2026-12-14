//! Blitz view: the actions panel (Ctrl+K; plan palette-7 lane B2 = design T10). 8 pooled rows,
//! a header, a filter field at the bottom; content and keys come from the engine
//! (`palette_core::engine::panel`). Anchored bottom right over a scrim (CSS in `theme.rs`).

use blitz_dom::NodeId;
use cascivo_blitz::Dom;
use palette_core::engine::panel::PanelView;

/// Pooled action rows; longer lists scroll.
pub const MAX_ACTIONS: usize = 8;
const KEYCAPS: usize = 3;

pub fn html() -> String {
    let row = "<div class=\"ar off\"><span class=\"at\"></span>\
<span class=\"kc off\"></span><span class=\"kc off\"></span><span class=\"kc off\"></span></div>"
        .repeat(MAX_ACTIONS);
    format!(
        "<div id=\"scrim\" class=\"off\"></div>\
<div id=\"actions\" class=\"off\"><div id=\"a-title\"></div><div id=\"a-list\">{row}</div>\
<div id=\"a-none\" class=\"off\">No matching actions</div>\
<div id=\"a-filter\"><span id=\"a-pre\"></span><span id=\"a-caret\"></span>\
<span id=\"a-ph\">Filter actions…</span></div></div>"
    )
}

/// `ctrl+shift+d` → `["Ctrl", "⇧", "D"]` (keycaps as drawn).
pub fn keycaps(key: &str) -> Vec<String> {
    key.split('+')
        .filter(|p| !p.is_empty())
        .map(|p| match p.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => "Ctrl".to_string(),
            "alt" => "Alt".into(),
            "shift" => "⇧".into(),
            "logo" | "super" | "meta" | "cmd" => "Super".into(),
            "enter" | "return" => "↵".into(),
            "tab" => "⇥".into(),
            "backspace" => "⌫".into(),
            "delete" | "del" => "Del".into(),
            "esc" | "escape" => "Esc".into(),
            "up" => "↑".into(),
            "down" => "↓".into(),
            "left" => "←".into(),
            "right" => "→".into(),
            other => {
                let mut cs = other.chars();
                match (cs.next(), cs.next()) {
                    (Some(c), None) => c.to_uppercase().collect(),
                    _ => p.to_string(),
                }
            }
        })
        .collect()
}

/// First shown row so that `selected` is inside the window of [`MAX_ACTIONS`].
pub fn scroll(first: usize, selected: usize, n: usize) -> usize {
    let mut f = first.min(n.saturating_sub(MAX_ACTIONS));
    if selected < f {
        f = selected;
    } else if selected >= f + MAX_ACTIONS {
        f = selected + 1 - MAX_ACTIONS;
    }
    f
}

struct ActionRow {
    root: NodeId,
    title: NodeId,
    kc: [NodeId; KEYCAPS],
}

pub struct ActionsNodes {
    pub root: NodeId,
    pub scrim: NodeId,
    title: NodeId,
    none: NodeId,
    pre: NodeId,
    ph: NodeId,
    rows: Vec<ActionRow>,
    first: usize,
    shown: bool,
}

impl ActionsNodes {
    pub fn lookup(dom: &Dom) -> Option<Self> {
        let root = dom.query("#actions")?;
        let mut rows = Vec::new();
        for n in dom.query_all_in(root, ".ar") {
            let kc = dom.query_all_in(n, ".kc");
            rows.push(ActionRow {
                root: n,
                title: dom.query_in(n, ".at")?,
                kc: [*kc.first()?, *kc.get(1)?, *kc.get(2)?],
            });
        }
        (rows.len() == MAX_ACTIONS).then_some(())?;
        Some(Self {
            root,
            scrim: dom.query("#scrim")?,
            title: dom.query("#a-title")?,
            none: dom.query("#a-none")?,
            pre: dom.query("#a-pre")?,
            ph: dom.query("#a-ph")?,
            rows,
            first: 0,
            shown: false,
        })
    }

    pub fn is_shown(&self) -> bool {
        self.shown
    }

    /// Show `p`, or hide the panel (`None`).
    pub fn set(&mut self, dom: &mut Dom, p: Option<&PanelView>) {
        let Some(p) = p else {
            if self.shown {
                dom.set_class(self.root, "off", true);
                dom.set_class(self.scrim, "off", true);
                self.shown = false;
                self.first = 0;
            }
            return;
        };
        if !self.shown {
            dom.set_class(self.root, "off", false);
            dom.set_class(self.scrim, "off", false);
            self.shown = true;
        }
        dom.set_text(self.title, &p.title);
        dom.set_text(self.pre, &p.filter);
        dom.set_class(self.ph, "off", !p.filter.is_empty());
        dom.set_class(self.none, "off", !p.rows.is_empty());
        let n = p.rows.len();
        self.first = scroll(self.first, p.selected, n);
        for (i, slot) in self.rows.iter().enumerate() {
            let idx = self.first + i;
            let Some(r) = p.rows.get(idx) else {
                dom.set_attr(slot.root, "class", "ar off");
                continue;
            };
            // a hairline above the first destructive row that follows other rows
            let sep = r.destructive && idx > 0 && !p.rows[idx - 1].destructive;
            let mut class = String::from("ar");
            if idx == p.selected {
                class.push_str(" sel");
            }
            if r.destructive {
                class.push_str(" bad");
            }
            if sep {
                class.push_str(" dsep");
            }
            dom.set_attr(slot.root, "class", &class);
            dom.set_text(slot.title, &r.title);
            let caps = r.key.as_deref().map(keycaps).unwrap_or_default();
            for (j, k) in slot.kc.iter().enumerate() {
                dom.set_class(*k, "off", j >= caps.len());
                dom.set_text(*k, caps.get(j).map_or("", String::as_str));
            }
        }
    }

    /// Index into [`PanelView::rows`] of the shown row holding `node`.
    pub fn row_of(&self, doc: &blitz_dom::BaseDocument, node: NodeId) -> Option<usize> {
        if !self.shown {
            return None;
        }
        let mut n = Some(node);
        while let Some(id) = n {
            if let Some(slot) = self.rows.iter().position(|r| r.root == id) {
                return Some(self.first + slot);
            }
            if id == self.root {
                return None;
            }
            n = doc.get_node(id)?.parent;
        }
        None
    }

    /// Row root node of panel row `i` when shown (hover).
    pub fn node_of(&self, i: usize) -> Option<NodeId> {
        let slot = i.checked_sub(self.first)?;
        self.rows.get(slot).map(|r| r.root)
    }

    /// (title, selected, destructive, keycaps) per shown row (snapshot).
    pub fn snapshot(&self, dom: &Dom) -> Vec<(String, bool, bool, String)> {
        if !self.shown {
            return Vec::new();
        }
        self.rows
            .iter()
            .filter(|r| !dom.has_class(r.root, "off"))
            .map(|r| {
                let caps: Vec<String> =
                    r.kc.iter()
                        .filter(|k| !dom.has_class(**k, "off"))
                        .map(|k| dom.text(*k))
                        .collect();
                (
                    dom.text(r.title),
                    dom.has_class(r.root, "sel"),
                    dom.has_class(r.root, "bad"),
                    caps.join(" "),
                )
            })
            .collect()
    }

    pub fn title(&self, dom: &Dom) -> String {
        dom.text(self.title)
    }

    pub fn filter(&self, dom: &Dom) -> String {
        dom.text(self.pre)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keycaps_table() {
        assert_eq!(keycaps("ctrl+d"), ["Ctrl", "D"]);
        assert_eq!(keycaps("ctrl+shift+enter"), ["Ctrl", "⇧", "↵"]);
        assert_eq!(keycaps("alt+p"), ["Alt", "P"]);
        assert_eq!(keycaps("f5"), ["f5"]);
    }

    #[test]
    fn scroll_keeps_selection_inside() {
        assert_eq!(scroll(0, 3, 12), 0);
        assert_eq!(scroll(0, 8, 12), 1);
        assert_eq!(scroll(4, 2, 12), 2);
        assert_eq!(scroll(9, 11, 12), 4);
        assert_eq!(scroll(5, 0, 3), 0);
    }
}
