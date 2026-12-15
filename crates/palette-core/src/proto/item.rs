//! Item, prompt step and link entry types shared by both message directions (plan section 3).

use serde::{Deserialize, Serialize};

fn is_false(b: &bool) -> bool {
    !*b
}

/// One row a mode offers. `score` absent = the host fuzzy-ranks on `title` + `subtitle`;
/// present = plugin order kept. `url` / `copy` set and no `actions` = the host performs Enter itself.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<Badge>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub children: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<ItemAction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Stored as `{plugin, mode, id, title}` and replayed as `action{action:"default", item:id}`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub recent: bool,
    /// Enter asks this question first (cap `confirm`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<String>,
    /// The mode answers `preview` for this item (cap `preview`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub preview: bool,
    /// Never recorded in recents or frecency (clipboard, one-off rows).
    #[serde(default, skip_serializing_if = "is_false")]
    pub ephemeral: bool,
    /// Row image (cap `row_images`, stretch U12).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<ItemImage>,
    /// Right-aligned meter accessory (usage, progress): fill `value` and an optional `mark` tick,
    /// both 0..=1 (clamped by the front end).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meter: Option<Meter>,
}

/// `{"value":0.55,"mark":0.47,"tone":"warn"}`: a small bar drawn right of the title.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Meter {
    pub value: f64,
    /// A tick on the track (e.g. pace: how much of the window has passed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<Tone>,
}

impl Meter {
    /// `(value, mark)` clamped to 0..=1; NaN = 0.
    pub fn clamped(&self) -> (f64, Option<f64>) {
        let c = |v: f64| if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) };
        (c(self.value), self.mark.map(c))
    }
}

/// `{"name":"firefox"}` (icon theme name) or `{"path":"/abs/icon.png"}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemImage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

impl Item {
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Item {
            id: id.into(),
            title: title.into(),
            ..Item::default()
        }
    }

    /// Enter is handled by the host without a round trip (`url` or `copy`, no `actions`).
    pub fn host_enter(&self) -> bool {
        self.actions.is_empty() && (self.url.is_some() || self.copy.is_some())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Badge {
    pub text: String,
    pub tone: Tone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    Ok,
    Warn,
    Bad,
    Info,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ItemAction {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// Asked before the action runs (cap `confirm`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<String>,
    /// Listed last in the actions panel, drawn in the bad tone.
    #[serde(default, skip_serializing_if = "is_false")]
    pub destructive: bool,
}

/// One input of a `prompt`. `confirm` passes only when the typed text equals `word`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PromptStep {
    pub name: String,
    pub label: String,
    pub kind: StepKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<Choice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub word: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepKind {
    Text,
    /// Never logged; `--debug` traces print `"***"`.
    Masked,
    Choice,
    Confirm,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    pub id: String,
    pub title: String,
}

/// `ready.contribute`: search engines, assistants and link tools a plugin adds.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Contribute {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub engines: Vec<LinkEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assistants: Vec<LinkEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<LinkEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LinkEntry {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    pub url: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<LinkParam>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// A query parameter as REF `buildLinkUrl`: `{query}` in `value`; `empty` replaces the whole
/// value when nothing is typed (absent: `{query}` becomes empty).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkParam {
    pub key: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub empty: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meter_json_and_clamp() {
        let it: Item = serde_json::from_str(
            r#"{"id":"a","title":"A","meter":{"value":1.4,"mark":-1,"tone":"warn"}}"#,
        )
        .unwrap();
        let m = it.meter.clone().unwrap();
        assert_eq!(m.tone, Some(Tone::Warn));
        assert_eq!(m.clamped(), (1.0, Some(0.0)));
        let nan = Meter {
            value: f64::NAN,
            ..Meter::default()
        };
        assert_eq!(nan.clamped(), (0.0, None));
        // absent = not serialized
        let s = serde_json::to_string(&Item::new("b", "B")).unwrap();
        assert!(!s.contains("meter"), "{s}");
    }
}
