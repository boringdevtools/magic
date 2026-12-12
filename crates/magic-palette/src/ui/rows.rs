//! Blitz view: one pooled row, and the visible window (no virtual list upstream).
//!
//! Owner: T1.4 (docs/plans/palette-3-plan.md). Node ids are looked up once; per key only
//! attribute/text writes, no selectors.

use blitz_dom::NodeId;
use cascivo_blitz::Dom;
use palette_core::model::Row;
use palette_core::proto::Tone;

use super::detail::escape;
use super::theme::{LIST_H, ROW_H, SECTION_H};

pub fn tone_name(t: Tone) -> &'static str {
    match t {
        Tone::Ok => "ok",
        Tone::Warn => "warn",
        Tone::Bad => "bad",
        Tone::Info => "info",
    }
}

fn row_height(r: &Row) -> f32 {
    ROW_H + if r.section.is_some() { SECTION_H } else { 0.0 }
}

/// Rows `first..last` that fit the list area with `selected` inside. `prev_first` keeps the
/// window still while the selection moves inside it.
pub fn window(rows: &[Row], selected: Option<usize>, prev_first: usize) -> (usize, usize) {
    let n = rows.len();
    let fill = |first: usize| {
        let mut h = 0.0;
        let mut last = first;
        while last < n && h + row_height(&rows[last]) <= LIST_H {
            h += row_height(&rows[last]);
            last += 1;
        }
        // Always show at least one row.
        if last == first && first < n {
            last += 1;
        }
        last
    };
    let mut first = prev_first.min(n.saturating_sub(1));
    if let Some(s) = selected.filter(|s| *s < n) {
        if s < first {
            first = s;
        }
        // Scroll down just enough.
        while fill(first) <= s && first < s {
            first += 1;
        }
    }
    (first, fill(first))
}

pub struct RowNodes {
    pub root: NodeId,
    sec: NodeId,
    ico: NodeId,
    title: NodeId,
    sub: NodeId,
    bdg: NodeId,
    hint: NodeId,
    chev: NodeId,
    shown_title: (String, Vec<u32>),
}

impl RowNodes {
    pub fn lookup(dom: &Dom, root: NodeId) -> Option<Self> {
        let q = |sel: &str| dom.query_in(root, sel);
        Some(Self {
            root,
            sec: q(".sec")?,
            ico: q(".ico")?,
            title: q(".t")?,
            sub: q(".s")?,
            bdg: q(".bdg")?,
            hint: q(".hint")?,
            chev: q(".chev")?,
            shown_title: (String::new(), Vec::new()),
        })
    }

    pub fn hide(&mut self, dom: &mut Dom) {
        dom.set_attr(self.root, "class", "row off");
    }

    pub fn set(&mut self, dom: &mut Dom, r: &Row, selected: bool) {
        let mut class = String::from("row");
        if selected {
            class.push_str(" sel");
        }
        if r.tone == Some(Tone::Bad) {
            class.push_str(" bad");
        }
        dom.set_attr(self.root, "class", &class);
        flag(dom, self.sec, r.section.is_some());
        dom.set_text(self.sec, r.section.as_deref().unwrap_or(""));
        dom.set_text(self.ico, r.icon.as_deref().unwrap_or(""));
        self.set_title(dom, r);
        flag(dom, self.sub, r.subtitle.is_some());
        dom.set_text(self.sub, r.subtitle.as_deref().unwrap_or(""));
        match &r.badge {
            Some(b) => {
                dom.set_attr(self.bdg, "class", &format!("bdg {}", tone_name(b.tone)));
                dom.set_text(self.bdg, &b.text);
            }
            None => {
                dom.set_attr(self.bdg, "class", "bdg off");
                dom.set_text(self.bdg, "");
            }
        }
        flag(dom, self.hint, r.hint.is_some() && selected);
        dom.set_text(self.hint, r.hint.as_deref().unwrap_or(""));
        flag(dom, self.chev, r.children);
    }

    fn set_title(&mut self, dom: &mut Dom, r: &Row) {
        let key = (r.title.clone(), r.matched.clone());
        if self.shown_title == key {
            return;
        }
        if r.matched.is_empty() {
            dom.set_text(self.title, &r.title);
        } else {
            dom.base()
                .mutate()
                .set_inner_html(self.title, &highlight(&r.title, &r.matched));
        }
        self.shown_title = key;
    }
}

/// Hidden = class `off` (kept in the class list next to the node's own classes).
fn flag(dom: &mut Dom, node: NodeId, on: bool) {
    dom.set_class(node, "off", !on);
}

/// `title` with `<b>` around the chars at `matched` (char indices).
pub fn highlight(title: &str, matched: &[u32]) -> String {
    let mut out = String::new();
    let mut open = false;
    for (i, c) in title.chars().enumerate() {
        let on = matched.contains(&(i as u32));
        if on && !open {
            out.push_str("<b>");
        } else if !on && open {
            out.push_str("</b>");
        }
        open = on;
        let mut buf = [0u8; 4];
        out.push_str(&escape(c.encode_utf8(&mut buf)));
    }
    if open {
        out.push_str("</b>");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(n: usize) -> Vec<Row> {
        (0..n)
            .map(|i| Row {
                title: format!("r{i}"),
                ..Row::default()
            })
            .collect()
    }

    #[test]
    fn window_table() {
        // 352 / 44 = 8 plain rows.
        let r = rows(30);
        assert_eq!(window(&r, Some(0), 0), (0, 8));
        assert_eq!(window(&r, Some(7), 0), (0, 8));
        assert_eq!(window(&r, Some(8), 0), (1, 9));
        assert_eq!(window(&r, Some(29), 0), (22, 30));
        assert_eq!(window(&r, Some(3), 10), (3, 11)); // scroll back up
        assert_eq!(window(&r, Some(12), 10), (10, 18)); // inside: stay
        assert_eq!(window(&[], None, 5), (0, 0));
        assert_eq!(window(&rows(3), Some(1), 0), (0, 3));
        let mut s = rows(10);
        s[0].section = Some("A".into()); // 66 + 7*44 = 374 > 352 -> 7 rows
        assert_eq!(window(&s, Some(0), 0), (0, 7));
    }

    #[test]
    fn highlight_table() {
        assert_eq!(highlight("abc", &[]), "abc");
        assert_eq!(highlight("abc", &[0, 2]), "<b>a</b>b<b>c</b>");
        assert_eq!(highlight("a<b", &[1]), "a<b>&lt;</b>b");
        assert_eq!(highlight("日本語", &[0, 1]), "<b>日本</b>語");
    }
}
