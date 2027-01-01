//! `palette.toml` `theme`: a theme name or `[theme]` with `name`, `dark`/`light` (for `auto`) and
//! `[theme.overrides]` tokens. Pure: parsing, validation, name choice (`auto` = system scheme),
//! fallback. The palettes themselves (cascivo) and the CSS live in `magic-palette` (`ui/theme.rs`).
//!
//! Overrides are typed tokens, never CSS text: colors are `#rgb`/`#rrggbb`/`#rrggbbaa`, numbers
//! are clamped, the font is a family list from a small charset. Plugins get the token names
//! ([`TOKENS`]) but have no way to send CSS. Owner: L2 theming.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// `theme = "auto"`: follow the system dark/light preference.
pub const AUTO: &str = "auto";
/// Used when nothing is set, the name is unknown or `auto` cannot tell.
pub const DEFAULT_DARK: &str = "kaihuman";
pub const DEFAULT_LIGHT: &str = "light";
/// Themes beyond the cascivo ones (palettes in `magic-palette` `ui/theme.rs` `EXTRA`), in order.
pub const EXTRA_THEMES: &[&str] = &["kaihuman", COSPACE];
/// The colors of the desktop, from the file that `cospace theme` writes; without it those of its theme `ink`.
pub const COSPACE: &str = "cospace";

/// How the windows of cospace itself look.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Desktop {
    /// The color tokens.
    pub colors: [[u8; 4]; 15],
    /// Of the corners of its popups. One without the setting has square ones.
    pub radius: f32,
}

/// From the `colors.json` of cospace; `None` if it is not one.
pub fn cospace(json: &str) -> Option<Desktop> {
    let all: serde_json::Value = serde_json::from_str(json).ok()?;
    let get = |name: &str| parse_color(all["colors"][name].as_str()?);
    let (bg, fg, accent) = (get("background")?, get("foreground")?, get("accent")?);
    let share = |of: [u8; 4], part: f32| {
        let at = |i: usize| {
            let (a, b) = (f32::from(bg[i]), f32::from(of[i]));
            (a + (b - a) * part).round() as u8
        };
        [at(0), at(1), at(2), 255]
    };
    let colors = [
        // As its popups: a little off the background of the windows below.
        share(fg, 0.05),
        share(fg, 0.07),
        share(fg, 0.13),
        share(fg, 0.15),
        share(fg, 0.24),
        fg,
        share(fg, 0.66),
        accent,
        bg,
        get("green")?,
        get("orange")?,
        get("red")?,
        get("blue")?,
        accent,
        share(accent, 0.26),
    ];
    // Around a window of cospace is a line, so a popup is that much rounder.
    let radius = match all["radius"].as_f64() {
        Some(own) if own > 0.0 => (own as f32 + 2.0).min(32.0),
        _ => 0.0,
    };
    Some(Desktop { colors, radius })
}

/// Color tokens, in cascivo role order (`bg` … `selection`).
pub const COLOR_TOKENS: [&str; 15] = [
    "bg",
    "surface",
    "surface2",
    "border",
    "border_strong",
    "fg",
    "muted",
    "accent",
    "accent_fg",
    "success",
    "warning",
    "danger",
    "info",
    "focus",
    "selection",
];
/// Non-color tokens.
pub const STYLE_TOKENS: [&str; 7] = [
    "radius",
    "font",
    "font_size",
    "density",
    "opacity",
    "look",
    "blur",
];

/// Every token name a theme override (or a plugin talking about colors) may use.
/// CSS variables the palette derives from the color tokens (not settable; design plan 2.3).
pub const DERIVED_TOKENS: [&str; 13] = [
    "accent-t",
    "accent-ts",
    "dim-s",
    "dim-k",
    "ok-t",
    "warn-t",
    "bad-t",
    "info-t",
    "mark",
    "edge",
    "hov",
    "scrim",
    "foot-bg",
];

pub fn tokens() -> impl Iterator<Item = &'static str> {
    COLOR_TOKENS.iter().chain(STYLE_TOKENS.iter()).copied()
}

