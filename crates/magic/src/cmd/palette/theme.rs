//! `magic palette theme list | set <name>`: the cascivo theme names and `palette.toml` `theme`
//! (a running daemon picks the change up by itself). `demo`: `magic-palette --mock …`.
//! Owner: L2 theming / mock.

use anyhow::Result;
use palette_core::paths::Paths;

use super::market::{coded, load_settings, save_settings};

/// Theme names `set` accepts: `auto`, the cascivo themes and the palette's own
/// (`palette_core::theme::EXTRA_THEMES`, e.g. the default `kaihuman`).
pub(in crate::cmd) fn names() -> Vec<&'static str> {
    std::iter::once(palette_core::theme::AUTO)
        .chain(cascivo_tui::Theme::names().iter().copied())
        .chain(palette_core::theme::EXTRA_THEMES.iter().copied())
        .collect()
}

/// The configured theme name (`theme = "x"` or `[theme] name`).
pub fn current(t: &toml::Table) -> Option<String> {
    match t.get("theme")? {
        toml::Value::String(s) => Some(s.clone()),
        toml::Value::Table(tt) => tt.get("name").and_then(|v| v.as_str()).map(String::from),
        _ => None,
    }
}

/// Set the name, keeping `[theme.overrides]` (and `dark`/`light`) when `theme` is a table.
pub fn set(t: &mut toml::Table, name: &str) -> Result<(), String> {
    let name = name.to_ascii_lowercase();
    if !names().contains(&name.as_str()) {
        return Err(format!(
            "unknown theme {name:?} (known: {})",
            names().join(", ")
        ));
    }
    match t.get_mut("theme") {
        Some(toml::Value::Table(tt)) => {
            tt.insert("name".into(), toml::Value::String(name));
        }
        _ => {
            t.insert("theme".into(), toml::Value::String(name));
        }
    }
    Ok(())
}

/// `list` lines: `* name` for the current one (default `kaihuman`).
pub fn list_lines(t: &toml::Table) -> Vec<String> {
    let cur = current(t).unwrap_or_else(|| palette_core::theme::DEFAULT_DARK.into());
    names()
        .into_iter()
        .map(|n| format!("{} {n}", if n == cur { '*' } else { ' ' }))
        .collect()
}

pub fn list() -> Result<()> {
    let t = load_settings(&Paths::from_env())?;
    for l in list_lines(&t) {
        println!("{l}");
    }
    Ok(())
}

pub fn set_cmd(name: &str) -> Result<()> {
    let paths = Paths::from_env();
    let mut t = load_settings(&paths)?;
    set(&mut t, name).map_err(|e| coded(2, e))?;
    save_settings(&paths, &t)?;
    eprintln!("palette: theme = {}", name.to_ascii_lowercase());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(s: &str) -> toml::Table {
        toml::from_str(s).unwrap()
    }

    #[test]
    fn set_keeps_overrides_and_validates() {
        let mut t = table("terminal = \"foot\"\n");
        set(&mut t, "Midnight").unwrap();
        assert_eq!(current(&t).as_deref(), Some("midnight"));
        set(&mut t, "kaihuman").unwrap();
        assert_eq!(current(&t).as_deref(), Some("kaihuman"));
        set(&mut t, "Midnight").unwrap();
        assert_eq!(current(&t).as_deref(), Some("midnight"));
        let mut t = table("[theme]\nname = \"dark\"\n[theme.overrides]\naccent = \"#f00\"\n");
        set(&mut t, "auto").unwrap();
        let s = toml::to_string(&t).unwrap();
        assert!(s.contains("name = \"auto\"") && s.contains("accent"), "{s}");
        // What the daemon parses.
        let parsed = palette_core::settings::Settings::parse(&s).unwrap();
        assert!(parsed.theme.unwrap().is_auto());
        assert!(set(&mut t, "neon").unwrap_err().contains("unknown theme"));
    }

    #[test]
    fn list_marks_current() {
        let l = list_lines(&table(""));
        assert!(l.contains(&"* kaihuman".to_string()) && l.contains(&"  auto".to_string()));
        assert!(l.contains(&"  dark".to_string()));
        assert_eq!(l.len(), cascivo_tui::Theme::names().len() + 3);
        assert_eq!(l.len(), 15, "auto + 14 themes");
        let l = list_lines(&table("theme = \"warm\""));
        assert!(l.contains(&"* warm".to_string()));
    }
}
