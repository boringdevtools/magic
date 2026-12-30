//! What a front end renders ([`UiModel`]) and the keys it sends back ([`PaletteKey`]).
//! The engine (T1.1) produces `UiModel`; `magic-palette/src/ui` (T1.4) draws it;
//! shells (T1.5, T1.6) map keysyms to `PaletteKey`. Text input arrives separately as strings.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::proto::{Badge, Choice, DetailFormat, Meter, StepKind, Tone};

/// Rows a front end shows at most; the engine windows longer lists (≤ 500 items).
pub const MAX_ROWS: usize = 50;

/// Everything a front end needs for one frame.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UiModel {
    pub view: View,
    pub input: Input,
    /// At most [`MAX_ROWS`].
    pub rows: Vec<Row>,
    /// Index into `rows`.
    pub selected: Option<usize>,
    /// Mode chip / status line (e.g. `Bookmarks`, `3 of 120`).
    pub status: Option<String>,
    pub toast: Option<Toast>,
    /// Index of `rows[0]` among all listed items, and their count (the bar's `2 of 7`).
    #[serde(default)]
    pub first: usize,
    #[serde(default)]
    pub total: usize,
    /// The open actions panel (Ctrl+K), plan palette-7 lane B.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub panel: Option<crate::engine::panel::PanelView>,
    /// Split preview content for the selected item (possibly stale).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<crate::engine::preview::PreviewView>,
    /// The list reserves the split preview column.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub split: bool,
    /// The crumb part of `status` (mode title, `Title › parent`, prompt `Title · label (n/m)`),
    /// so a front end can split it from the note without parsing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crumb: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum View {
    #[default]
    List,
    Prompt(PromptView),
    Detail(DetailView),
    Editor(EditorView),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Input {
    pub text: String,
    /// Cursor as a char index into `text`.
    pub cursor: usize,
    pub placeholder: String,
    /// Masked prompt step: the front end shows dots, never the text.
    pub masked: bool,
    /// The mode's prefix chip (`b`, `gw`), empty in the main search.
    pub prefix: String,
    /// Shift+Enter starts a new line here.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub multiline: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Row {
    pub title: String,
    pub subtitle: Option<String>,
    pub icon: Option<String>,
    pub badge: Option<Badge>,
    /// Right-aligned meter accessory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meter: Option<Meter>,
    /// Section header drawn above this row (first row of a section only).
    pub section: Option<String>,
    /// Tab / Right opens children.
    pub children: bool,
    /// Char indices of `title` the query matched (highlight).
    pub matched: Vec<u32>,
    /// Row tone, e.g. `bad` for plugin errors.
    pub tone: Option<Tone>,
    /// Hint for the default action (`↵ open`, `↵ copy`).
    pub hint: Option<String>,
    /// The engine's "nothing here" note (`No matches.` or the mode's `empty_text`), not an item:
    /// front ends may draw it as the empty state. `query` output never sets it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub note: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PromptView {
    pub title: String,
    pub label: String,
    pub kind: StepKind,
    /// 0-based step index and total.
    pub step: usize,
    pub steps: usize,
    pub choices: Vec<Choice>,
    /// Set after a failed `confirm` or validation.
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DetailView {
    pub title: String,
    pub text: String,
    pub format: DetailFormat,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EditorView {
    /// `<plugin>.<view>`.
    pub view: String,
    pub title: String,
    pub text: String,
    pub status: Option<String>,
    /// Switcher list; empty = closed.
    pub list: Vec<Row>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Toast {
    pub text: String,
    pub tone: Tone,
}

/// Non-text keys plus `Char` for shortcuts (`ctrl+s`). Typed text is not a `PaletteKey`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Key {
    Escape,
    Enter,
    Tab,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    /// Lowercase letter, digit or punctuation; only meaningful with a modifier.
    Char(char),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    #[serde(rename = "super")]
    pub logo: bool,
}

/// One key press as the engine sees it. Parses from and prints as `ctrl+shift+enter`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PaletteKey {
    pub key: Key,
    pub mods: Mods,
}

impl PaletteKey {
    pub const fn plain(key: Key) -> Self {
        PaletteKey {
            key,
            mods: Mods {
                ctrl: false,
                alt: false,
                shift: false,
                logo: false,
            },
        }
    }

    pub const fn ctrl(key: Key) -> Self {
        let mut k = Self::plain(key);
        k.mods.ctrl = true;
        k
    }
}

const NAMES: &[(&str, Key)] = &[
    ("esc", Key::Escape),
    ("escape", Key::Escape),
    ("enter", Key::Enter),
    ("return", Key::Enter),
    ("tab", Key::Tab),
    ("backspace", Key::Backspace),
    ("delete", Key::Delete),
    ("left", Key::Left),
    ("right", Key::Right),
    ("up", Key::Up),
    ("down", Key::Down),
    ("home", Key::Home),
    ("end", Key::End),
    ("pageup", Key::PageUp),
    ("pagedown", Key::PageDown),
    ("space", Key::Char(' ')),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyParseError(pub String);

impl fmt::Display for KeyParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "not a key: {:?} (want e.g. ctrl+n, ctrl+shift+enter, alt+m)",
            self.0
        )
    }
}