/// `theme = "name"` or a `[theme]` table.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum ThemeSetting {
    Name(String),
    Table(ThemeTable),
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeTable {
    /// Theme name or `auto` (missing = `kaihuman`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// With `auto`: the theme for a dark system (default `kaihuman`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dark: Option<String>,
    /// With `auto`: the theme for a light system (default `light`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub overrides: BTreeMap<String, toml::Value>,
    /// Why the `theme` value could not be read (the default theme is used; one problem line).
    #[serde(skip)]
    pub invalid: Option<String>,
}

/// `palette.toml` `theme` without failing the file: a bad shape is kept as
/// [`ThemeTable::invalid`].
pub fn lenient<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<ThemeSetting>, D::Error> {
    let v = toml::Value::deserialize(d)?;
    Ok(Some(match v.try_into::<ThemeSetting>() {
        Ok(s) => s,
        Err(_) => ThemeSetting::Table(ThemeTable {
            invalid: Some(
                "theme: want a name, or [theme] with name, dark, light and [theme.overrides]"
                    .into(),
            ),
            ..ThemeTable::default()
        }),
    }))
}

impl ThemeSetting {
    pub fn name(&self) -> Option<&str> {
        match self {
            ThemeSetting::Name(n) => Some(n),
            ThemeSetting::Table(t) => t.name.as_deref(),
        }
    }

    pub fn is_auto(&self) -> bool {
        self.name().is_some_and(|n| n.eq_ignore_ascii_case(AUTO))
    }

    pub fn overrides(&self) -> Option<&BTreeMap<String, toml::Value>> {
        match self {
            ThemeSetting::Name(_) => None,
            ThemeSetting::Table(t) => Some(&t.overrides),
        }
    }
}

/// `density`: spacing of the bar, panes and footer (row heights stay fixed).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Density {
    Compact,
    #[default]
    Normal,
    Comfortable,
}

/// `look`: row structure. `card` = inset rounded rows with icon tiles and a filled mode chip;
/// `flat` = full-bleed rows, a full-height selection bar, no tiles, an uppercase crumb.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Look {
    #[default]
    Card,
    Flat,
}

/// Validated `[theme.overrides]`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Overrides {
    /// Token → RGBA.
    pub colors: BTreeMap<&'static str, [u8; 4]>,
    /// Corner radius in CSS px (0..=32).
    pub radius: Option<f32>,
    /// CSS font family list (letters, digits, space, `-`, `_`, `,`).
    pub font: Option<String>,
    /// Base font size in CSS px (10..=24).
    pub font_size: Option<f32>,
    pub density: Option<Density>,
    /// Panel background opacity (0.3..=1).
    pub opacity: Option<f32>,
    pub look: Option<Look>,
}

/// `#rgb`, `#rrggbb` or `#rrggbbaa`.
pub fn parse_color(s: &str) -> Option<[u8; 4]> {
    let h = s.strip_prefix('#')?;
    if !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    match h.len() {
        3 => {
            let n = |i: usize| u8::from_str_radix(&h[i..=i], 16).ok().map(|v| v * 17);
            Some([n(0)?, n(1)?, n(2)?, 255])
        }
        6 => Some([byte(0)?, byte(2)?, byte(4)?, 255]),
        8 => Some([byte(0)?, byte(2)?, byte(4)?, byte(6)?]),
        _ => None,
    }
}

fn number(v: &toml::Value) -> Option<f64> {
    match v {
        toml::Value::Integer(i) => Some(*i as f64),
        toml::Value::Float(f) if f.is_finite() => Some(*f),
        _ => None,
    }
}

fn ranged(key: &str, v: &toml::Value, lo: f64, hi: f64, problems: &mut Vec<String>) -> Option<f32> {
    match number(v) {
        Some(n) if (lo..=hi).contains(&n) => Some(n as f32),
        Some(n) => {
            problems.push(format!("theme.overrides.{key}: {n} is outside {lo}..={hi}"));
            Some(n.clamp(lo, hi) as f32)
        }
        None => {
            problems.push(format!("theme.overrides.{key}: want a number"));
            None
        }
    }
}

