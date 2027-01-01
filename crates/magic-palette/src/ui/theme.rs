//! Blitz view: theme (CSS for the panel document).
//!
//! Owner: T1.4 (docs/plans/palette-3-plan.md), themes: L2. Own rules instead of
//! `cascivo_html::stylesheet` (the palette needs ~40 rules; the full theme sheet costs style time
//! on every resolve). Colors are the cascivo themes' 15 roles ([`PALETTES`], kept equal to
//! `cascivo-tui`'s generated palettes by a test), plus validated `[theme.overrides]`
//! (`palette_core::theme`). Everything becomes CSS custom properties on `:root`.

/// Panel size in CSS px; the shell paints it as its own document (spike T0.4 section 3).
pub const PANEL_W: u32 = 720;
pub const PANEL_H: u32 = 460;

/// Sizes that follow `density` and `font_size` (design plan 2.2). `rows::window` and the CSS use
/// the same numbers, so the window maths matches what is painted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    pub bar_h: f32,
    pub foot_h: f32,
    /// Row slot (the selection rect is 2 px shorter) and section header height.
    pub row_h: f32,
    pub sec_h: f32,
    /// List padding top/bottom.
    pub list_pad: f32,
    /// Height of the list area (panel minus bar, footer, hairlines and padding).
    pub list_h: f32,
    /// Line height of the input text.
    pub in_lh: f32,
    /// Icon tile edge.
    pub ico: f32,
    /// Plain rows that fit the list area.
    pub page: usize,
}

/// Round to an even number of px (1.5x lands on whole pixels).
fn even(x: f32) -> f32 {
    (x / 2.0).round() * 2.0
}

pub use palette_core::theme::Look;
use palette_core::theme::{self as cfg, COLOR_TOKENS, Density, ThemeSetting};

/// cascivo themes: name, 15 sRGB colors in [`COLOR_TOKENS`] order (cascivo-tui 0.2 `theme_gen.rs`).
#[rustfmt::skip]
pub const PALETTES: &[(&str, [u32; 15])] = &[
    ("arcade", [0xeef2f7, 0xffffff, 0xe2e9f0, 0x070b14, 0x010205, 0x090d16, 0x606672, 0xd40c1a, 0xf8f8f8, 0x008622, 0xcb8900, 0xc6001f, 0x0065b0, 0x0065b0, 0xf4c2c6]),
    ("brutalist", [0xf9f5e6, 0xffffff, 0xf5f2e7, 0x030303, 0x000000, 0x030303, 0x636363, 0xebdd00, 0x030303, 0x008020, 0xbf8100, 0xc5002b, 0x0060a6, 0x030303, 0xfaf6bf]),
    ("corporate", [0xfafcfe, 0xf3f5f8, 0xeceff2, 0xd5d8db, 0xb3b8be, 0x13161a, 0x666b71, 0x0961bb, 0xffffff, 0x1b7e2a, 0xbf8100, 0xc52a38, 0x0961bb, 0x0961bb, 0xb8d0e9]),
    ("cyberpunk", [0x0c0b1a, 0x141425, 0x201f34, 0x703382, 0xcb58c6, 0xf8e8fb, 0x9086a7, 0xee50e6, 0x0c0b1a, 0x45e77a, 0xffb334, 0xff415d, 0x00d0d9, 0x00d0d9, 0x4b2355]),
    ("dark", [0x090a0c, 0x101316, 0x181b1e, 0x212324, 0x303133, 0xf9fafb, 0x7f8590, 0x0092f9, 0x090a0c, 0x6dba70, 0xf5b75b, 0xf97676, 0x0092f9, 0x0092f9, 0x0c334f]),
    ("flat", [0xffffff, 0xf5f5f5, 0xebebeb, 0x9e9e9e, 0x484848, 0x030303, 0x696969, 0x00791e, 0xffffff, 0x008020, 0xac7300, 0xc2152f, 0x0065b0, 0x00791e, 0xb8d6bf]),
    ("light", [0xffffff, 0xf9fafb, 0xf3f4f6, 0xe5e7eb, 0xd2d5da, 0x090a0c, 0x5f636d, 0x006bb9, 0xffffff, 0x4aa651, 0xe9a534, 0xc42b39, 0x0073c6, 0x008aec, 0xbbd6eb]),
    ("midnight", [0x0b0c16, 0x141521, 0x1c1e2c, 0x1f2028, 0x2e2e36, 0xf0f1f9, 0x858794, 0x9f88ff, 0x090a0c, 0x6dba70, 0xf5b75b, 0xf97676, 0x9f88ff, 0x9f88ff, 0x363259]),
    ("minimal", [0xfaf8f5, 0xf6f3ef, 0xf1eee9, 0xe6e4e1, 0xc2bdb5, 0x181611, 0x6e6a63, 0x24211c, 0xfaf8f5, 0x38853e, 0xb9832c, 0xb54a4b, 0x4075aa, 0x24211c, 0xc1bfba]),
    ("pastel", [0xfffafe, 0xfcf4fb, 0xf8edf6, 0xede0eb, 0xdbcbdb, 0x3a2e3c, 0x736974, 0xe662a8, 0x090a0c, 0x009e72, 0xd79628, 0xc5353e, 0xe662a8, 0xe662a8, 0xf7cfe6]),
    ("terminal", [0x0c110d, 0x141a15, 0x1f2620, 0x1a3922, 0x376b44, 0xc3eac9, 0x7b927d, 0x60e56b, 0x0c110d, 0x60e56b, 0xffb334, 0xf97676, 0x60e56b, 0x60e56b, 0x274d2b]),
    ("warm", [0xfffdfa, 0xfaf6ef, 0xf3eee4, 0xebe4d8, 0xdbcfbf, 0x17100c, 0x75685c, 0xe9a534, 0x17100c, 0x4aa651, 0xe9a534, 0xc42b39, 0x0073c6, 0xe9a534, 0xf6e2c1]),
];

