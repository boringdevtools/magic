//! The whole visual palette of vv, derived from a cascivo theme. Computed once, in
//! [`Styles::from_theme`]; NO_COLOR keeps modifiers only, 16 colours use the named ones.

use crate::hl::Tok;
use cascivo_tui::{Role, Theme, theme::ColorDepth};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

/// A background under drawn cells: a cell keeps its own colours (e.g. the selection).
pub(crate) fn tint(buf: &mut Buffer, r: Rect, style: Style) {
    let r = r.intersection(buf.area);
    for y in r.top()..r.bottom() {
        for x in r.left()..r.right() {
            let cell = &mut buf[(x, y)];
            let (fg, bg) = (cell.fg, cell.bg);
            cell.set_style(style);
            if fg != Color::Reset {
                cell.fg = fg;
            }
            if bg != Color::Reset {
                cell.bg = bg;
            }
        }
    }
}

#[derive(Clone, Copy)]
pub struct Styles {
    pub fg: Style,
    pub muted: Style,
    pub bold: Style,
    /// Selected row, focused.
    pub sel: Style,
    /// Selected row, not focused.
    pub sel_dim: Style,
    pub status: Style,
    pub warn: Style,
    pub ok: Style,
    pub danger: Style,
    pub accent: Style,
    /// Popup body.
    pub surface: Style,
    pub surface_muted: Style,
    pub border: Style,
    pub title: Style,
    /// Fuzzy-matched characters.
    pub matched: Style,
    /// Selection / tab bar glyph.
    pub bar: Style,
    pub cursor_line: Style,
    pub line_nr: Style,
    pub line_nr_cur: Style,
    /// Visual selection: one solid ground under the token colours.
    pub selection: Style,
    /// The bracket matching the one under the cursor.
    pub bracket: Style,
    /// Thin separator.
    pub sep: Style,
    pub dir: Style,
    pub punct: Style,
    pub add_bg: Style,
    pub del_bg: Style,
    pub mode_normal: Style,
    pub mode_insert: Style,
    pub mode_visual: Style,
    pub mode_tree: Style,
    /// Keyword, type, string, number, comment.
    toks: [Style; 5],
}

impl Styles {
    pub fn from_theme(t: &Theme) -> Self {
        match t.depth() {
            ColorDepth::None => Self::plain(),
            ColorDepth::Ansi16 => Self::ansi16(t),
            d => Self::rich(t, d == ColorDepth::Ansi256),
        }
    }

    /// `CASCIVO_THEME` + colour depth from the environment.
    pub fn from_env() -> Self {
        let t = std::env::var("CASCIVO_THEME")
            .ok()
            .and_then(|n| Theme::by_name(&n).cloned())
            .unwrap_or_default()
            .quantize(ColorDepth::from_env());
        Self::from_theme(&t)
    }

    pub fn tok(&self, tok: Tok) -> Style {
        match tok {
            Tok::Plain => Style::new(),
            Tok::Keyword | Tok::Tag => self.toks[0],
            Tok::Type | Tok::Func | Tok::Key => self.toks[1],
            Tok::String => self.toks[2],
            Tok::Number | Tok::Attr | Tok::Const => self.toks[3],
            Tok::Comment => self.toks[4],
            Tok::Punct => self.punct,
        }
    }

    /// NO_COLOR.
    fn plain() -> Self {
        let p = Style::new();
        let bold = p.add_modifier(Modifier::BOLD);
        let rev = p.add_modifier(Modifier::REVERSED);
        let under = p.add_modifier(Modifier::UNDERLINED);
        let block = bold.add_modifier(Modifier::REVERSED);
        Styles {
            fg: p,
            muted: p,
            bold,
            sel: block,
            sel_dim: under,
            status: rev,
            warn: p,
            ok: p,
            danger: p,
            accent: p,
            surface: p,
            surface_muted: p,
            border: p,
            title: bold,
            matched: under,
            bar: bold,
            cursor_line: p,
            line_nr: p,
            line_nr_cur: bold,
            selection: p.add_modifier(Modifier::REVERSED),
            bracket: bold.add_modifier(Modifier::UNDERLINED),
            sep: p,
            dir: bold,
            punct: p,
            add_bg: p,
            del_bg: p,
            mode_normal: block,
            mode_insert: block,
            mode_visual: block,
            mode_tree: block,
            toks: [bold, p, p, p, p.add_modifier(Modifier::DIM)],
        }
    }

