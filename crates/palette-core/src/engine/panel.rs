//! Engine: actions panel content (plan palette-7 lane B1). Pure: what the panel lists for an
//! item and how the filter narrows it. The glue (keys, running a row) is in `seam_b.rs`.
//!
//! Order: the item's own actions (plugin order), then host actions (Copy, Open URL, Copy URL,
//! Pin / Unpin, Reset ranking at the root), destructive rows last (stable).

use crate::proto::Item;

/// Host action ids (never sent to a plugin).
pub const COPY: &str = "host.copy";
pub const OPEN_URL: &str = "host.open_url";
pub const COPY_URL: &str = "host.copy_url";
pub const PIN: &str = "host.pin";
pub use super::pins::RESET_RANKING;
/// Toggles the panel.
pub const PANEL_KEY: &str = "ctrl+k";

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PanelRow {
    pub id: String,
    pub title: String,
    /// Shortcut as written in the item action (`ctrl+d`), drawn as keycaps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default)]
    pub destructive: bool,
    /// A host action (not sent to the plugin).
    #[serde(default)]
    pub host: bool,
}

/// The open panel as drawn: header title, the filtered rows, selection, filter text.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PanelView {
    pub title: String,
    pub rows: Vec<PanelRow>,
    pub selected: usize,
    pub filter: String,
}

fn host(id: &str, title: &str, key: Option<&str>) -> PanelRow {
    PanelRow {
        id: id.into(),
        title: title.into(),
        key: key.map(str::to_string),
        destructive: false,
        host: true,
    }
}

/// Every row of the panel for `item` (`None`: no item selected). `pinned`: `Some(on)` when the
/// item can be pinned; `root`: the main search (Reset ranking).
pub fn rows(item: Option<&Item>, pinned: Option<bool>, root: bool) -> Vec<PanelRow> {
    let mut out: Vec<PanelRow> = Vec::new();
    if let Some(it) = item {
        out.extend(it.actions.iter().map(|a| PanelRow {
            id: a.id.clone(),
            title: a.title.clone(),
            key: a.key.clone(),
            destructive: a.destructive,
            host: false,
        }));
        if let Some(c) = &it.copy
            && it.url.as_deref() != Some(c.as_str())
        {
            out.push(host(COPY, "Copy", None));
        }
        if it.url.is_some() {
            out.push(host(OPEN_URL, "Open URL", None));
            out.push(host(COPY_URL, "Copy URL", None));
        }
    }
    if let Some(on) = pinned {
        out.push(host(
            PIN,
            if on { "Unpin" } else { "Pin" },
            Some(super::pins::PIN_KEY),
        ));
    }
    if root {
        out.push(host(RESET_RANKING, "Reset ranking", None));
    }
    // stable: destructive last
    let (mut keep, bad): (Vec<_>, Vec<_>) = out.into_iter().partition(|r| !r.destructive);
    keep.extend(bad);
    keep
}

/// Rows whose title contains every word of `filter` (case-insensitive).
pub fn filter(all: &[PanelRow], filter: &str) -> Vec<PanelRow> {
    let words: Vec<String> = filter.split_whitespace().map(str::to_lowercase).collect();
    all.iter()
        .filter(|r| {
            let t = r.title.to_lowercase();
            words.iter().all(|w| t.contains(w.as_str()))
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::ItemAction;

    fn act(id: &str, destructive: bool) -> ItemAction {
        ItemAction {
            id: id.into(),
            title: id.to_uppercase(),
            key: None,
            destructive,
            ..ItemAction::default()
        }
    }

    fn ids(r: &[PanelRow]) -> Vec<&str> {
        r.iter().map(|r| r.id.as_str()).collect()
    }

    #[test]
    fn panel_lists_item_then_host_actions() {
        let mut it = Item::new("a", "A");
        it.actions = vec![act("open", false), act("edit", false)];
        it.url = Some("https://x".into());
        it.copy = Some("text".into());
        let r = rows(Some(&it), Some(false), true);
        assert_eq!(
            ids(&r),
            ["open", "edit", COPY, OPEN_URL, COPY_URL, PIN, RESET_RANKING]
        );
        assert_eq!(r[5].title, "Pin");
        assert_eq!(rows(Some(&it), Some(true), false)[5].title, "Unpin");
    }

    #[test]
    fn panel_destructive_last() {
        let mut it = Item::new("a", "A");
        it.actions = vec![act("rm", true), act("open", false)];
        let r = rows(Some(&it), Some(false), false);
        assert_eq!(ids(&r), ["open", PIN, "rm"]);
        assert!(r[2].destructive);
    }

    #[test]
    fn filter_words_case_insensitive() {
        let r = rows(None, Some(false), true);
        assert_eq!(ids(&filter(&r, "RES rank")), [RESET_RANKING]);
        assert_eq!(filter(&r, "").len(), 2);
        assert!(filter(&r, "zzz").is_empty());
    }
}