/// The palette's own themes (names: `palette_core::theme::EXTRA_THEMES`), same layout as
/// [`PALETTES`]. `kaihuman` = the original kaihuman palette (`command-palette.ts` `STYLES`).
#[rustfmt::skip]
pub const EXTRA: &[(&str, [u32; 15])] = &[
    ("kaihuman", [0x0d0d0d, 0x111111, 0x1c1c1c, 0x2a2a2a, 0x333333, 0xf5f5f5, 0x8a8a8a, 0x7dd3a7, 0x0d0d0d, 0x7dd3a7, 0xe5c07b, 0xe06c75, 0x61afef, 0x7dd3a7, 0x171717]),
    ("cospace", [0x141619, 0x181a1d, 0x26282b, 0x2b2d30, 0x404245, 0xf2f3f5, 0xa2a4a6, 0x49a6fe, 0x080a0d, 0x5ad87e, 0xfe973b, 0xfa686a, 0x49a6fe, 0x49a6fe, 0x19334c]),
];

/// Per-theme style defaults: font, font size, radius, look. Themes not listed get
/// `sans-serif` / 15 / 12 / card.
const STYLES: &[(&str, &str, f32, f32, Look)] = &[
    ("kaihuman", "monospace", 13.0, 0.0, Look::Flat),
    ("cospace", "monospace", 13.0, 12.0, Look::Card),
];

/// A resolved theme: palette + overrides. Building the CSS is the only cost; a switch rebuilds
/// the documents once (never on toggle).
#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    pub name: String,
    pub dark: bool,
    colors: [[u8; 4]; 15],
    pub font: String,
    pub font_size: f32,
    pub radius: f32,
    pub density: Density,
    pub opacity: f32,
    pub look: Look,
}

impl Default for Theme {
    fn default() -> Theme {
        Theme::dark()
    }
}

fn rgba(c: u32) -> [u8; 4] {
    [(c >> 16) as u8, (c >> 8) as u8, c as u8, 255]
}

/// Relative luminance (0..1) of an sRGB color, rough (no gamma): enough to tell dark from light.
fn luma(c: [u8; 4]) -> f32 {
    (0.2126 * f32::from(c[0]) + 0.7152 * f32::from(c[1]) + 0.0722 * f32::from(c[2])) / 255.0
}

fn hex(c: [u8; 4]) -> String {
    if c[3] == 255 {
        format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
    } else {
        format!("#{:02x}{:02x}{:02x}{:02x}", c[0], c[1], c[2], c[3])
    }
}

fn alpha(c: [u8; 4], a: f32) -> String {
    hex([c[0], c[1], c[2], (f32::from(c[3]) * a).round() as u8])
}

/// WCAG 2.1 relative luminance of an sRGB color (alpha ignored).
pub fn luminance(c: [u8; 4]) -> f64 {
    let ch = |v: u8| {
        let x = f64::from(v) / 255.0;
        if x <= 0.039_28 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * ch(c[0]) + 0.7152 * ch(c[1]) + 0.0722 * ch(c[2])
}

/// WCAG 2.1 contrast ratio (1..21).
pub fn ratio(a: [u8; 4], b: [u8; 4]) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// Linear sRGB-space mix: `t = 0` is `a`, `t = 1` is `b` (opaque result).
pub fn mix(a: [u8; 4], b: [u8; 4], t: f64) -> [u8; 4] {
    let m = |x: u8, y: u8| (f64::from(x) + (f64::from(y) - f64::from(x)) * t).round() as u8;
    [m(a[0], b[0]), m(a[1], b[1]), m(a[2], b[2]), 255]
}

/// `c` mixed toward `toward` in 5 % steps until its ratio against every color in `on` reaches
/// `min`; if `toward` itself is not enough, the stronger of black/white is used instead.
pub fn ensure(c: [u8; 4], toward: [u8; 4], on: &[[u8; 4]], min: f64) -> [u8; 4] {
    let ok = |x: [u8; 4]| on.iter().all(|o| ratio(x, *o) >= min);
    let steps = |to: [u8; 4]| (0..=20).map(move |i| mix(c, to, f64::from(i) * 0.05));
    if let Some(x) = steps(toward).find(|x| ok(*x)) {
        return x;
    }
    let (black, white) = ([0, 0, 0, 255], [255, 255, 255, 255]);
    let worst = |x: [u8; 4]| on.iter().map(|o| ratio(x, *o)).fold(f64::MAX, f64::min);
    let far = if worst(black) >= worst(white) {
        black
    } else {
        white
    };
    steps(far).find(|x| ok(*x)).unwrap_or(far)
}

/// Colors derived from the 15 roles (design plan 2.3): readable variants of the roles used as
/// text, the selection mark and the hover fill. Pure; computed after overrides.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Derived {
    /// Accent as text on `bg` / on `selection`.
    pub accent_t: [u8; 4],
    pub accent_ts: [u8; 4],
    /// Muted text on `selection` / on `surface2` (keycaps, badges, icon tiles).
    pub dim_s: [u8; 4],
    pub dim_k: [u8; 4],
    /// Muted text on `bg` and on `surface` (footer) at once.
    pub dim: [u8; 4],
    /// Tone text on `surface2` and `bg`: success, warning, danger, info.
    pub ok_t: [u8; 4],
    pub warn_t: [u8; 4],
    pub bad_t: [u8; 4],
    pub info_t: [u8; 4],
    /// Selection bar and caret: ≥ 3:1 against `bg` and `selection`.
    pub mark: [u8; 4],
    pub hov: [u8; 4],
}

/// Hover fill: `bg` 6 % toward `fg`, unless that would stand out more than the selection (a faint
/// selection such as kaihuman's `#171717` on `#0d0d0d`): then 60 % of the way to the selection.
fn hover_fill(bg: [u8; 4], sel: [u8; 4], fg: [u8; 4]) -> [u8; 4] {
    let h = mix(bg, fg, 0.06);
    if ratio(h, bg) >= ratio(sel, bg) {
        mix(bg, sel, 0.6)
    } else {
        h
    }
}

/// Minimum ratios of the contrast contract.
pub const AA_TEXT: f64 = 4.5;
pub const AA_UI: f64 = 3.0;