    fn ansi16(t: &Theme) -> Self {
        let p = Style::new();
        let bold = p.add_modifier(Modifier::BOLD);
        let fg = |c| p.fg(c);
        let role = |r| p.fg(t.color(r));
        let dim = fg(Color::DarkGray);
        let accent = t.color(Role::Accent);
        let block = |bg| {
            let light = !matches!(
                bg,
                Color::Black | Color::Red | Color::Blue | Color::Magenta | Color::DarkGray
            );
            bold.bg(bg)
                .fg(if light { Color::Black } else { Color::White })
        };
        Styles {
            muted: dim,
            sel: bold.fg(Color::White).bg(Color::DarkGray),
            status: role(Role::Fg).bg(t.color(Role::Surface2)),
            warn: role(Role::Warning),
            ok: role(Role::Success),
            danger: role(Role::Danger),
            accent: fg(accent),
            surface_muted: dim,
            border: dim,
            title: bold.fg(accent),
            matched: bold.fg(accent),
            bar: fg(accent),
            line_nr: dim,
            selection: Style::new().bg(Color::DarkGray),
            bracket: bold
                .fg(Color::White)
                .bg(Color::DarkGray)
                .add_modifier(Modifier::UNDERLINED),
            sep: dim,
            dir: bold.fg(Color::Cyan),
            punct: p.add_modifier(Modifier::DIM),
            mode_normal: block(accent),
            mode_insert: block(t.color(Role::Success)),
            mode_visual: block(t.color(Role::Warning)),
            mode_tree: block(Color::DarkGray),
            toks: [
                fg(Color::Magenta),
                fg(Color::Cyan),
                fg(Color::Green),
                fg(Color::Yellow),
                dim,
            ],
            fg: p,
            bold,
            sel_dim: p.add_modifier(Modifier::UNDERLINED),
            surface: p,
            cursor_line: p,
            line_nr_cur: bold,
            add_bg: p,
            del_bg: p,
        }
    }

    /// True colour and 256 colours. Contrast is measured on the colour actually shown.
    fn rich(t: &Theme, x256: bool) -> Self {
        let tc = t.quantize(ColorDepth::TrueColor);
        let rgb = |r| match tc.color(r) {
            Color::Rgb(r, g, b) => [r, g, b],
            _ => [0; 3],
        };
        let shown = |c: Rgb| if x256 { from_256(to_256(c)) } else { c };
        let out = |[r, g, b]: Rgb| {
            if x256 {
                Color::Indexed(to_256([r, g, b]))
            } else {
                Color::Rgb(r, g, b)
            }
        };
        let [bg, surface, surface2, fg, muted, accent] = [
            Role::Bg,
            Role::Surface,
            Role::Surface2,
            Role::Fg,
            Role::Muted,
            Role::Accent,
        ]
        .map(rgb);
        let (ground, panel) = (shown(bg), shown(surface));

        // `from` mixed towards `to` in small steps until `ok` likes what is shown.
        let toward = |from: Rgb, to: Rgb, ok: &dyn Fn(Rgb) -> bool| {
            (0..=25u8)
                .map(|i| mix(from, to, f32::from(i) * 0.04))
                .find(|&c| ok(shown(c)))
                .unwrap_or(to)
        };

        let muted = toward(muted, fg, &|c| {
            contrast(c, ground) >= 3.0 && contrast(c, panel) >= 3.0
        });
        let sel = toward(surface2, fg, &|c| {
            distance(c, panel) >= 0.04 && distance(c, ground) >= 0.06
        });
        let line = Some(mix(bg, surface2, 0.5))
            .filter(|&c| distance(c, bg) >= 0.015)
            .unwrap_or_else(|| mix(bg, fg, 0.05));
        let sep = toward(rgb(Role::Border), fg, &|c| contrast(c, ground) >= 1.5);
        let sep = toward(sep, bg, &|c| contrast(c, ground) <= 2.5);

        // Four hues around the accent, each as close to its preferred lightness as readable.
        let [_, a, b] = oklab(accent);
        let (chroma, hue) = (a.hypot(b).clamp(0.11, 0.16), b.atan2(a).to_degrees());
        let dark = luminance(bg) < 0.18;
        let (start, step) = if dark { (0.78, 0.01) } else { (0.52, -0.01) };
        let hues = [0.0, 110.0, 210.0, 285.0].map(|turn| {
            (0..=50u8)
                .map(|i| oklch(start + step * f32::from(i), chroma, hue + turn))
                .find(|&c| contrast(shown(c), ground) >= 4.5)
                .unwrap_or(fg)
        });

        let p = Style::new();
        let bold = p.add_modifier(Modifier::BOLD);
        let on = |c: Rgb| p.fg(out(c));
        let under = |c: Rgb| p.bg(out(c));
        let raised = |c: Rgb| on(c).bg(out(surface));
        let block = |fill: Rgb| {
            let back = shown(fill);
            let text = [rgb(Role::AccentFg), bg]
                .into_iter()
                .find(|&c| contrast(shown(c), back) >= 4.5)
                .unwrap_or_else(|| {
                    let (black, white) = ([0; 3], [255; 3]);
                    if contrast(black, back) > contrast(white, back) {
                        black
                    } else {
                        white
                    }
                });
            bold.fg(out(text)).bg(out(fill))
        };
        let [keyword, ty, string, number] = hues.map(on);
        Styles {
            fg: p,
            muted: on(muted),
            bold,
            sel: bold.fg(out(fg)).bg(out(sel)),
            sel_dim: under(mix(bg, sel, 0.6)),
            status: on(fg).bg(out(surface2)),
            warn: on(rgb(Role::Warning)),
            ok: on(rgb(Role::Success)),
            danger: on(rgb(Role::Danger)),
            accent: on(accent),
            surface: raised(fg),
            surface_muted: raised(muted),
            border: raised(muted),
            title: raised(accent).add_modifier(Modifier::BOLD),
            matched: on(accent).add_modifier(Modifier::BOLD),
            bar: on(accent),
            cursor_line: on(fg).bg(out(line)),
            line_nr: on(muted),
            line_nr_cur: on(fg).add_modifier(Modifier::BOLD),
            selection: Style::new().bg(out(mix(bg, accent, 0.22))),
            bracket: bold
                .fg(out(fg))
                .bg(out(sel))
                .add_modifier(Modifier::UNDERLINED),
            sep: on(sep),
            dir: ty.add_modifier(Modifier::BOLD),
            punct: on(mix(fg, muted, 0.5)),
            add_bg: on(fg).bg(out(mix(bg, rgb(Role::Success), 0.15))),
            del_bg: on(fg).bg(out(mix(bg, rgb(Role::Danger), 0.15))),
            mode_normal: block(accent),
            mode_insert: block(rgb(Role::Success)),
            mode_visual: block(rgb(Role::Warning)),
            mode_tree: block(muted),
            toks: [keyword, ty, string, number, on(muted)],
        }
    }
}