fn font_ok(s: &str) -> bool {
    !s.trim().is_empty()
        && s.len() <= 120
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_' | ','))
}

/// Validate overrides; every rejected entry is one problem line (the rest still applies).
pub fn parse_overrides(map: &BTreeMap<String, toml::Value>) -> (Overrides, Vec<String>) {
    let mut o = Overrides::default();
    let mut problems = Vec::new();
    for (k, v) in map {
        if let Some(tok) = COLOR_TOKENS.iter().find(|t| **t == k.as_str()) {
            match v.as_str().and_then(parse_color) {
                Some(c) => {
                    o.colors.insert(tok, c);
                }
                None => problems.push(format!(
                    "theme.overrides.{k}: want \"#rrggbb\" or \"#rrggbbaa\""
                )),
            }
            continue;
        }
        match k.as_str() {
            "radius" => o.radius = ranged(k, v, 0.0, 32.0, &mut problems),
            "font_size" => o.font_size = ranged(k, v, 10.0, 24.0, &mut problems),
            "opacity" => o.opacity = ranged(k, v, 0.3, 1.0, &mut problems),
            "font" => match v.as_str() {
                Some(s) if font_ok(s) => o.font = Some(s.trim().to_string()),
                _ => problems.push(
                    "theme.overrides.font: want family names (letters, digits, space, - _ ,)"
                        .into(),
                ),
            },
            "density" => match v.as_str() {
                Some("compact") => o.density = Some(Density::Compact),
                Some("normal") => o.density = Some(Density::Normal),
                Some("comfortable") => o.density = Some(Density::Comfortable),
                _ => problems
                    .push("theme.overrides.density: want compact, normal or comfortable".into()),
            },
            "look" => match v.as_str() {
                Some("card") => o.look = Some(Look::Card),
                Some("flat") => o.look = Some(Look::Flat),
                _ => problems.push("theme.overrides.look: want card or flat".into()),
            },
            "blur" => problems.push(
                "theme.overrides.blur: not supported (background blur is up to the compositor)"
                    .into(),
            ),
            other => problems.push(format!(
                "theme.overrides.{other}: unknown token (known: {})",
                tokens().collect::<Vec<_>>().join(", ")
            )),
        }
    }
    (o, problems)
}

/// The theme name to use. `known` = available theme names; `system_dark` is asked only for
/// `auto`. Unknown names fall back to [`DEFAULT_DARK`] with one problem.
pub fn pick_name(
    setting: Option<&ThemeSetting>,
    known: &[&str],
    system_dark: impl FnOnce() -> Option<bool>,
) -> (String, Vec<String>) {
    let mut problems = Vec::new();
    let mut check = |n: &str, fallback: &str| -> String {
        let lower = n.to_ascii_lowercase();
        if known.contains(&lower.as_str()) {
            lower
        } else {
            problems.push(format!(
                "theme {n:?} is unknown (known: auto, {}); using {fallback}",
                known.join(", ")
            ));
            fallback.to_string()
        }
    };
    let name = match setting {
        None => DEFAULT_DARK.to_string(),
        Some(s) if s.is_auto() => {
            let (d, l) = match s {
                ThemeSetting::Table(t) => (t.dark.as_deref(), t.light.as_deref()),
                ThemeSetting::Name(_) => (None, None),
            };
            if system_dark().unwrap_or(true) {
                check(d.unwrap_or(DEFAULT_DARK), DEFAULT_DARK)
            } else {
                check(l.unwrap_or(DEFAULT_LIGHT), DEFAULT_LIGHT)
            }
        }
        Some(s) => check(s.name().unwrap_or(DEFAULT_DARK), DEFAULT_DARK),
    };
    if let Some(ThemeSetting::Table(ThemeTable {
        invalid: Some(why), ..
    })) = setting
    {
        problems.push(format!("{why}; using {DEFAULT_DARK}"));
    }
    (name, problems)
}