impl Theme {
    /// Every theme name: cascivo order, then [`EXTRA`].
    pub fn names() -> impl Iterator<Item = &'static str> {
        PALETTES.iter().chain(EXTRA).map(|(n, _)| *n)
    }

    pub fn named(name: &str) -> Option<Theme> {
        let (n, cols) = PALETTES.iter().chain(EXTRA).find(|(n, _)| *n == name)?;
        let colors = cols.map(rgba);
        let (font, font_size, radius, look) = STYLES
            .iter()
            .find(|s| s.0 == *n)
            .map_or(("sans-serif", 15.0, 12.0, Look::Card), |s| {
                (s.1, s.2, s.3, s.4)
            });
        Some(Theme {
            name: (*n).to_string(),
            dark: luma(colors[0]) < 0.5,
            colors,
            font: font.into(),
            font_size,
            radius,
            density: Density::Normal,
            opacity: 1.0,
            look,
        })
    }

    /// The default dark theme (`kaihuman`).
    pub fn dark() -> Theme {
        Theme::named(cfg::DEFAULT_DARK).expect("dark palette")
    }

    /// cascivo `light`.
    pub fn light() -> Theme {
        Theme::named(cfg::DEFAULT_LIGHT).expect("light palette")
    }

    /// `palette.toml` `theme` → theme + problems (unknown name, rejected overrides).
    /// `system_dark` is asked only for `auto`.
    pub fn from_setting(
        setting: Option<&ThemeSetting>,
        system_dark: impl FnOnce() -> Option<bool>,
    ) -> (Theme, Vec<String>) {
        Theme::from_setting_in(setting, system_dark, || None)
    }

    /// The same, with what `cospace` asks for the look of the desktop, asked only for that theme.
    pub fn from_setting_in(
        setting: Option<&ThemeSetting>,
        system_dark: impl FnOnce() -> Option<bool>,
        desktop: impl FnOnce() -> Option<cfg::Desktop>,
    ) -> (Theme, Vec<String>) {
        let names: Vec<&str> = Theme::names().collect();
        let (name, mut problems) = cfg::pick_name(setting, &names, system_dark);
        let mut t = Theme::named(&name).unwrap_or_else(Theme::dark);
        if name == cfg::COSPACE
            && let Some(its) = desktop()
        {
            t.dark = luma(its.colors[0]) < 0.5;
            (t.colors, t.radius) = (its.colors, its.radius);
        }
        if let Some(map) = setting.and_then(ThemeSetting::overrides) {
            let (o, p) = cfg::parse_overrides(map);
            problems.extend(p);
            for (tok, c) in &o.colors {
                if let Some(i) = COLOR_TOKENS.iter().position(|x| x == tok) {
                    t.colors[i] = *c;
                }
            }
            if o.colors.contains_key("bg") {
                t.dark = luma(t.colors[0]) < 0.5;
            }
            t.font = o.font.unwrap_or(t.font);
            t.font_size = o.font_size.unwrap_or(t.font_size);
            t.radius = o.radius.unwrap_or(t.radius);
            t.density = o.density.unwrap_or(t.density);
            t.opacity = o.opacity.unwrap_or(t.opacity);
            t.look = o.look.unwrap_or(t.look);
        }
        (t, problems)
    }

    pub fn color(&self, token: &str) -> Option<[u8; 4]> {
        COLOR_TOKENS
            .iter()
            .position(|t| *t == token)
            .map(|i| self.colors[i])
    }

    /// Sizes for this density and font size.
    pub fn metrics(&self) -> Metrics {
        let (bar_h, foot_h, row, sec, list_pad, ico) = match self.density {
            Density::Compact => (46.0, 28.0, 36.0, 22.0, 6.0, 20.0),
            Density::Normal => (56.0, 32.0, 44.0, 24.0, 9.0, 24.0),
            Density::Comfortable => (62.0, 34.0, 52.0, 28.0, 12.0, 28.0),
        };
        let k = self.font_size / 15.0;
        // bar and footer follow the font size at half rate (15 px: unchanged)
        let half = 0.5 + 0.5 * k;
        let (bar_h, foot_h) = (even(bar_h * half), even(foot_h * half));
        let row_h = even(row * k);
        let list_h = PANEL_H as f32 - bar_h - foot_h - 2.0 - 2.0 * list_pad;
        Metrics {
            bar_h,
            foot_h,
            row_h,
            sec_h: even(sec * k),
            list_pad,
            list_h,
            in_lh: even(self.font_size * 1.2 * 1.35),
            ico: even(ico * k).min(row_h - 8.0),
            page: ((list_h / row_h) as usize).max(1),
        }
    }

    /// Horizontal padding of the list (`--list-x`): flat rows run full bleed.
    pub fn list_x(&self) -> f32 {
        match self.look {
            Look::Card => 8.0,
            Look::Flat => 0.0,
        }
    }

    /// Horizontal padding inside a row (`--row-pad-x`).
    pub fn row_pad_x(&self) -> f32 {
        match (self.look, self.density) {
            (Look::Flat, _) => 16.0,
            (Look::Card, Density::Comfortable) => 12.0,
            (Look::Card, _) => 10.0,
        }
    }

    /// Row width not available to the text column: list and row padding, the icon tile (card)
    /// and some slack. The ellipsis budget (`ellipsis::Fit`) starts from this.
    pub fn row_chrome(&self) -> f32 {
        let tile = match self.look {
            Look::Card => self.metrics().ico + 12.0,
            Look::Flat => 0.0,
        };
        2.0 * (self.list_x() + self.row_pad_x()) + tile + 6.0
    }

    /// Derived tokens (design plan 2.3).
    pub fn derived(&self) -> Derived {
        let c = |t: &str| self.color(t).unwrap_or([0, 0, 0, 255]);
        let (bg, sel, fg, s1, s2) = (
            c("bg"),
            c("selection"),
            c("fg"),
            c("surface"),
            c("surface2"),
        );
        let tone = |t: &str| ensure(c(t), fg, &[s2, bg, s1, sel], AA_TEXT);
        Derived {
            accent_t: ensure(c("accent"), fg, &[bg, s2], AA_TEXT),
            accent_ts: ensure(c("accent"), fg, &[sel], AA_TEXT),
            dim_s: ensure(c("muted"), fg, &[sel], AA_TEXT),
            dim_k: ensure(c("muted"), fg, &[s2], AA_TEXT),
            dim: ensure(c("muted"), fg, &[bg, s1], AA_TEXT),
            ok_t: tone("success"),
            warn_t: tone("warning"),
            bad_t: tone("danger"),
            info_t: tone("info"),
            mark: ensure(c("focus"), fg, &[bg, sel], AA_UI),
            hov: hover_fill(bg, sel, fg),
        }
    }

    /// `:root` custom properties: one per color token (`--c-<token>`), the short names the rules
    /// use, and the style tokens.
    pub fn vars(&self) -> String {
        let c = |t: &str| self.color(t).unwrap_or([0, 0, 0, 255]);
        let d = self.derived();
        let mut v = String::with_capacity(1400);
        for t in COLOR_TOKENS {
            v.push_str(&format!("--c-{}:{};", t.replace('_', "-"), hex(c(t))));
        }
        let m = self.metrics();
        let (bar, foot) = (m.bar_h, m.foot_h);
        let pad = match self.density {
            Density::Compact => 12,
            Density::Normal => 16,
            Density::Comfortable => 20,
        };
        v.push_str(&format!(
            "--bg:{};--panel:{};--bg2:{};--sel:{};--fg:{};--dim:{};--line:{};--accent:{};\
--accent-fg:{};--ok:{};--warn:{};--bad:{};--info:{};--focus:{};--hit:{};--hitc:{};\
--radius:{}px;--font:{};--fs:{}px;--bar-h:{bar}px;--foot-h:{foot}px;--pad:{pad}px;",
            hex(c("bg")),
            alpha(c("bg"), self.opacity),
            hex(c("surface2")),
            hex(c("selection")),
            hex(c("fg")),
            hex(d.dim),
            hex(c("border")),
            hex(c("accent")),
            hex(c("accent_fg")),
            hex(c("success")),
            hex(c("warning")),
            hex(c("danger")),
            hex(c("info")),
            hex(c("focus")),
            alpha(c("warning"), 0.28),
            alpha(c("warning"), 0.6),
            self.radius,
            self.font,
            self.font_size,
        ));
        v.push_str(&format!(
            "--accent-t:{};--accent-ts:{};--dim-s:{};--dim-k:{};--ok-t:{};--warn-t:{};--bad-t:{};\
--info-t:{};--mark:{};--edge:{};--hov:{};--scrim:{};--foot-bg:{};",
            hex(d.accent_t),
            hex(d.accent_ts),
            hex(d.dim_s),
            hex(d.dim_k),
            hex(d.ok_t),
            hex(d.warn_t),
            hex(d.bad_t),
            hex(d.info_t),
            hex(d.mark),
            hex(c("border_strong")),
            hex(d.hov),
            alpha(c("bg"), 0.55),
            hex(c("surface")),
        ));
        let fs = self.font_size;
        let r = self.radius;
        let px = |x: f32| format!("{x}px");
        // flat: the original's 13 / 11 / 10 steps (one weight, size carries the hierarchy)
        let (xs, sm) = match self.look {
            Look::Card => ((fs - 4.0).max(10.0), (fs - 3.0).max(10.0)),
            Look::Flat => ((fs - 3.0).max(10.0), (fs - 2.0).max(10.0)),
        };
        v.push_str(&format!(
            "--list-x:{};--w-title:{};",
            px(self.list_x()),
            if self.look == Look::Flat { 400 } else { 500 }
        ));
        v.push_str(&format!(
            "--t-xs:{};--t-sm:{};--t-md:{};--t-lg:{};--t-xl:{};--t-in:{};--in-lh:{};--t-body:{};\
--row-h:{};--main-h:{};--sec-h:{};--list-pad:{};--list-h:{};--ico:{};--row-pad-x:{};\
--r-row:{};--r-ctl:{};--r-key:{};--r-pill:{};--r-in:{};",
            px(xs),
            px(sm),
            px(fs - 2.0),
            px(fs),
            px(fs + 1.0),
            px((fs * 1.2).round()),
            px(m.in_lh),
            px(fs - 1.0),
            px(m.row_h),
            px(m.row_h - 2.0),
            px(m.sec_h),
            px(m.list_pad),
            px(m.list_h),
            px(m.ico),
            px(self.row_pad_x()),
            px(r.min(8.0)),
            px(r.min(6.0)),
            px(r.min(4.0)),
            px(if r == 0.0 { 0.0 } else { 9.0 }),
            px((r - 1.0).max(0.0)),
        ));
        v
    }
}

