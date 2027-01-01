//! `$XDG_CONFIG_HOME/magic/shot.toml`: every key optional; an unknown key or a bad value is one
//! problem line and the default is used for it.

use crate::cmd::record::Sound;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Copy,
    Save,
    Both,
}

impl Action {
    pub fn parse(s: &str) -> Option<Action> {
        match s {
            "copy" => Some(Action::Copy),
            "save" => Some(Action::Save),
            "both" => Some(Action::Both),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Action::Copy => "copy",
            Action::Save => "save",
            Action::Both => "both",
        }
    }
    pub fn copies(self) -> bool {
        matches!(self, Action::Copy | Action::Both)
    }
    pub fn saves(self) -> bool {
        matches!(self, Action::Save | Action::Both)
    }
}

pub const DEFAULT_COLORS: [&str; 10] = [
    "#e53935", "#fb8c00", "#fdd835", "#43a047", "#00897b", "#1e88e5", "#8e24aa", "#d81b60",
    "#000000", "#ffffff",
];

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub dir: String,
    pub name: String,
    pub colors: Vec<String>,
    pub width: u32,
    pub action: Action,
    pub notify: bool,
    /// Of `magic record`.
    pub record_dir: String,
    pub record_sound: Sound,
    /// For tesseract, such as `deu+eng`; empty: the installed ones.
    pub text_languages: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            dir: "~/Pictures/Screenshots".into(),
            name: "%Y%m%d-%H%M%S".into(),
            colors: DEFAULT_COLORS.iter().map(|c| c.to_string()).collect(),
            width: 4,
            action: Action::Both,
            notify: true,
            record_dir: "~/Videos/Recordings".into(),
            record_sound: Sound::Off,
            text_languages: String::new(),
        }
    }
}

fn is_hex_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
}

/// Parse `text`; returns the config and one line per problem (`shot.toml: <key>: …`).
pub fn parse(text: &str) -> (Config, Vec<String>) {
    let mut c = Config::default();
    let mut bad = Vec::new();
    let table: toml::Table = match text.parse() {
        Ok(t) => t,
        Err(e) => {
            let first = e.to_string().lines().next().unwrap_or("").to_string();
            return (c, vec![format!("shot.toml: {first}")]);
        }
    };
    for (k, v) in &table {
        let mut problem =
            |what: &str| bad.push(format!("shot.toml: {k}: {what}, using the default"));
        match k.as_str() {
            "dir" => match v.as_str().filter(|s| !s.trim().is_empty()) {
                Some(s) => c.dir = s.into(),
                None => problem("expected a non-empty string"),
            },
            "name" => match v.as_str() {
                Some(s) if !s.trim().is_empty() && !s.contains('/') => c.name = s.into(),
                _ => problem("expected a non-empty string without '/'"),
            },
            "colors" => {
                let list: Option<Vec<String>> = v.as_array().and_then(|a| {
                    a.iter()
                        .map(|x| {
                            x.as_str()
                                .filter(|s| is_hex_color(s))
                                .map(str::to_lowercase)
                        })
                        .collect()
                });
                match list {
                    Some(l) if l.len() == 10 => c.colors = l,
                    _ => problem("expected 10 colors \"#rrggbb\""),
                }
            }
            "width" => match v.as_integer().filter(|w| (1..=64).contains(w)) {
                Some(w) => c.width = w as u32,
                None => problem("expected a number 1-64"),
            },
            "action" => match v.as_str().and_then(Action::parse) {
                Some(a) => c.action = a,
                None => problem("expected copy, save or both"),
            },
            "notify" => match v.as_bool() {
                Some(b) => c.notify = b,
                None => problem("expected true or false"),
            },
            "record_dir" => match v.as_str().filter(|s| !s.trim().is_empty()) {
                Some(s) => c.record_dir = s.into(),
                None => problem("expected a non-empty string"),
            },
            "record_sound" => match v.as_str().and_then(Sound::parse) {
                Some(s) => c.record_sound = s,
                None => problem("expected off, system or mic"),
            },
            "text_languages" => match v.as_str().filter(|s| {
                s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_+".contains(c))
            }) {
                Some(s) => c.text_languages = s.into(),
                None => problem("expected languages such as \"deu+eng\""),
            },
            _ => bad.push(format!("shot.toml: unknown key {k:?}")),
        }
    }
    (c, bad)
}

pub fn path(xdg: Option<&str>, home: &Path) -> PathBuf {
    match xdg {
        Some(x) if !x.is_empty() => PathBuf::from(x),
        _ => home.join(".config"),
    }
    .join("magic/shot.toml")
}

pub const TEMPLATE: &str = r##"# magic shot config. Everything is optional; shown values are the defaults.

# Where saved screenshots go.
dir = "~/Pictures/Screenshots"

# File name (strftime, `.png` is added).
name = "%Y%m%d-%H%M%S"

# The 10 editor colors (keys 1-9, 0).
colors = ["#e53935", "#fb8c00", "#fdd835", "#43a047", "#00897b", "#1e88e5", "#8e24aa", "#d81b60", "#000000", "#ffffff"]

# Stroke width in pixels.
width = 4

# Default output (also Enter in the editor): copy, save or both.
action = "both"

# Desktop notification after a capture.
notify = true

# Where `magic record` saves videos, with the same file names.
record_dir = "~/Videos/Recordings"

# Its sound: off, system (what the computer plays) or mic.
record_sound = "off"

# Languages of `magic shot text`, such as "deu+eng". Empty: those that tesseract has.
text_languages = ""
"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_equals_defaults() {
        let (c, bad) = parse(TEMPLATE);
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(c, Config::default());
    }

    #[test]
    fn empty_is_default() {
        assert_eq!(parse(""), (Config::default(), vec![]));
    }

    #[test]
    fn overrides_and_bad_values() {
        let (c, bad) = parse(
            "dir = \"/x\"\nwidth = 0\naction = \"copy\"\nnotify = \"yes\"\ncolors = [\"#fff\"]\nfoo = 1\nname = \"a/b\"\n",
        );
        assert_eq!(c.dir, "/x");
        assert_eq!(c.action, Action::Copy);
        assert_eq!(c.width, 4);
        assert!(c.notify);
        assert_eq!(c.colors.len(), 10);
        assert_eq!(c.name, "%Y%m%d-%H%M%S");
        assert_eq!(bad.len(), 5, "{bad:?}");
        assert!(bad.iter().any(|b| b == "shot.toml: unknown key \"foo\""));
        assert!(bad.iter().any(|b| b.starts_with("shot.toml: width:")));
    }

    #[test]
    fn colors_lowercased() {
        let list: Vec<String> = (0..10).map(|i| format!("\"#ABCDE{i}\"")).collect();
        let (c, bad) = parse(&format!("colors = [{}]", list.join(",")));
        assert!(bad.is_empty());
        assert_eq!(c.colors[0], "#abcde0");
    }

    #[test]
    fn syntax_error_is_one_line() {
        let (c, bad) = parse("dir = ");
        assert_eq!(c, Config::default());
        assert_eq!(bad.len(), 1);
    }

    #[test]
    fn location() {
        let h = Path::new("/h");
        assert_eq!(path(None, h), Path::new("/h/.config/magic/shot.toml"));
        assert_eq!(path(Some("/c"), h), Path::new("/c/magic/shot.toml"));
    }
}