impl std::error::Error for KeyParseError {}

impl FromStr for PaletteKey {
    type Err = KeyParseError;

    /// `ctrl`, `alt`, `shift`, `super` joined with `+`, then one key name or one ASCII char.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let err = || KeyParseError(s.to_string());
        let lower = s.to_ascii_lowercase();
        let mut parts: Vec<&str> = lower.split('+').collect();
        // `ctrl++` = ctrl and the `+` key.
        if lower.ends_with("++") {
            parts.truncate(parts.len() - 2);
            parts.push("+");
        }
        let last = parts.pop().filter(|p| !p.is_empty()).ok_or_else(err)?;
        let mut mods = Mods::default();
        for m in parts {
            let slot = match m {
                "ctrl" => &mut mods.ctrl,
                "alt" => &mut mods.alt,
                "shift" => &mut mods.shift,
                "super" => &mut mods.logo,
                _ => return Err(err()),
            };
            if *slot {
                return Err(err());
            }
            *slot = true;
        }
        let key = if let Some((_, k)) = NAMES.iter().find(|(n, _)| *n == last) {
            *k
        } else {
            let mut cs = last.chars();
            match (cs.next(), cs.next()) {
                (Some(c), None) if c.is_ascii_graphic() => Key::Char(c),
                _ => return Err(err()),
            }
        };
        Ok(PaletteKey { key, mods })
    }
}

impl fmt::Display for PaletteKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (on, name) in [
            (self.mods.ctrl, "ctrl+"),
            (self.mods.alt, "alt+"),
            (self.mods.shift, "shift+"),
            (self.mods.logo, "super+"),
        ] {
            if on {
                f.write_str(name)?;
            }
        }
        match self.key {
            Key::Char(' ') => f.write_str("space"),
            Key::Char(c) => write!(f, "{c}"),
            k => {
                let name = NAMES.iter().find(|(_, v)| *v == k).map(|(n, _)| *n);
                f.write_str(name.unwrap_or("?"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_parse_table() {
        let ok: &[(&str, &str)] = &[
            ("ctrl+n", "ctrl+n"),
            ("Ctrl+Enter", "ctrl+enter"),
            ("ctrl+shift+enter", "ctrl+shift+enter"),
            ("shift+ctrl+tab", "ctrl+shift+tab"),
            ("alt+m", "alt+m"),
            ("esc", "esc"),
            ("escape", "esc"),
            ("return", "enter"),
            ("super+space", "super+space"),
            ("ctrl++", "ctrl++"),
            ("ctrl+/", "ctrl+/"),
            ("pagedown", "pagedown"),
        ];
        for (input, want) in ok {
            let k: PaletteKey = input.parse().unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(k.to_string(), *want, "{input}");
            assert_eq!(want.parse::<PaletteKey>().unwrap(), k, "round trip {want}");
        }
        for bad in [
            "",
            "ctrl+",
            "hyper+n",
            "ctrl+ctrl+n",
            "ctrl+nn",
            "ctrl+ü",
            "f13",
        ] {
            assert!(bad.parse::<PaletteKey>().is_err(), "{bad}");
        }
    }

    #[test]
    fn ui_model_default_is_empty_list() {
        let m = UiModel::default();
        assert_eq!(m.view, View::List);
        assert!(m.rows.is_empty() && m.selected.is_none());
        let json = serde_json::to_string(&m.view).unwrap();
        assert_eq!(json, r#"{"type":"list"}"#);
    }
}
