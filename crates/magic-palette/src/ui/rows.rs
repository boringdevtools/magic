//! Blitz view: one pooled row, and the visible window (no virtual list upstream).
//!
//! Owner: T1.4 (docs/plans/palette-3-plan.md). Node ids are looked up once; per key only
//! attribute/text writes, no selectors.

use blitz_dom::NodeId;
use cascivo_blitz::Dom;
use palette_core::model::Row;
use palette_core::proto::Tone;

use unicode_segmentation::UnicodeSegmentation;

use super::detail::escape;
use super::ellipsis::Fit;
use super::theme::Metrics;

/// Pooled row markup (palette list and the editor's switcher). The section header is its own
/// block above `.main`; only `.main` takes `sel` (design plan F1).
pub const ROW_HTML: &str = "<div class=\"row off\"><div class=\"sec off\"><span class=\"sn\"></span>\
<span class=\"sc off\"></span></div><div class=\"main\">\
<span class=\"bar\"></span><span class=\"ico\"></span><span class=\"dot off\"></span><span class=\"col\"><span class=\"t\"></span>\
<span class=\"s off\"></span></span><span class=\"mtr off\"><span class=\"mf\"></span><span class=\"mk off\"></span></span>\
<span class=\"bdg off\"></span><span class=\"hint off\">\
<span class=\"hl\"></span><span class=\"kc\"></span><span class=\"kc off\"></span></span>\
<span class=\"chev off\">&#8250;</span></div></div>";

pub fn tone_name(t: Tone) -> &'static str {
    match t {
        Tone::Ok => "ok",
        Tone::Warn => "warn",
        Tone::Bad => "bad",
        Tone::Info => "info",
    }
}

/// Key glyphs a hint starts with (`↵ copy`, `⇥ more`, `⇧↵ …`).
fn is_key_glyph(c: char) -> bool {
    matches!(
        c,
        '↵' | '⇥' | '⇧' | '⌘' | '⌥' | '⌃' | '←' | '→' | '↑' | '↓' | '⎋' | '⌫'
    )
}

/// `"↵ copy"` → `("Copy", ["↵"])`: label (first letter upper case) and one keycap per key glyph.
/// A hint without a leading key glyph is all label.
pub fn hint_parts(hint: &str) -> (String, Vec<String>) {
    let hint = hint.trim();
    let (head, rest) = hint.split_once(' ').unwrap_or((hint, ""));
    if head.is_empty() || !head.chars().all(is_key_glyph) {
        return (hint.to_string(), Vec::new());
    }
    let mut label = rest.trim().to_string();
    if let Some(c) = label.chars().next() {
        label = c.to_uppercase().chain(label.chars().skip(1)).collect();
    }
    (label, head.chars().map(String::from).collect())
}

/// Icon tile text: the row's `icon`, else the first letter of the title, of the mode prefix or of
/// the section; upper case. `bad` rows show `!`. At most two grapheme clusters. The name of an
/// icon (`utilities-terminal`) is none.
pub fn monogram(r: &Row, prefix: &str, section: Option<&str>) -> String {
    if r.tone == Some(Tone::Bad) {
        return "!".into();
    }
    if let Some(i) = r.icon.as_deref().filter(|i| {
        let i = i.trim();
        !i.is_empty() && !(i.len() > 2 && i.is_ascii())
    }) {
        return i.trim().graphemes(true).take(2).collect();
    }
    let first = |s: &str| s.chars().find(|c| c.is_alphanumeric());
    [r.title.as_str(), prefix, section.unwrap_or("")]
        .into_iter()
        .find_map(first)
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_default()
}

/// Rows in the section that starts at `rows[idx]` (it names one), counted up to the next section
/// header; `None` when `rows[idx]` starts no section or the list is cut (`complete` false) and
/// the section runs to its end.
pub fn section_count(rows: &[Row], idx: usize, complete: bool) -> Option<usize> {
    rows.get(idx)?.section.as_ref()?;
    let rest = &rows[idx + 1..];
    match rest.iter().position(|r| r.section.is_some()) {
        Some(n) => Some(n + 1),
        None => complete.then_some(rest.len() + 1),
    }
}

/// Meter as drawn: CSS widths `(fill, mark)` in whole percent, tone class.
pub fn meter_css(m: &palette_core::proto::Meter) -> (String, Option<String>, &'static str) {
    let (v, mark) = m.clamped();
    let pct = |x: f64| format!("{}%", (x * 100.0).round());
    (pct(v), mark.map(pct), m.tone.map_or("", tone_name))
}