/// Row rules shared by the palette list and the editor's switcher overlay ([`super::rows::ROW_HTML`]).
pub fn row_css(theme: &Theme) -> String {
    let mut s = String::from(
        r#"
.row{box-sizing:border-box}
.row .sec{box-sizing:border-box;display:flex;flex-direction:row;height:var(--sec-h);line-height:var(--sec-h);padding:0 var(--row-pad-x);font-size:var(--t-xs);font-weight:500;letter-spacing:0.1em;color:var(--dim);text-transform:uppercase;white-space:nowrap;overflow:hidden}
.row .sec.off{display:none}
.row .sn{flex:1;min-width:0;overflow:hidden}
.row .sc{flex:none;letter-spacing:0}
.row .sc.off{display:none}
.row .mtr{flex:none;position:relative;width:64px;height:6px;margin-left:12px;border-radius:var(--r-key);background:var(--edge);overflow:hidden}
.row .mtr.off{display:none}
.row .mf{position:absolute;left:0;top:0;height:100%;background:var(--mark)}
.mf.ok{background:var(--ok-t)}.mf.warn{background:var(--warn-t)}.mf.bad{background:var(--bad-t)}.mf.info{background:var(--info-t)}
.row .mk{position:absolute;top:0;width:2px;height:100%;margin-left:-1px;background:var(--fg)}
.row .mk.off{display:none}
.row .main{box-sizing:border-box;position:relative;display:flex;flex-direction:row;align-items:center;height:var(--main-h);margin:1px 0;padding:0 var(--row-pad-x);border-radius:var(--r-row)}
.row .main.sel{background:var(--sel)}
.row .bar{position:absolute;left:0;top:25%;width:3px;height:50%;border-radius:2px}
.row .main.sel .bar{background:var(--mark)}
.row .ico{flex:none;box-sizing:border-box;width:var(--ico);height:var(--ico);line-height:var(--ico);margin-right:12px;border-radius:var(--r-ctl);background:var(--bg2);color:var(--dim-k);font-size:var(--t-sm);font-weight:600;text-align:center;overflow:hidden;white-space:nowrap}
.row .main.sel .ico{color:var(--accent-t)}
.row.bad .ico,.row.bad .main.sel .ico{color:var(--bad-t)}
.row .dot{flex:none;width:7px;height:7px;margin-right:9px;border-radius:50%}
.row .dot.off{display:none}
.dot.ok{background:var(--ok-t)}.dot.warn{background:var(--warn-t)}.dot.bad{background:var(--bad-t)}.dot.info{background:var(--info-t)}
.row .col{flex:1;min-width:0;display:flex;flex-direction:column;justify-content:center;overflow:hidden}
.row .t{white-space:nowrap;overflow:hidden;font-size:var(--t-lg);font-weight:var(--w-title)}
.row .t b{color:var(--accent-t);font-weight:600}
.row .main.sel .t b{color:var(--accent-ts)}
.row .s{margin-top:1px;font-size:var(--t-sm);color:var(--dim);white-space:nowrap;overflow:hidden}
.row .main.sel .s{color:var(--dim-s)}
.row.bad .t{color:var(--bad-t)}
.row .bdg{flex:none;height:18px;line-height:18px;padding:0 7px;margin-left:8px;border-radius:var(--r-pill);background:var(--bg2);font-size:var(--t-xs);font-weight:600;white-space:nowrap}
.bdg.ok{color:var(--ok-t)}.bdg.warn{color:var(--warn-t)}.bdg.bad{color:var(--bad-t)}.bdg.info{color:var(--info-t)}
.row .hint{flex:none;display:flex;flex-direction:row;align-items:center;margin-left:10px;font-size:var(--t-sm);color:var(--dim-s);white-space:nowrap}
.kc{box-sizing:border-box;height:18px;line-height:16px;min-width:18px;padding:0 4px;margin-left:4px;border:1px solid var(--edge);border-radius:var(--r-key);background:var(--bg2);color:var(--dim-k);font-size:var(--t-xs);font-weight:400;text-align:center;white-space:nowrap}
.row .chev{flex:none;color:var(--dim);margin-left:8px}
.row .main.sel .chev{color:var(--dim-s)}
"#,
    );
    if theme.density == Density::Compact {
        // Compact: the hint label is dropped, the keycap stays.
        s.push_str(".row .hl{display:none}\n");
    }
    if theme.look == Look::Flat {
        // Flat (kaihuman): full-height 2 px bar at the panel edge, no icon tiles, keycaps
        // outlined only.
        s.push_str(
            ".row .bar{top:0;width:2px;height:100%;border-radius:0}\n\
.row .ico{display:none}\n\
.kc{background:transparent}\n",
        );
    }
    s
}

