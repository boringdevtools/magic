//! U8 ellipsis (plan palette-7 lane B2). Blitz 0.3.0-beta.6 paints no `text-overflow: ellipsis`
//! (design T0 spike: it clips), so the doc builder cuts text itself: a column budget from the
//! measured average advance of the font (1 column = one average Latin glyph), wide glyphs (CJK,
//! emoji) count 2, combining marks 0, and the cut never splits a grapheme cluster. Results are
//! cached per (text, budget): a key repaints the same rows with the same widths.

use std::borrow::Cow;
use std::collections::HashMap;

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub const ELLIPSIS: char = '…';
/// Cache entries kept before the cache is cleared (a few pages of rows).
const CACHE_CAP: usize = 512;

/// Columns one grapheme cluster takes: emoji presentation and East Asian wide = 2.
pub fn cols(g: &str) -> usize {
    if g.chars().any(|c| c == '\u{fe0f}') || g.chars().count() > 1 && g.contains('\u{200d}') {
        return 2;
    }
    g.width().min(2)
}

/// Columns of a whole string.
pub fn width(s: &str) -> usize {
    s.graphemes(true).map(cols).sum()
}

/// `text` when it fits `budget` columns, else its longest grapheme-safe prefix that fits with
/// `…` (1 column) appended. Trailing spaces before the `…` are dropped.
pub fn fit(text: &str, budget: usize) -> Cow<'_, str> {
    if width(text) <= budget {
        return Cow::Borrowed(text);
    }
    let room = budget.saturating_sub(1);
    let mut used = 0;
    let mut end = 0;
    for (i, g) in text.grapheme_indices(true) {
        let w = cols(g);
        if used + w > room {
            break;
        }
        used += w;
        end = i + g.len();
    }
    let mut out = text[..end].trim_end().to_string();
    out.push(ELLIPSIS);
    Cow::Owned(out)
}

/// Column budget for `px` of room at `advance` px per column (at least 1).
pub fn budget(px: f32, advance: f32) -> usize {
    if advance <= 0.0 {
        return usize::MAX;
    }
    ((px / advance).floor() as usize).max(1)
}

/// [`fit`] with a cache keyed by (text, budget).
#[derive(Default)]
pub struct Cache {
    map: HashMap<(String, usize), String>,
    pub hits: u64,
}

impl Cache {
    pub fn fit(&mut self, text: &str, budget: usize) -> String {
        if text.len() <= budget {
            // every char is at most 2 columns but most text is narrow: cheap exact check first
            if width(text) <= budget {
                return text.to_string();
            }
        }
        let key = (text.to_string(), budget);
        if let Some(v) = self.map.get(&key) {
            self.hits += 1;
            return v.clone();
        }
        if self.map.len() >= CACHE_CAP {
            self.map.clear();
        }
        let v = fit(text, budget).into_owned();
        self.map.insert(key, v.clone());
        v
    }
}

/// Per-row text fitting for the palette list: the room left for the text column after the
/// paddings, icon tile (card look), tone dot, badge, hint and chevron (all estimated from the measured advances).
pub struct Fit {
    /// Average advance (px per column) of a title and of a subtitle / badge / hint.
    pub adv_t: f32,
    pub adv_s: f32,
    /// Width of the list column (px).
    pub list_w: f32,
    /// Split preview: the hint label is not drawn.
    pub split: bool,
    /// Row width that never holds text (`Theme::row_chrome`: paddings, icon tile, slack).
    pub chrome: f32,
    cache: Cache,
}

/// Tone dot (7 px + 9 px gap, `.row .dot`).
pub const DOT: f32 = 16.0;
const CHEVRON: f32 = 16.0;
const KEYCAP: f32 = 24.0;
/// Meter accessory: track width + left margin (`theme::row_css` `.mtr`).
pub const METER: f32 = 76.0;

impl Fit {
    pub fn new(adv_t: f32, adv_s: f32, list_w: f32, chrome: f32) -> Fit {
        Fit {
            adv_t,
            adv_s,
            list_w,
            split: false,
            chrome,
            cache: Cache::default(),
        }
    }

