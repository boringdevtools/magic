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
/// Row heights in CSS px; `rows::window` uses the same numbers.
pub const ROW_H: f32 = 44.0;
pub const SECTION_H: f32 = 22.0;
/// Height of the list area (8 plain rows).
pub const LIST_H: f32 = 352.0;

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

impl Theme {
    /// Every theme name, cascivo order.
    pub fn names() -> impl Iterator<Item = &'static str> {
        PALETTES.iter().map(|(n, _)| *n)
    }

    pub fn named(name: &str) -> Option<Theme> {
        let (n, cols) = PALETTES.iter().find(|(n, _)| *n == name)?;
        let colors = cols.map(rgba);
        Some(Theme {
            name: (*n).to_string(),
            dark: luma(colors[0]) < 0.5,
            colors,
            font: "sans-serif".into(),
            font_size: 15.0,
            radius: 12.0,
            density: Density::Normal,
            opacity: 1.0,
        })
    }

    /// cascivo `dark` (the default).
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
        let names: Vec<&str> = Theme::names().collect();
        let (name, mut problems) = cfg::pick_name(setting, &names, system_dark);
        let mut t = Theme::named(&name).unwrap_or_else(Theme::dark);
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
        }
        (t, problems)
    }

    pub fn color(&self, token: &str) -> Option<[u8; 4]> {
        COLOR_TOKENS
            .iter()
            .position(|t| *t == token)
            .map(|i| self.colors[i])
    }

    /// `:root` custom properties: one per color token (`--c-<token>`), the short names the rules
    /// use, and the style tokens.
    pub fn vars(&self) -> String {
        let c = |t: &str| self.color(t).unwrap_or([0, 0, 0, 255]);
        let mut v = String::with_capacity(900);
        for t in COLOR_TOKENS {
            v.push_str(&format!("--c-{}:{};", t.replace('_', "-"), hex(c(t))));
        }
        let (bar, foot, pad) = match self.density {
            Density::Compact => (46, 26, 12),
            Density::Normal => (56, 30, 16),
            Density::Comfortable => (62, 32, 20),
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
            hex(c("muted")),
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
        v
    }
}

pub fn css(theme: &Theme) -> String {
    format!(
        ":root{{{}}}\n{}",
        theme.vars(),
        r#"
html,body{margin:0;padding:0;background:transparent;font-family:var(--font);font-size:var(--fs);color:var(--fg)}
.off{display:none}
#panel{box-sizing:border-box;width:720px;height:460px;margin:0;background:var(--panel);border:1px solid var(--line);border-radius:var(--radius);overflow:hidden;display:flex;flex-direction:column}
#bar{display:flex;flex-direction:row;align-items:center;height:var(--bar-h);padding:0 18px;border-bottom:1px solid var(--line);font-size:18px}
#chip{background:var(--bg2);color:var(--accent);border-radius:6px;padding:2px 8px;margin-right:10px;font-size:14px}
#caret{width:2px;height:22px;background:var(--accent)}
#ph{color:var(--dim);margin-left:2px}
#body{flex:1;overflow:hidden}
.row{box-sizing:border-box;padding:0 10px}
.row.sel{background:var(--sel)}
.row .sec{height:22px;line-height:22px;padding:0 8px;font-size:12px;color:var(--dim);text-transform:uppercase}
.row .main{display:flex;flex-direction:row;align-items:center;height:44px;padding:0 8px}
.row .ico{width:26px;color:var(--dim)}
.row .col{flex:1;display:flex;flex-direction:column;overflow:hidden}
.row .t{white-space:nowrap;overflow:hidden}
.row .t b{color:var(--accent);font-weight:700}
.row .s{font-size:12px;color:var(--dim);white-space:nowrap;overflow:hidden}
.row.bad .t{color:var(--bad)}
.row .bdg{font-size:12px;border-radius:4px;padding:1px 6px;margin-left:8px;background:var(--bg2)}
.bdg.ok{color:var(--ok)}.bdg.warn{color:var(--warn)}.bdg.bad{color:var(--bad)}.bdg.info{color:var(--info)}
.row .hint{font-size:12px;color:var(--dim);margin-left:8px}
.row .chev{color:var(--dim);margin-left:8px}
.pane{padding:var(--pad) 22px}
#p-title,#d-title{font-size:16px;font-weight:700;margin-bottom:6px}
#p-step{font-size:12px;color:var(--dim)}
#p-label{margin:10px 0;color:var(--fg)}
#p-err{color:var(--bad);margin-bottom:8px}
.ch{box-sizing:border-box;padding:0 10px;height:34px;line-height:34px;border-radius:6px}
.ch.sel{background:var(--sel)}
#d-body{overflow:hidden;line-height:1.45}
#d-body h1,#d-body h2,#d-body h3{margin:8px 0 4px}
#d-body p{margin:6px 0}
#d-body code{background:var(--bg2);border-radius:4px;padding:0 4px}
#d-body a{color:var(--accent)}
#d-body.plain{white-space:pre-wrap}
#foot{display:flex;flex-direction:row;align-items:center;justify-content:space-between;height:var(--foot-h);padding:0 18px;border-top:1px solid var(--line);font-size:12px;color:var(--dim)}
#toast.ok{color:var(--ok)}#toast.warn{color:var(--warn)}#toast.bad{color:var(--bad)}#toast.info{color:var(--info)}
"#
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
        let names: Vec<&str> = Theme::names().collect();
        assert_eq!(names, cascivo_tui::Theme::names());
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
            "--bar-h:46px",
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
        assert_eq!((t.name.as_str(), t.radius), ("dark", 2.0));
        assert_eq!(p.len(), 2, "{p:?}");
        // auto follows the probe.
        assert_eq!(from("theme = \"auto\"").0.name, "light");
        assert_eq!(from("").0, Theme::dark());
    }
}