/// Panel rules only the flat look adds (after the shared ones, so they win).
const FLAT_CSS: &str = r#"
#chip{height:auto;line-height:normal;background:transparent;padding:0;margin-right:8px;border-radius:0;font-size:var(--t-xs);font-weight:400;letter-spacing:0.12em;text-transform:uppercase}
#csep{display:inline;flex:none;margin-right:10px;color:var(--dim)}
#csep.off{display:none}
.sk .ico,#e-ico{display:none}
#empty{padding:16px var(--pad);align-items:flex-start}
#e-t{margin-top:0;font-size:var(--t-lg);font-weight:400;color:var(--dim)}
#p-title,#d-title,#pv-title{font-size:var(--t-lg)}
"#;

pub fn css(theme: &Theme) -> String {
    format!(
        ":root{{{}}}\n{}{}{}",
        theme.vars(),
        r#"
html,body{margin:0;padding:0;background:transparent;font-family:var(--font);font-size:var(--fs);color:var(--fg)}
.off{display:none !important}
#panel{box-sizing:border-box;width:720px;height:460px;margin:0;background:var(--panel);border:1px solid var(--edge);border-radius:var(--radius);overflow:hidden;display:flex;flex-direction:column}
#bar{flex:none;position:relative;display:flex;flex-direction:row;align-items:center;height:var(--bar-h);padding:0 16px;border-bottom:1px solid var(--line);font-size:var(--t-in);white-space:nowrap;overflow:hidden}
#chip{flex:none;height:24px;line-height:24px;padding:0 8px;margin-right:10px;border-radius:var(--r-ctl);background:var(--bg2);color:var(--accent-t);font-size:var(--t-sm);font-weight:600;max-width:300px;overflow:hidden;white-space:nowrap}
#csep{display:none}
#in{flex:1;min-width:0;position:relative;height:var(--in-lh);line-height:var(--in-lh);margin-right:84px;overflow:hidden}
#txt{position:relative;top:0;white-space:pre-wrap;overflow-wrap:anywhere}
#caret{position:absolute;left:0;top:0;width:2px;height:var(--in-lh);background:var(--mark)}
#ph{position:absolute;left:4px;top:0;right:0;color:var(--dim);overflow:hidden}
#bar.ml{align-items:flex-start}
#bar.ml #chip,#bar.ml #csep{height:var(--in-lh);line-height:var(--in-lh)}
#cnt{position:absolute;right:16px;top:0;height:var(--bar-h);line-height:var(--bar-h);font-size:var(--t-sm);color:var(--dim)}
#body{flex:1;position:relative;overflow:hidden}
#v-list{padding:var(--list-pad) var(--list-x)}
#empty{padding-top:96px;display:flex;flex-direction:column;align-items:center}
#empty.off{display:none}
#e-ico{box-sizing:border-box;width:40px;height:40px;line-height:40px;border-radius:var(--r-row);background:var(--bg2);color:var(--dim-k);font-size:var(--t-lg);font-weight:600;text-align:center}
#e-t{margin-top:12px;font-size:var(--t-lg);font-weight:500}
#e-s{margin-top:4px;font-size:var(--t-sm);color:var(--dim)}
#skel{padding:var(--list-pad) var(--list-x)}
.sk{box-sizing:border-box;display:flex;flex-direction:row;align-items:center;height:var(--main-h);margin:1px 0;padding:0 var(--row-pad-x)}
.sk .ico{flex:none;width:var(--ico);height:var(--ico);margin-right:12px;border-radius:var(--r-ctl);background:var(--bg2)}
.sk .b1{height:10px;width:40%;border-radius:var(--r-key);background:var(--bg2)}
.sk .b2{height:8px;width:60%;margin-top:7px;border-radius:var(--r-key);background:var(--bg2)}
.sk .col{flex:1;display:flex;flex-direction:column}
.pane{padding:14px 22px}
#p-title,#d-title{font-size:var(--t-xl);font-weight:600;margin-bottom:6px}
#d-meta{font-size:var(--t-sm);color:var(--dim);margin-bottom:8px}
#p-label{margin:10px 0;font-size:var(--t-lg);color:var(--fg)}
#p-err{color:var(--bad-t);font-size:var(--t-sm);margin-bottom:8px}
.ch{box-sizing:border-box;position:relative;padding:0 10px;height:36px;line-height:36px;border-radius:var(--r-row);font-size:var(--t-lg);white-space:nowrap;overflow:hidden}
.ch.sel{background:var(--sel)}
.ch .bar{position:absolute;left:0;top:25%;width:3px;height:50%;border-radius:2px}
.ch.sel .bar{background:var(--mark)}
#d-body{overflow:hidden;line-height:1.5;font-size:var(--t-body)}
#d-body h1,#d-body h2,#d-body h3{margin:10px 0 4px;font-size:var(--t-xl);font-weight:600}
#d-body h1,#d-body h2{color:var(--accent-t)}
#d-body p{margin:6px 0}
#d-body code{font-family:monospace;font-size:var(--t-md);background:var(--bg2);border-radius:var(--r-key);padding:0 4px}
#d-body a{color:var(--accent-t)}
#d-body.plain{white-space:pre-wrap}
#d-body strong{font-weight:600}
#d-body pre{margin:6px 0;padding:6px 8px;font-family:monospace;font-size:var(--t-md);line-height:1.4;white-space:pre;overflow:hidden;background:var(--bg2);border-radius:var(--r-ctl)}
#d-body blockquote{margin:6px 0;padding:0 0 0 10px;border-left:2px solid var(--mark);color:var(--dim)}
#d-body hr{height:0;margin:8px 0;border:none;border-top:1px solid var(--line)}
#d-body ul,#d-body ol{margin:4px 0;padding-left:20px}
#d-body .kv{display:flex;flex-direction:row;height:24px;line-height:24px;border-bottom:1px solid var(--line)}
#d-body .kv .k{flex:none;width:90px;color:var(--dim);font-size:var(--t-sm)}
#d-body .kv .v{flex:1;white-space:nowrap;overflow:hidden}
#foot{flex:none;box-sizing:border-box;display:flex;flex-direction:row;align-items:center;height:var(--foot-h);padding:0 var(--pad);border-top:1px solid var(--line);background:var(--foot-bg);border-radius:0 0 var(--r-in) var(--r-in);font-size:var(--t-sm);color:var(--dim);white-space:nowrap;overflow:hidden}
#toast.ok{color:var(--ok-t)}#toast.warn{color:var(--warn-t)}#toast.bad{color:var(--bad-t)}#toast.info{color:var(--info-t)}
#fh{margin-left:auto;display:flex;flex-direction:row;align-items:center}
.fh{display:flex;flex-direction:row;align-items:center;margin-left:14px;color:var(--dim);font-weight:400}
.fh .kc{margin-left:6px}
.fh .kc + .kc{margin-left:3px}
#fsep{width:1px;height:14px;margin-left:14px;background:var(--edge)}
.fa{display:flex;flex-direction:row;align-items:center;margin-left:14px;color:var(--dim);font-weight:400}
.fa .kc{margin-left:6px}
.fa .kc + .kc{margin-left:3px}
.meas{position:absolute;left:0;top:0;visibility:hidden;white-space:nowrap}
#meas-t{font-size:var(--t-lg);font-weight:var(--w-title)}
#meas-s{font-size:var(--t-sm)}
.row .main.hov{background:var(--hov)}
.row .main.sel,.row .main.sel.hov{background:var(--sel)}
#body.split #v-list,#body.split #empty,#body.split #skel{box-sizing:border-box;width:328px}
#v-prev{position:absolute;left:328px;top:0;right:0;bottom:0;box-sizing:border-box;padding:14px 18px;border-left:1px solid var(--line);overflow:hidden}
#v-prev.off{display:none}
#pv-body img.pimg{display:block;max-width:100%;max-height:220px;margin:0 0 10px 0}
#v-prev.stale{color:var(--dim)}
#pv-title{font-size:var(--t-xl);font-weight:600;margin-bottom:6px;white-space:nowrap;overflow:hidden}
#pv-body{overflow:hidden;line-height:1.5;font-size:var(--t-body)}
#pv-body h1,#pv-body h2,#pv-body h3{margin:10px 0 4px;font-size:var(--t-xl);font-weight:600}
#pv-body h1,#pv-body h2{color:var(--accent-t)}
#v-prev.stale #pv-body h1,#v-prev.stale #pv-body h2{color:var(--dim)}
#pv-body p{margin:6px 0}
#pv-body code{font-family:monospace;font-size:var(--t-md);background:var(--bg2);border-radius:var(--r-key);padding:0 4px}
#pv-body a{color:var(--accent-t)}
#pv-body.plain{white-space:pre-wrap}
#pv-body strong{font-weight:600}
#pv-body pre{margin:6px 0;padding:6px 8px;font-family:monospace;font-size:var(--t-md);line-height:1.4;white-space:pre;overflow:hidden;background:var(--bg2);border-radius:var(--r-ctl)}
#pv-body blockquote{margin:6px 0;padding:0 0 0 10px;border-left:2px solid var(--mark);color:var(--dim)}
#pv-body hr{height:0;margin:8px 0;border:none;border-top:1px solid var(--line)}
#pv-body ul,#pv-body ol{margin:4px 0;padding-left:20px}
.kv{display:flex;flex-direction:row;height:24px;line-height:24px;border-bottom:1px solid var(--line)}
.kv .k{flex:none;width:90px;color:var(--dim);font-size:var(--t-sm)}
.kv .v{flex:1;white-space:nowrap;overflow:hidden}
#scrim{position:absolute;left:0;top:0;right:0;bottom:0;background:var(--scrim)}
#scrim.off{display:none}
#actions{position:absolute;right:8px;bottom:8px;width:300px;box-sizing:border-box;padding:6px;background:var(--foot-bg);border:1px solid var(--edge);border-radius:min(var(--radius),10px);display:flex;flex-direction:column}
#actions.off{display:none}
#a-title{padding:4px 8px 6px;font-size:var(--t-xs);font-weight:600;color:var(--dim);white-space:nowrap;overflow:hidden}
.ar{box-sizing:border-box;display:flex;flex-direction:row;align-items:center;height:32px;padding:0 8px;border-radius:var(--r-ctl);font-size:var(--t-md);white-space:nowrap;overflow:hidden}
.ar .at{flex:1;min-width:0;overflow:hidden}
.ar.hov{background:var(--hov)}
.ar.sel,.ar.sel.hov{background:var(--sel)}
.ar.bad .at{color:var(--bad-t)}
.ar.dsep{border-top:1px solid var(--line)}
#a-none{height:32px;line-height:32px;padding:0 8px;font-size:var(--t-md);color:var(--dim)}
#a-filter{display:flex;flex-direction:row;align-items:center;height:30px;margin-top:6px;padding:0 8px;border-top:1px solid var(--line);font-size:var(--t-md);white-space:nowrap;overflow:hidden}
#a-pre{white-space:pre}
#a-caret{flex:none;width:2px;height:18px;background:var(--mark)}
#a-ph{color:var(--dim);margin-left:2px}
"#,
        row_css(theme),
        if theme.look == Look::Flat {
            FLAT_CSS
        } else {
            ""
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use palette_core::settings::Settings;

    fn from(toml: &str) -> (Theme, Vec<String>) {
        let s = Settings::parse(toml).unwrap();
        Theme::from_setting(s.theme.as_ref(), || Some(false))
    }

    #[test]
    fn palettes_match_cascivo_tui() {
        let names: Vec<&str> = PALETTES.iter().map(|(n, _)| *n).collect();
        assert_eq!(names, cascivo_tui::Theme::names());
        // The palette's own themes come after, named in palette-core.
        let extra: Vec<&str> = EXTRA.iter().map(|(n, _)| *n).collect();
        assert_eq!(extra, palette_core::theme::EXTRA_THEMES);
        assert_eq!(Theme::names().count(), 14);
        for (name, cols) in PALETTES {
            let t = cascivo_tui::Theme::by_name(name).unwrap();
            for (i, role) in cascivo_tui::Role::ALL.iter().enumerate() {
                let c = cols[i];
                let want = format!("Rgb({}, {}, {})", c >> 16, (c >> 8) & 255, c & 255);
                assert_eq!(format!("{:?}", t.color(*role)), want, "{name} {i}");
            }
        }
    }

    #[test]
    fn every_theme_builds_css_and_dark_light_split() {
        let mut dark = 0;
        for n in Theme::names() {
            let t = Theme::named(n).unwrap();
            let css = css(&t);
            assert!(
                css.contains("--accent:#") && css.contains("--c-selection:#"),
                "{n}"
            );
            dark += usize::from(t.dark);
        }
        assert!(dark >= 3 && dark < Theme::names().count(), "{dark}");
        assert!(Theme::dark().dark && !Theme::light().dark);
        assert_eq!(Theme::default(), Theme::dark());
        assert_eq!(Theme::dark().name, "kaihuman");
    }

    #[test]
    fn kaihuman_default_style_and_colors() {
        let t = Theme::default();
        assert_eq!(t.name, "kaihuman");
        assert_eq!(
            (t.font.as_str(), t.font_size, t.radius, t.look),
            ("monospace", 13.0, 0.0, Look::Flat)
        );
        assert_eq!(t.color("accent"), Some([0x7d, 0xd3, 0xa7, 255]));
        assert_eq!(t.color("selection"), Some([0x17, 0x17, 0x17, 255]));
        // The cascivo themes keep the card look.
        let d = Theme::named("dark").unwrap();
        assert_eq!(
            (d.font.as_str(), d.font_size, d.radius, d.look),
            ("sans-serif", 15.0, 12.0, Look::Card)
        );
        // The original colours read as they are: `ensure` changes none of them.
        let dd = t.derived();
        assert_eq!(dd.accent_t, t.color("accent").unwrap());
        assert_eq!(dd.dim, t.color("muted").unwrap());
        assert_eq!(dd.mark, t.color("focus").unwrap());
        // `look` override both ways; a radius override alone keeps the look.
        let (t, p) = from("[theme]\nname = \"kaihuman\"\n[theme.overrides]\nlook = \"card\"\n");
        assert!(p.is_empty(), "{p:?}");
        assert_eq!(t.look, Look::Card);
        let (t, _) = from("[theme]\nname = \"dark\"\n[theme.overrides]\nradius = 0\n");
        assert_eq!(t.look, Look::Card);
        let (t, _) = from("[theme]\nname = \"dark\"\n[theme.overrides]\nlook = \"flat\"\n");
        assert!(css(&t).contains("--list-x:0px") && css(&t).contains(".row .ico{display:none}"));
        assert!(!css(&Theme::named("dark").unwrap()).contains(".row .ico{display:none}"));
    }

    #[test]
    fn hover_fill_stays_below_a_faint_selection() {
        // kaihuman: fg mix would be brighter than the #171717 selection.
        let t = Theme::default();
        let (bg, sel) = (t.color("bg").unwrap(), t.color("selection").unwrap());
        let hov = t.derived().hov;
        assert!(
            luminance(hov) > luminance(bg) && luminance(hov) < luminance(sel),
            "{hov:?}"
        );
        // In every theme the hover fill shows but never outshines the selection.
        let mut changed = Vec::new();
        for n in Theme::names() {
            let t = Theme::named(n).unwrap();
            let c = |x: &str| t.color(x).unwrap();
            let h = t.derived().hov;
            assert!(h != c("bg"), "{n}");
            assert!(ratio(h, c("bg")) < ratio(c("selection"), c("bg")), "{n}");
            if h != mix(c("bg"), c("fg"), 0.06) {
                changed.push(n);
            }
        }
        assert_eq!(changed, ["brutalist", "kaihuman"]);
    }

    #[test]
    fn metrics_bar_and_footer_follow_the_font_size() {
        let k = Theme::default().metrics();
        assert_eq!(
            (k.bar_h, k.foot_h, k.row_h, k.sec_h, k.list_h, k.page),
            (52.0, 30.0, 38.0, 20.0, 358.0, 9)
        );
        let d = Theme::named("dark").unwrap().metrics();
        assert_eq!((d.bar_h, d.foot_h, d.row_h, d.page), (56.0, 32.0, 44.0, 8));
    }

    /// Every text pair the CSS uses, per theme (design plan 2.3 contract).
    fn contract(t: &Theme) -> Vec<String> {
        let c = |n: &str| t.color(n).unwrap();
        let d = t.derived();
        let (bg, sel, s1, s2, fg) = (
            c("bg"),
            c("selection"),
            c("surface"),
            c("surface2"),
            c("fg"),
        );
        let text = [
            ("fg/bg", fg, bg),
            ("fg/sel", fg, sel),
            ("fg/surface", fg, s1),
            ("fg/bg2", fg, s2),
            ("dim/bg", d.dim, bg),
            ("dim/surface", d.dim, s1),
            ("dim-s/sel", d.dim_s, sel),
            ("dim-k/bg2", d.dim_k, s2),
            ("accent-t/bg", d.accent_t, bg),
            ("accent-t/bg2", d.accent_t, s2),
            ("accent-ts/sel", d.accent_ts, sel),
            ("ok-t/bg2", d.ok_t, s2),
            ("warn-t/bg2", d.warn_t, s2),
            ("bad-t/bg2", d.bad_t, s2),
            ("info-t/bg2", d.info_t, s2),
            ("ok-t/surface", d.ok_t, s1),
            ("warn-t/surface", d.warn_t, s1),
            ("bad-t/surface", d.bad_t, s1),
            ("info-t/surface", d.info_t, s1),
            ("bad-t/bg", d.bad_t, bg),
            ("info-t/bg", d.info_t, bg),
            ("ok-t/bg", d.ok_t, bg),
            ("bad-t/sel", d.bad_t, sel),
        ];
        let ui = [("mark/bg", d.mark, bg), ("mark/sel", d.mark, sel)];
        let mut bad = Vec::new();
        for (n, a, b) in text {
            let r = ratio(a, b);
            if r < AA_TEXT {
                bad.push(format!("{} {n} {r:.2}", t.name));
            }
        }
        for (n, a, b) in ui {
            let r = ratio(a, b);
            if r < AA_UI {
                bad.push(format!("{} {n} {r:.2}", t.name));
            }
        }
        bad
    }

    #[test]
    fn wcag_ratio_mix_ensure_table() {
        let (k, w) = ([0, 0, 0, 255], [255, 255, 255, 255]);
        assert!((ratio(k, w) - 21.0).abs() < 1e-9);
        assert!((ratio(w, w) - 1.0).abs() < 1e-9);
        assert!((ratio([0x77, 0x77, 0x77, 255], w) - 4.48).abs() < 0.01);
        assert_eq!(mix(k, w, 0.0), k);
        assert_eq!(mix(k, w, 1.0), w);
        assert_eq!(mix(k, w, 0.5), [128, 128, 128, 255]);
        // Already readable: unchanged. Yellow on white: darkened toward black text.
        assert_eq!(ensure(k, k, &[w], 4.5), k);
        let y = ensure([0xeb, 0xdd, 0, 255], k, &[w], 4.5);
        assert!(ratio(y, w) >= 4.5 && y != [0xeb, 0xdd, 0, 255], "{y:?}");
        // `toward` too weak: falls back to the stronger of black/white.
        let g = ensure([0x80, 0x80, 0x80, 255], [0x90, 0x90, 0x90, 255], &[k], 4.5);
        assert!(ratio(g, k) >= 4.5, "{g:?}");
    }

    #[test]
    fn contrast_contract_all_themes() {
        let mut bad = Vec::new();
        for n in Theme::names() {
            bad.extend(contract(&Theme::named(n).unwrap()));
        }
        assert_eq!(Theme::names().count(), 14);
        // Light colors of cospace, and an override on top of them.
        let json = r##"{"colors":{"background":"#f8f4e3","foreground":"#0c0b07","accent":"#0060c2",
            "green":"#067132","orange":"#a54b00","red":"#bb061e","blue":"#0060c2"}}"##;
        let setting = palette_core::settings::Settings::parse(
            "[theme]\nname = \"cospace\"\n[theme.overrides]\naccent = \"#a54b00\"\n",
        );
        let setting = setting.unwrap().theme;
        let desktop = || cfg::cospace(json);
        let (t, p) = Theme::from_setting_in(setting.as_ref(), || None, desktop);
        assert!(p.is_empty() && !t.dark, "{p:?}");
        assert_eq!(t.color("bg"), Some([0xec, 0xe8, 0xd8, 255]));
        assert_eq!(t.color("accent"), Some([0xa5, 0x4b, 0x00, 255]));
        bad.extend(contract(&t));
        // An override that fails as text is made readable too.
        let (t, p) = from(
            "[theme]\nname = \"light\"\n[theme.overrides]\naccent = \"#ffff00\"\nselection = \"#ffe0f0\"\nmuted = \"#cccccc\"\n",
        );
        assert!(p.is_empty(), "{p:?}");
        bad.extend(contract(&t));
        assert!(bad.is_empty(), "{bad:#?}");
    }

    #[test]
    fn vars_carry_derived_tokens() {
        let v = Theme::named("brutalist").unwrap().vars();
        for name in palette_core::theme::DERIVED_TOKENS {
            assert!(v.contains(&format!("--{name}:#")), "{name}: {v}");
        }
        // Brutalist yellow accent is not readable on cream: the text variant differs.
        assert!(!v.contains("--accent-t:#ebdd00"), "{v}");
        assert!(v.contains("--accent:#ebdd00"), "{v}");
    }

    #[test]
    fn overrides_merge_and_fallback() {
        let (t, p) = from(
            "[theme]\nname = \"midnight\"\n[theme.overrides]\naccent = \"#ff8800\"\nradius = 4\nfont = \"Inter\"\nfont_size = 13\ndensity = \"compact\"\nopacity = 0.85\n",
        );
        assert!(p.is_empty(), "{p:?}");
        assert_eq!(t.name, "midnight");
        assert_eq!(t.color("accent"), Some([255, 136, 0, 255]));
        let v = t.vars();
        for want in [
            "--accent:#ff8800",
            "--radius:4px",
            "--font:Inter",
            "--fs:13px",
            "--bar-h:42px",
        ] {
            assert!(v.contains(want), "{want}: {v}");
        }
        // Opacity only on the panel background (alpha 0.85 * 255 = 217 = d9).
        assert!(v.contains("--panel:#") && v.contains("d9;"), "{v}");
        // A light bg override makes the scheme light.
        let (t, _) = from("[theme]\nname = \"dark\"\n[theme.overrides]\nbg = \"#ffffff\"\n");
        assert!(!t.dark);
        // Unknown name: default + problem; rejected override: problem, rest applies.
        let (t, p) = from("[theme]\nname = \"neon\"\n[theme.overrides]\nfg = \"x}\"\nradius = 2\n");
        assert_eq!((t.name.as_str(), t.radius), ("kaihuman", 2.0));
        assert_eq!(p.len(), 2, "{p:?}");
        // auto follows the probe.
        assert_eq!(from("theme = \"auto\"").0.name, "light");
        assert_eq!(from("").0, Theme::dark());
    }
}