    pub fn hits(&self) -> u64 {
        self.cache.hits
    }

    /// Room (px) of the text column of row `r`; `hint` = (label, keys) when drawn.
    pub fn room(&self, r: &palette_core::model::Row, hint: Option<(&str, usize)>) -> f32 {
        let mut px = self.list_w - self.chrome;
        if r.tone.is_some() {
            px -= DOT;
        }
        if r.children {
            px -= CHEVRON;
        }
        if r.meter.is_some() {
            px -= METER;
        }
        if let Some(b) = &r.badge {
            px -= width(&b.text) as f32 * self.adv_s + 22.0;
        }
        if let Some((label, keys)) = hint {
            px -= 10.0 + keys as f32 * KEYCAP;
            if !self.split {
                px -= width(label) as f32 * self.adv_s;
            }
        }
        px.max(0.0)
    }

    /// Title and subtitle cut to the room (cached).
    pub fn texts(&mut self, title: &str, sub: Option<&str>, room: f32) -> (String, Option<String>) {
        let t = self.cache.fit(title, budget(room, self.adv_t));
        let s = sub.map(|s| self.cache.fit(s, budget(room, self.adv_s)));
        (t, s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ellipsis_table() {
        let cases: &[(&str, usize, &str)] = &[
            ("hello", 5, "hello"),
            ("hello world", 8, "hello w…"),
            ("hello world", 7, "hello…"), // trailing space dropped
            ("abc", 1, "…"),
            ("", 0, ""),
            // CJK: 2 columns each
            ("日本語テキスト", 7, "日本語…"),
            ("日本語", 6, "日本語"),
            // emoji (ZWJ family = one cluster, 2 columns; flag; VS16)
            ("👨‍👩‍👧 family", 4, "👨‍👩‍👧…"),
            ("🇩🇪🇫🇷🇮🇹", 5, "🇩🇪🇫🇷…"),
            ("❤️❤️❤️", 4, "❤️…"),
            // combining marks stay with their base
            ("e\u{301}e\u{301}e\u{301}e\u{301}", 3, "e\u{301}e\u{301}…"),
        ];
        for (text, budget, want) in cases {
            assert_eq!(fit(text, *budget), *want, "{text:?} @ {budget}");
            assert!(width(&fit(text, *budget)) <= (*budget).max(1), "{text:?}");
        }
        assert!(matches!(fit("short", 10), Cow::Borrowed(_)));
    }

    #[test]
    fn budget_from_advance() {
        assert_eq!(budget(100.0, 8.0), 12);
        assert_eq!(budget(1.0, 8.0), 1);
        assert_eq!(budget(10.0, 0.0), usize::MAX);
    }

    #[test]
    fn room_follows_theme_chrome_and_tone_dot() {
        use crate::ui::theme::Theme;
        use palette_core::model::Row;
        use palette_core::proto::Tone;
        let card = Theme::named("dark").unwrap();
        let flat = Theme::default();
        // card: list 2x8 + row 2x10 + tile 24+12 + slack 6; flat: row 2x16 + slack 6
        assert_eq!(card.row_chrome(), 78.0);
        assert_eq!(flat.row_chrome(), 38.0);
        let f = Fit::new(8.0, 7.0, 718.0, flat.row_chrome());
        let plain = Row::default();
        assert_eq!(f.room(&plain, None), 680.0);
        let toned = Row {
            tone: Some(Tone::Warn),
            ..Row::default()
        };
        assert_eq!(f.room(&toned, None), 680.0 - DOT);
        let metered = Row {
            meter: Some(palette_core::proto::Meter::default()),
            ..Row::default()
        };
        assert_eq!(f.room(&metered, None), 680.0 - METER);
    }

    #[test]
    fn cache_hit() {
        let mut c = Cache::default();
        let long = "a very long title that does not fit";
        assert_eq!(c.fit(long, 10), "a very lo…");
        assert_eq!(c.hits, 0);
        assert_eq!(c.fit(long, 10), "a very lo…");
        assert_eq!(c.hits, 1);
        assert_eq!(c.fit("fits", 10), "fits");
        assert_eq!(c.hits, 1, "fitting text bypasses the cache");
    }
}