/// System scheme from what the platform tells: `MAGIC_PALETTE_COLOR_SCHEME` (dark|light),
/// `gsettings get org.gnome.desktop.interface color-scheme`, `GTK_THEME`, macOS
/// `defaults read -g AppleInterfaceStyle`. `Some(true)` = dark; `None` = cannot tell.
pub fn scheme_from(
    env: Option<&str>,
    gsettings: Option<&str>,
    gtk_theme: Option<&str>,
    apple: Option<&str>,
) -> Option<bool> {
    if let Some(e) = env.map(str::trim).filter(|e| !e.is_empty()) {
        if e.eq_ignore_ascii_case("dark") {
            return Some(true);
        }
        if e.eq_ignore_ascii_case("light") {
            return Some(false);
        }
    }
    if let Some(g) = gsettings {
        let g = g.trim().trim_matches('\'');
        match g {
            "prefer-dark" => return Some(true),
            "prefer-light" | "default" => return Some(false),
            _ => {}
        }
    }
    if let Some(t) = gtk_theme.filter(|t| !t.is_empty()) {
        return Some(t.to_ascii_lowercase().contains("dark"));
    }
    apple.map(|a| a.trim().eq_ignore_ascii_case("dark"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;

    const KNOWN: &[&str] = &["dark", "kaihuman", "light", "midnight", "pastel"];

    fn setting(toml: &str) -> ThemeSetting {
        Settings::parse(toml).unwrap().theme.unwrap()
    }

    #[test]
    fn parse_string_and_table() {
        assert_eq!(
            setting("theme = \"midnight\""),
            ThemeSetting::Name("midnight".into())
        );
        let t = setting(
            "[theme]\nname = \"auto\"\ndark = \"midnight\"\n[theme.overrides]\naccent = \"#ff8800\"\nradius = 4\n",
        );
        assert!(t.is_auto());
        assert_eq!(t.overrides().unwrap().len(), 2);
        // A bad theme never fails the file: problem + default, the rest of the file stays.
        for bad in ["[theme]\nnmae = \"x\"", "theme = 3"] {
            let s = Settings::parse(&format!("terminal = \"foot\"\n{bad}")).unwrap();
            assert_eq!(s.terminal.as_deref(), Some("foot"));
            let (n, p) = pick_name(s.theme.as_ref(), KNOWN, || None);
            assert_eq!(n, DEFAULT_DARK);
            assert!(p[0].contains("theme: want"), "{p:?}");
        }
        // Round trip (the CLI rewrites palette.toml).
        let s = Settings::parse("[theme]\nname = \"pastel\"\n[theme.overrides]\nfg = \"#000\"\n")
            .unwrap();
        let back = Settings::parse(&toml::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.theme, s.theme);
    }

    #[test]
    fn colors_of_cospace() {
        let json = r##"{"theme":"paper","light":true,"colors":{"background":"#f8f4e3","foreground":"#0c0b07",
            "accent":"#0060c2","green":"#067132","orange":"#a54b00","red":"#bb061e","blue":"#0060c2"}}"##;
        let Desktop { colors: c, radius } = cospace(json).unwrap();
        assert_eq!(radius, 0.0, "an older cospace is square");
        let round = json.replacen('{', r#"{"radius":10,"#, 1);
        assert_eq!(cospace(&round).unwrap().radius, 12.0);
        let at = |n: &str| c[COLOR_TOKENS.iter().position(|t| *t == n).unwrap()];
        assert_eq!(at("bg"), [0xec, 0xe8, 0xd8, 255]);
        assert_eq!(at("accent"), [0x00, 0x60, 0xc2, 255]);
        assert_eq!(at("danger"), [0xbb, 0x06, 0x1e, 255]);
        assert_eq!(cospace("{}"), None);
        assert_eq!(cospace("{"), None);
    }

    #[test]
    fn colors() {
        assert_eq!(parse_color("#fff"), Some([255, 255, 255, 255]));
        assert_eq!(parse_color("#102030"), Some([16, 32, 48, 255]));
        assert_eq!(parse_color("#10203080"), Some([16, 32, 48, 128]));
        for bad in [
            "fff",
            "#ff",
            "#gggggg",
            "#12345",
            "red",
            "#1234567890",
            "#é12",
        ] {
            assert_eq!(parse_color(bad), None, "{bad}");
        }
    }

    #[test]
    fn overrides_validate_and_keep_the_rest() {
        let t = setting(
            r##"[theme]
name = "dark"
[theme.overrides]
accent = "#ff8800"
bg = "red; } body { display: none"
radius = 99
font = "Inter, sans-serif"
font_size = 16
density = "compact"
opacity = 0.9
look = "flat"
blur = 10
shadow = 1
"##,
        );
        let (o, p) = parse_overrides(t.overrides().unwrap());
        assert_eq!(o.colors.get("accent"), Some(&[255, 136, 0, 255]));
        assert!(!o.colors.contains_key("bg"));
        assert_eq!(o.radius, Some(32.0), "clamped");
        assert_eq!(o.font.as_deref(), Some("Inter, sans-serif"));
        assert_eq!(o.font_size, Some(16.0));
        assert_eq!(o.density, Some(Density::Compact));
        assert_eq!(o.opacity, Some(0.9));
        assert_eq!(o.look, Some(Look::Flat));
        let p = p.join("\n");
        for want in ["overrides.bg", "radius", "blur", "unknown token"] {
            assert!(p.contains(want), "{want}: {p}");
        }
        let (_, p) = parse_overrides(&setting(
            "[theme.overrides]\nfont = \"x;}*{color:red\"\ndensity = \"huge\"\nfont_size = \"big\"\nlook = \"round\"\n",
        )
        .overrides()
        .unwrap()
        .clone());
        assert_eq!(p.len(), 4, "{p:?}");
        assert!(
            p.iter().any(|l| l.contains("look: want card or flat")),
            "{p:?}"
        );
    }

    #[test]
    fn name_choice_auto_and_fallback() {
        let never = || -> Option<bool> { panic!("asked the system for a fixed name") };
        assert_eq!(DEFAULT_DARK, "kaihuman");
        assert_eq!(pick_name(None, KNOWN, never).0, "kaihuman");
        let s = setting("theme = \"Midnight\"");
        assert_eq!(
            pick_name(Some(&s), KNOWN, never),
            ("midnight".into(), vec![])
        );
        let (n, p) = pick_name(Some(&setting("theme = \"nope\"")), KNOWN, never);
        assert_eq!(n, "kaihuman");
        assert!(p[0].contains("unknown"), "{p:?}");
        let auto = setting("theme = \"auto\"");
        assert_eq!(pick_name(Some(&auto), KNOWN, || Some(false)).0, "light");
        assert_eq!(pick_name(Some(&auto), KNOWN, || Some(true)).0, "kaihuman");
        assert_eq!(pick_name(Some(&auto), KNOWN, || None).0, "kaihuman");
        let pair = setting("[theme]\nname = \"auto\"\ndark = \"midnight\"\nlight = \"pastel\"\n");
        assert_eq!(pick_name(Some(&pair), KNOWN, || Some(true)).0, "midnight");
        assert_eq!(pick_name(Some(&pair), KNOWN, || Some(false)).0, "pastel");
        // Overrides only: the default theme.
        let only = setting("[theme.overrides]\naccent = \"#123\"\n");
        assert_eq!(pick_name(Some(&only), KNOWN, never).0, "kaihuman");
    }

    #[test]
    fn system_scheme() {
        assert_eq!(
            scheme_from(Some("light"), Some("'prefer-dark'"), None, None),
            Some(false)
        );
        assert_eq!(
            scheme_from(None, Some("'prefer-dark'\n"), None, None),
            Some(true)
        );
        assert_eq!(
            scheme_from(None, Some("'default'"), None, None),
            Some(false)
        );
        assert_eq!(
            scheme_from(None, None, Some("Adwaita:dark"), None),
            Some(true)
        );
        assert_eq!(scheme_from(None, None, None, Some("Dark\n")), Some(true));
        assert_eq!(scheme_from(None, Some("''"), None, None), None);
        assert_eq!(scheme_from(None, None, None, None), None);
        assert_eq!(tokens().count(), 22);
    }
}