type Rgb = [u8; 3];

/// Channel levels of the xterm 6x6x6 cube.
const CUBE: [u8; 6] = [0, 95, 135, 175, 215, 255];

fn dist2(a: Rgb, b: Rgb) -> u32 {
    (0..3).map(|i| u32::from(a[i].abs_diff(b[i])).pow(2)).sum()
}

/// RGB of an xterm index from the cube or the grey ramp (16..=255).
fn from_256(i: u8) -> Rgb {
    if i >= 232 {
        [8 + 10 * (i - 232); 3]
    } else {
        let n = usize::from(i.saturating_sub(16));
        [CUBE[n / 36], CUBE[n / 6 % 6], CUBE[n % 6]]
    }
}

/// Nearest xterm-256 index, leaving out the 16 user-defined ones.
fn to_256(c: Rgb) -> u8 {
    (16..=255)
        .min_by_key(|&i| dist2(c, from_256(i)))
        .unwrap_or(16)
}

fn linear(v: u8) -> f32 {
    let v = f32::from(v) / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn gamma(v: f32) -> u8 {
    let v = if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    // In 0..=255 after the clamp.
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// WCAG relative luminance.
fn luminance(c: Rgb) -> f32 {
    let [r, g, b] = c.map(linear);
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// WCAG contrast ratio, 1..=21.
fn contrast(a: Rgb, b: Rgb) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn mix(a: Rgb, b: Rgb, k: f32) -> Rgb {
    std::array::from_fn(|i| {
        (f32::from(a[i]) + (f32::from(b[i]) - f32::from(a[i])) * k).round() as u8
    })
}

fn oklab(c: Rgb) -> [f32; 3] {
    let [r, g, b] = c.map(linear);
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

/// Perceptual distance (OKLab).
fn distance(a: Rgb, b: Rgb) -> f32 {
    let (a, b) = (oklab(a), oklab(b));
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt()
}

/// OKLCH (hue in degrees) to sRGB; chroma shrinks until the colour exists, keeping the hue.
fn oklch(lightness: f32, chroma: f32, hue: f32) -> Rgb {
    let (sin, cos) = hue.to_radians().sin_cos();
    let at = |c: f32| {
        let (a, b) = (c * cos, c * sin);
        let l = (lightness + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
        let m = (lightness - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
        let s = (lightness - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
        [
            4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
            -1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s,
            -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s,
        ]
    };
    (0..20u8)
        .map(|i| at(chroma * (1.0 - f32::from(i) * 0.05)))
        .find(|c| c.iter().all(|v| (-0.001..=1.001).contains(v)))
        .unwrap_or_else(|| at(0.0))
        .map(gamma)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKS: [Tok; 5] = [
        Tok::Keyword,
        Tok::Type,
        Tok::String,
        Tok::Number,
        Tok::Comment,
    ];

    fn themes(d: ColorDepth) -> impl Iterator<Item = (&'static str, Theme, Styles)> {
        Theme::names().iter().map(move |&n| {
            let t = Theme::by_name(n).unwrap().quantize(d);
            let s = Styles::from_theme(&t);
            (n, t, s)
        })
    }

    fn rgb(c: Option<Color>) -> Rgb {
        match c {
            Some(Color::Rgb(r, g, b)) => [r, g, b],
            c => panic!("not rgb: {c:?}"),
        }
    }

    #[test]
    fn syntax_hues_are_readable_and_distinct() {
        for (n, t, s) in themes(ColorDepth::TrueColor) {
            let bg = rgb(Some(t.color(Role::Bg)));
            let c = TOKS.map(|k| rgb(s.tok(k).fg));
            for (i, &a) in c.iter().enumerate() {
                let min = if i == 4 { 3.0 } else { 4.5 };
                assert!(contrast(a, bg) >= min, "{n} {i} {a:?}");
                for &b in &c[i + 1..] {
                    assert!(distance(a, b) >= 0.07, "{n} {a:?} {b:?}");
                }
            }
            assert_ne!(s.punct.fg, s.tok(Tok::Comment).fg, "{n}");
            assert_eq!(s.tok(Tok::Punct), s.punct);
            assert_eq!(s.tok(Tok::Plain), Style::new());
        }
    }

    #[test]
    fn blocks_and_selection_are_visible() {
        for d in [ColorDepth::TrueColor, ColorDepth::Ansi256] {
            for (n, t, s) in themes(d) {
                for m in [s.mode_normal, s.mode_insert, s.mode_visual, s.mode_tree] {
                    let real = |c: Option<Color>| match c {
                        Some(Color::Indexed(i)) => from_256(i),
                        c => rgb(c),
                    };
                    assert!(contrast(real(m.fg), real(m.bg)) >= 4.5, "{n} {m:?}");
                }
                assert!(s.sel.bg.is_some() && s.surface.bg.is_some(), "{n}");
                assert_ne!(s.sel.bg, s.surface.bg, "{n}");
                let bg = Some(t.color(Role::Bg));
                assert_ne!(s.sel.bg, bg, "{n}");
                for st in [s.surface, s.surface_muted, s.border, s.title, s.status] {
                    assert!(st.fg.is_some() && st.bg.is_some(), "{n} {st:?}");
                }
            }
        }
    }

    #[test]
    fn syntax_stays_distinct_in_256_colours() {
        for (n, _, s) in themes(ColorDepth::Ansi256) {
            let c = TOKS.map(|k| s.tok(k).fg);
            for (i, a) in c.iter().enumerate() {
                assert!(matches!(a, Some(Color::Indexed(_))), "{n} {a:?}");
                assert!(!c[i + 1..].contains(a), "{n} {c:?}");
            }
        }
    }

    #[test]
    fn no_color_sets_no_colours() {
        for (n, _, s) in themes(ColorDepth::None) {
            let mut all = vec![
                s.fg,
                s.muted,
                s.bold,
                s.sel,
                s.sel_dim,
                s.status,
                s.warn,
                s.ok,
                s.danger,
                s.accent,
                s.surface,
                s.surface_muted,
                s.border,
                s.title,
                s.matched,
                s.bar,
                s.cursor_line,
                s.line_nr,
                s.line_nr_cur,
                s.selection,
                s.bracket,
                s.sep,
                s.dir,
                s.punct,
                s.add_bg,
                s.del_bg,
                s.mode_normal,
                s.mode_insert,
                s.mode_visual,
                s.mode_tree,
            ];
            all.extend(TOKS.map(|k| s.tok(k)));
            for st in all {
                assert_eq!((st.fg, st.bg), (None, None), "{n} {st:?}");
            }
            assert!(s.sel.add_modifier.contains(Modifier::REVERSED));
            assert!(s.bracket.add_modifier.contains(Modifier::UNDERLINED));
            assert!(s.matched.add_modifier.contains(Modifier::UNDERLINED));
        }
    }
}