fn row_height(r: &Row, m: &Metrics) -> f32 {
    m.row_h + if r.section.is_some() { m.sec_h } else { 0.0 }
}

/// Rows `first..last` that fit the list area with `selected` inside. `prev_first` keeps the
/// window still while the selection moves inside it.
pub fn window(
    rows: &[Row],
    selected: Option<usize>,
    prev_first: usize,
    m: &Metrics,
) -> (usize, usize) {
    let n = rows.len();
    let fill = |first: usize| {
        let mut h = 0.0;
        let mut last = first;
        while last < n && h + row_height(&rows[last], m) <= m.list_h {
            h += row_height(&rows[last], m);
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
    sn: NodeId,
    sc: NodeId,
    pub main: NodeId,
    mtr: NodeId,
    mf: NodeId,
    mk: NodeId,
    ico: NodeId,
    dot: NodeId,
    title: NodeId,
    sub: NodeId,
    bdg: NodeId,
    hint: NodeId,
    hl: NodeId,
    kc: [NodeId; 2],
    chev: NodeId,
    shown_title: (String, Vec<u32>),
    /// Meter last drawn (skips style rewrites).
    shown_meter: Option<(String, Option<String>, &'static str)>,
}

impl RowNodes {
    pub fn lookup(dom: &Dom, root: NodeId) -> Option<Self> {
        let q = |sel: &str| dom.query_in(root, sel);
        let kc = dom.query_all_in(root, ".kc");
        Some(Self {
            root,
            sec: q(".sec")?,
            sn: q(".sn")?,
            sc: q(".sc")?,
            main: q(".main")?,
            mtr: q(".mtr")?,
            mf: q(".mf")?,
            mk: q(".mk")?,
            ico: q(".ico")?,
            dot: q(".dot")?,
            title: q(".t")?,
            sub: q(".s")?,
            bdg: q(".bdg")?,
            hint: q(".hint")?,
            hl: q(".hl")?,
            kc: [*kc.first()?, *kc.get(1)?],
            chev: q(".chev")?,
            shown_title: (String::new(), Vec::new()),
            shown_meter: None,
        })
    }

    pub fn hide(&mut self, dom: &mut Dom) {
        dom.set_attr(self.root, "class", "row off");
    }

    /// `prefix`: the mode chip; `section`: the section the row is in (monogram fallback);
    /// `count`: rows in the section this row starts (drawn right of its header).
    #[allow(clippy::too_many_arguments)]
    pub fn set(
        &mut self,
        dom: &mut Dom,
        r: &Row,
        selected: bool,
        prefix: &str,
        section: Option<&str>,
        count: Option<usize>,
        fit: Option<&mut Fit>,
    ) {
        dom.set_attr(
            self.root,
            "class",
            if r.tone == Some(Tone::Bad) {
                "row bad"
            } else {
                "row"
            },
        );
        dom.set_attr(
            self.main,
            "class",
            if selected { "main sel" } else { "main" },
        );
        flag(dom, self.sec, r.section.is_some());
        dom.set_text(self.sn, r.section.as_deref().unwrap_or(""));
        // Rows that belong to nothing have a gap above them, not a number.
        let count = count.filter(|_| r.section.as_deref().is_some_and(|s| !s.is_empty()));
        flag(dom, self.sc, count.is_some());
        dom.set_text(self.sc, &count.map(|c| c.to_string()).unwrap_or_default());
        self.set_meter(dom, r.meter.as_ref());
        dom.set_text(self.ico, &monogram(r, prefix, section));
        // tone = a coloured dot before the title (colour is not the only cue: the title says it)
        match r.tone {
            Some(t) => dom.set_attr(self.dot, "class", &format!("dot {}", tone_name(t))),
            None => dom.set_attr(self.dot, "class", "dot off"),
        }
        let hint = r.hint.as_deref().filter(|_| selected);
        let parts = hint.map(hint_parts);
        let hide_label = fit.as_ref().is_some_and(|f| f.split);
        let (title, sub) = match fit {
            Some(f) => {
                let room = f.room(r, parts.as_ref().map(|(l, k)| (l.as_str(), k.len())));
                f.texts(&r.title, r.subtitle.as_deref(), room)
            }
            None => (r.title.clone(), r.subtitle.clone()),
        };
        self.set_title(dom, &title, &r.matched);
        flag(dom, self.sub, sub.is_some());
        dom.set_text(self.sub, sub.as_deref().unwrap_or(""));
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
        flag(dom, self.hint, hint.is_some());
        let (label, keys) = parts.unwrap_or_default();
        // split preview: keycaps only (design plan 3: rows hide the hint label)
        dom.set_text(self.hl, if hide_label { "" } else { &label });
        for (i, kc) in self.kc.iter().enumerate() {
            flag(dom, *kc, i < keys.len());
            dom.set_text(*kc, keys.get(i).map_or("", String::as_str));
        }
        flag(dom, self.chev, r.children);
    }

    fn set_meter(&mut self, dom: &mut Dom, m: Option<&palette_core::proto::Meter>) {
        let want = m.map(meter_css);
        if self.shown_meter == want {
            return;
        }
        flag(dom, self.mtr, want.is_some());
        if let Some((fill, mark, tone)) = &want {
            dom.set_attr(self.mf, "class", &format!("mf {tone}"));
            dom.set_attr(self.mf, "style", &format!("width:{fill}"));
            flag(dom, self.mk, mark.is_some());
            let left = mark.as_deref().unwrap_or("0%");
            dom.set_attr(self.mk, "style", &format!("left:{left}"));
        }
        self.shown_meter = want;
    }

    /// The hint as drawn (`label` + keycaps joined by a space), empty when hidden.
    pub fn hint_text(dom: &Dom, root: NodeId) -> String {
        let Some(h) = dom
            .query_in(root, ".hint")
            .filter(|h| !dom.has_class(*h, "off"))
        else {
            return String::new();
        };
        let mut parts: Vec<String> = Vec::new();
        for n in dom.query_all_in(h, "span") {
            if !dom.has_class(n, "off") && !dom.text(n).is_empty() {
                parts.push(dom.text(n));
            }
        }
        parts.join(" ")
    }

    /// `title` may be cut (ellipsis): matches past the cut are dropped.
    fn set_title(&mut self, dom: &mut Dom, title: &str, matched: &[u32]) {
        if self.shown_title.0 == title && self.shown_title.1 == matched {
            return;
        }
        let cut = title.ends_with(super::ellipsis::ELLIPSIS);
        let keep = title.chars().count().saturating_sub(usize::from(cut)) as u32;
        let matched: Vec<u32> = matched.iter().copied().filter(|i| *i < keep).collect();
        if matched.is_empty() {
            dom.set_text(self.title, title);
        } else {
            dom.base()
                .mutate()
                .set_inner_html(self.title, &highlight(title, &matched));
        }
        self.shown_title = (title.to_string(), matched);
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
    use crate::ui::theme::Theme;
    use palette_core::theme::Density;

    fn rows(n: usize) -> Vec<Row> {
        (0..n)
            .map(|i| Row {
                title: format!("r{i}"),
                ..Row::default()
            })
            .collect()
    }

    fn m(d: Density, fs: f32) -> Metrics {
        let mut t = Theme::named("dark").unwrap();
        t.density = d;
        t.font_size = fs;
        t.metrics()
    }

    #[test]
    fn window_table() {
        // 352 / 44 = 8 plain rows.
        let n = m(Density::Normal, 15.0);
        let r = rows(30);
        // kaihuman (13 px): 358 / 38 = 9 plain rows.
        assert_eq!(window(&r, Some(0), 0, &Theme::default().metrics()), (0, 9));
        assert_eq!(window(&r, Some(0), 0, &n), (0, 8));
        assert_eq!(window(&r, Some(7), 0, &n), (0, 8));
        assert_eq!(window(&r, Some(8), 0, &n), (1, 9));
        assert_eq!(window(&r, Some(29), 0, &n), (22, 30));
        assert_eq!(window(&r, Some(3), 10, &n), (3, 11)); // scroll back up
        assert_eq!(window(&r, Some(12), 10, &n), (10, 18)); // inside: stay
        assert_eq!(window(&[], None, 5, &n), (0, 0));
        assert_eq!(window(&rows(3), Some(1), 0, &n), (0, 3));
        let mut s = rows(10);
        s[0].section = Some("A".into()); // 68 + 7*44 = 376 > 352 -> 7 rows
        assert_eq!(window(&s, Some(0), 0, &n), (0, 7));
    }

    #[test]
    fn window_follows_density_and_font_size() {
        let r = rows(30);
        // (density, font size) -> rows in the window, row height.
        let cases = [
            (Density::Compact, 15.0, 10, 36.0),
            (Density::Normal, 15.0, 8, 44.0),
            (Density::Comfortable, 15.0, 6, 52.0),
            (Density::Normal, 10.0, 12, 30.0),
            (Density::Normal, 13.0, 9, 38.0),
            (Density::Normal, 24.0, 4, 70.0),
        ];
        for (d, fs, want, h) in cases {
            let mm = m(d, fs);
            assert_eq!(mm.row_h, h, "{d:?} {fs}");
            assert_eq!(window(&r, Some(0), 0, &mm), (0, want), "{d:?} {fs}");
            assert_eq!(mm.page, want, "{d:?} {fs}");
        }
    }

    #[test]
    fn section_count_table() {
        let mut r = rows(6);
        r[0].section = Some("A".into());
        r[2].section = Some("B".into());
        assert_eq!(section_count(&r, 0, false), Some(2));
        assert_eq!(section_count(&r, 1, true), None, "no header");
        assert_eq!(section_count(&r, 2, true), Some(4));
        assert_eq!(
            section_count(&r, 2, false),
            None,
            "cut list: last section unknown"
        );
        assert_eq!(section_count(&r, 9, true), None);
    }

    #[test]
    fn meter_css_table() {
        use palette_core::proto::Meter;
        let m = |v: f64, k: Option<f64>, t: Option<Tone>| Meter {
            value: v,
            mark: k,
            tone: t,
        };
        assert_eq!(meter_css(&m(0.554, None, None)), ("55%".into(), None, ""));
        assert_eq!(
            meter_css(&m(2.0, Some(0.47), Some(Tone::Warn))),
            ("100%".into(), Some("47%".into()), "warn")
        );
        assert_eq!(meter_css(&m(-1.0, None, None)).0, "0%");
    }

    #[test]
    fn hint_parts_table() {
        let k = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(hint_parts("↵ copy"), ("Copy".into(), k(&["↵"])));
        assert_eq!(hint_parts("⇥ more"), ("More".into(), k(&["⇥"])));
        assert_eq!(hint_parts("↵ open"), ("Open".into(), k(&["↵"])));
        assert_eq!(
            hint_parts("⇧↵ open all"),
            ("Open all".into(), k(&["⇧", "↵"]))
        );
        assert_eq!(hint_parts("↵"), (String::new(), k(&["↵"])));
        assert_eq!(
            hint_parts("space enters >l"),
            ("space enters >l".into(), k(&[]))
        );
        assert_eq!(hint_parts(""), (String::new(), k(&[])));
    }

    #[test]
    fn monogram_table() {
        let r = |t: &str| Row {
            title: t.into(),
            ..Row::default()
        };
        let with_icon = Row {
            icon: Some("★".into()),
            ..r("x")
        };
        let bad = Row {
            tone: Some(Tone::Bad),
            ..r("x")
        };
        let long = Row {
            icon: Some("utilities-terminal".into()),
            ..r("x")
        };
        let emoji = Row {
            icon: Some("❤️x".into()),
            ..r("x")
        };
        let cases: [(&Row, &str, Option<&str>, &str); 11] = [
            (&with_icon, "b", Some("Sec"), "★"),
            (&long, "b", None, "X"),
            (&emoji, "b", None, "❤️x"),
            (&bad, "b", None, "!"),
            (&r("title"), "gw", Some("Sec"), "T"),
            (&r("…"), "gw", Some("Sec"), "G"),
            (&r("…"), ">", Some("bookmarks"), "B"),
            (&r("title"), "", None, "T"),
            (&r("ärger"), "", None, "Ä"),
            (&r("日本"), "", None, "日"),
            (&r("  "), "", None, ""),
        ];
        for (row, prefix, sec, want) in cases {
            assert_eq!(
                monogram(row, prefix, sec),
                want,
                "{prefix} {sec:?} {}",
                row.title
            );
        }
    }

    #[test]
    fn highlight_table() {
        assert_eq!(highlight("abc", &[]), "abc");
        assert_eq!(highlight("abc", &[0, 2]), "<b>a</b>b<b>c</b>");
        assert_eq!(highlight("a<b", &[1]), "a<b>&lt;</b>b");
        assert_eq!(highlight("日本語", &[0, 1]), "<b>日本</b>語");
    }
}
