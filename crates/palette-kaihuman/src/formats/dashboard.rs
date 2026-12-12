//! The repo's `<app>/.dashboard.config.json`: read, resolve, edit. REF
//! `core/src/models/dashboard-config.ts` + `dashboard-edit.ts`, plus the navbar list (key `navbar`,
//! kh plan section 9.3) and `files.recentlyOpened`.
//!
//! Edits work on an order-preserving copy of the raw JSON (serde_json's `Value` sorts keys), so
//! fields and items this code does not know survive a round trip and the text matches what the
//! console writes (`JSON.stringify(raw, null, 2)`, no trailing newline).

use std::fmt;

use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Number, Value};

/// Name of the config file inside the app folder.
pub const DASHBOARD_CONFIG_FILE: &str = ".dashboard.config.json";

/// Ids the navbar accepts (`models/types.ts` NavItemId), in the console's catalog order.
pub const NAVBAR_IDS: [&str; 12] = [
    "dashboard",
    "files",
    "board",
    "tasks",
    "shortcuts",
    "wiki",
    "knowledge",
    "actionLog",
    "ideas",
    "business",
    "graph",
    "commits",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DashboardWorkspace {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DashboardEntry {
    pub path: String,
    pub dashboard: String,
    pub skip_on_mobile: bool,
}

/// The typed view of the config (what the console reads).
#[derive(Clone, Debug, PartialEq)]
pub struct DashboardConfig {
    pub version: i64,
    pub dashboards: Vec<DashboardWorkspace>,
    pub entries: Vec<DashboardEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedDashboard {
    pub id: String,
    pub name: String,
    /// Tree paths in entry order.
    pub paths: Vec<String>,
}

fn default_dashboard() -> DashboardWorkspace {
    DashboardWorkspace {
        id: "default".into(),
        name: "Main".into(),
    }
}

fn default_config() -> DashboardConfig {
    DashboardConfig {
        version: 1,
        dashboards: vec![default_dashboard()],
        entries: vec![],
    }
}

/// Anything unreadable is one empty "Main" dashboard; malformed items are dropped one by one.
pub fn parse_dashboard_config(text: Option<&str>) -> DashboardConfig {
    let Some(text) = text.filter(|t| !t.is_empty()) else {
        return default_config();
    };
    let Ok(Value::Object(raw)) = serde_json::from_str::<Value>(text) else {
        return default_config();
    };
    let items = |key: &str| {
        raw.get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let str_of = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(String::from);
    let dashboards: Vec<_> = items("dashboards")
        .iter()
        .filter_map(|d| {
            Some(DashboardWorkspace {
                id: str_of(d, "id")?,
                name: str_of(d, "name")?,
            })
        })
        .collect();
    let entries = items("entries")
        .iter()
        .filter_map(|e| {
            Some(DashboardEntry {
                path: str_of(e, "path")?,
                dashboard: str_of(e, "dashboard")?,
                skip_on_mobile: e.get("skipOnMobile") == Some(&Value::Bool(true)),
            })
        })
        .collect();
    DashboardConfig {
        version: raw.get("version").and_then(Value::as_i64).unwrap_or(1),
        dashboards: if dashboards.is_empty() {
            vec![default_dashboard()]
        } else {
            dashboards
        },
        entries,
    }
}

/// `.kh` unless the repository still uses the legacy `.lifeos` folder.
pub fn app_folder_for(tree_paths: &[String]) -> &'static str {
    if tree_paths.iter().any(|p| p.starts_with(".kh/")) {
        ".kh"
    } else if tree_paths.iter().any(|p| p.starts_with(".lifeos/")) {
        ".lifeos"
    } else {
        ".kh"
    }
}

/// `<app folder>/.dashboard.config.json` for this tree.
pub fn dashboard_config_path(tree_paths: &[String]) -> String {
    format!("{}/{DASHBOARD_CONFIG_FILE}", app_folder_for(tree_paths))
}

fn modern(path: &str) -> String {
    match path.strip_prefix(".lifeos/") {
        Some(rest) => format!(".kh/{rest}"),
        None => path.to_string(),
    }
}

/// The console's rules: legacy `.lifeos/` maps to `.kh/`, entries whose file is not in the tree
/// vanish, entry order is kept; `mobile` also honours `skipOnMobile`.
pub fn resolve_dashboards(
    config: &DashboardConfig,
    tree_paths: &[String],
    mobile: bool,
) -> Vec<ResolvedDashboard> {
    let entries: Vec<(String, &str)> = config
        .entries
        .iter()
        .filter(|e| !(mobile && e.skip_on_mobile))
        .map(|e| (modern(&e.path), e.dashboard.as_str()))
        .filter(|(p, _)| tree_paths.contains(p))
        .collect();
    config
        .dashboards
        .iter()
        .map(|d| ResolvedDashboard {
            id: d.id.clone(),
            name: d.name.clone(),
            paths: entries
                .iter()
                .filter(|(_, id)| *id == d.id)
                .map(|(p, _)| p.clone())
                .collect(),
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Order-preserving raw JSON

#[derive(Clone, Debug, PartialEq)]
enum J {
    Null,
    Bool(bool),
    Num(Number),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

impl J {
    fn get(&self, key: &str) -> Option<&J> {
        match self {
            J::Obj(fields) => fields.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn str_of(&self, key: &str) -> Option<&str> {
        match self.get(key) {
            Some(J::Str(s)) => Some(s),
            _ => None,
        }
    }

    /// JS assignment: replaces in place, else appends.
    fn set(&mut self, key: &str, value: J) {
        if let J::Obj(fields) = self {
            match fields.iter_mut().find(|(k, _)| k == key) {
                Some((_, v)) => *v = value,
                None => fields.push((key.to_string(), value)),
            }
        }
    }
}

impl Serialize for J {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            J::Null => s.serialize_unit(),
            J::Bool(b) => s.serialize_bool(*b),
            J::Num(n) => n.serialize(s),
            J::Str(v) => s.serialize_str(v),
            J::Arr(items) => {
                let mut seq = s.serialize_seq(Some(items.len()))?;
                for item in items {
                    seq.serialize_element(item)?;
                }
                seq.end()
            }
            J::Obj(fields) => {
                let mut map = s.serialize_map(Some(fields.len()))?;
                for (k, v) in fields {
                    map.serialize_entry(k, v)?;
                }
                map.end()
            }
        }
    }
}

impl<'de> Deserialize<'de> for J {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = J;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("any JSON value")
            }
            fn visit_unit<E>(self) -> Result<J, E> {
                Ok(J::Null)
            }
            fn visit_bool<E>(self, v: bool) -> Result<J, E> {
                Ok(J::Bool(v))
            }
            fn visit_i64<E>(self, v: i64) -> Result<J, E> {
                Ok(J::Num(v.into()))
            }
            fn visit_u64<E>(self, v: u64) -> Result<J, E> {
                Ok(J::Num(v.into()))
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> Result<J, E> {
                Number::from_f64(v)
                    .map(J::Num)
                    .ok_or_else(|| E::custom("not a finite number"))
            }
            fn visit_str<E>(self, v: &str) -> Result<J, E> {
                Ok(J::Str(v.to_string()))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<J, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = a.next_element()? {
                    items.push(item);
                }
                Ok(J::Arr(items))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<J, A::Error> {
                let mut obj = J::Obj(Vec::new());
                while let Some((k, v)) = a.next_entry::<String, J>()? {
                    obj.set(&k, v);
                }
                Ok(obj)
            }
        }
        d.deserialize_any(V)
    }
}

fn to_text(raw: &J) -> String {
    serde_json::to_string_pretty(raw).expect("json serializes")
}

fn is_dashboard(v: &J) -> bool {
    v.str_of("id").is_some() && v.str_of("name").is_some()
}

fn is_entry(v: &J) -> bool {
    v.str_of("path").is_some() && v.str_of("dashboard").is_some()
}

fn same_path(entry_path: &str, path: &str) -> bool {
    modern(entry_path) == modern(path)
}

fn on_tile(e: &J, dashboard: &str, path: &str) -> bool {
    is_entry(e)
        && e.str_of("dashboard") == Some(dashboard)
        && e.str_of("path").is_some_and(|p| same_path(p, path))
}

fn dashboard_id(d: &J) -> Option<&str> {
    if is_dashboard(d) {
        d.str_of("id")
    } else {
        None
    }
}

fn items_of(raw: &J, key: &str) -> Vec<J> {
    match raw.get(key) {
        Some(J::Arr(items)) => items.clone(),
        _ => Vec::new(),
    }
}

/// `text` as an editable object; an error when saving over it would lose hand-written content.
fn base(text: Option<&str>) -> Result<J, String> {
    let Some(text) = text.filter(|t| !t.trim().is_empty()) else {
        return Ok(J::Obj(vec![
            ("version".into(), J::Num(1.into())),
            ("dashboards".into(), J::Arr(vec![])),
            ("entries".into(), J::Arr(vec![])),
            ("files".into(), J::Obj(vec![])),
        ]));
    };
    match serde_json::from_str::<J>(text) {
        Err(_) => Err(
            "The dashboard config is not valid JSON. Fix it in the web console first.".to_string(),
        ),
        Ok(raw @ J::Obj(_)) => Ok(raw),
        Ok(_) => Err("The dashboard config is not a JSON object.".to_string()),
    }
}

// ---------------------------------------------------------------------------------------------
// Edits

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DashboardEdit {
    AddDashboard {
        id: String,
        name: String,
    },
    RenameDashboard {
        id: String,
        name: String,
    },
    MoveDashboard {
        id: String,
        to: usize,
    },
    DeleteDashboard {
        id: String,
    },
    AddTile {
        dashboard: String,
        path: String,
    },
    RemoveTile {
        dashboard: String,
        path: String,
    },
    /// `paths` is the new order of the tiles the caller shows; entries it omits keep their slots.
    ReorderTiles {
        dashboard: String,
        paths: Vec<String>,
    },
    MoveTile {
        dashboard: String,
        path: String,
        to: String,
    },
    HideTileOnMobile {
        dashboard: String,
        path: String,
    },
}

fn obj(fields: &[(&str, &str)]) -> J {
    J::Obj(
        fields
            .iter()
            .map(|(k, v)| (k.to_string(), J::Str(v.to_string())))
            .collect(),
    )
}

fn apply(raw: &mut J, edit: &DashboardEdit) -> Result<(), String> {
    const GONE: &str = "That dashboard no longer exists.";
    const TILE_GONE: &str = "That tile is no longer on this dashboard.";
    const NO_NAME: &str = "Give the dashboard a name.";
    let mut dashboards = items_of(raw, "dashboards");
    // No valid dashboard reads as one "Main", so editing one makes it real.
    if !dashboards.iter().any(is_dashboard) {
        dashboards.push(obj(&[("id", "default"), ("name", "Main")]));
    }
    let mut entries = items_of(raw, "entries");
    let index_of = |ds: &[J], id: &str| ds.iter().position(|d| dashboard_id(d) == Some(id));

    match edit {
        DashboardEdit::AddDashboard { id, name } => {
            let name = name.trim();
            if name.is_empty() {
                return Err(NO_NAME.into());
            }
            if index_of(&dashboards, id).is_some() {
                return Err("That dashboard already exists.".into());
            }
            dashboards.push(obj(&[("id", id), ("name", name)]));
        }
        DashboardEdit::RenameDashboard { id, name } => {
            let name = name.trim();
            if name.is_empty() {
                return Err(NO_NAME.into());
            }
            let i = index_of(&dashboards, id).ok_or(GONE)?;
            dashboards[i].set("name", J::Str(name.to_string()));
        }
        DashboardEdit::MoveDashboard { id, to } => {
            let from = index_of(&dashboards, id).ok_or(GONE)?;
            let item = dashboards.remove(from);
            dashboards.insert((*to).min(dashboards.len()), item);
        }
        DashboardEdit::DeleteDashboard { id } => {
            let i = index_of(&dashboards, id).ok_or(GONE)?;
            if dashboards.iter().filter(|d| is_dashboard(d)).count() <= 1 {
                return Err("Cannot delete the last dashboard.".into());
            }
            dashboards.remove(i);
            // Its tiles' files stay in the repository; only their placement goes.
            entries.retain(|e| !(is_entry(e) && e.str_of("dashboard") == Some(id)));
        }
        DashboardEdit::AddTile { dashboard, path } => {
            if index_of(&dashboards, dashboard).is_none() {
                return Err(GONE.into());
            }
            if !entries.iter().any(|e| on_tile(e, dashboard, path)) {
                entries.push(obj(&[("path", path), ("dashboard", dashboard)]));
            }
        }
        DashboardEdit::RemoveTile { dashboard, path } => {
            entries.retain(|e| !on_tile(e, dashboard, path));
        }
        DashboardEdit::ReorderTiles { dashboard, paths } => {
            let slots: Vec<usize> = entries
                .iter()
                .enumerate()
                .filter(|(_, e)| {
                    is_entry(e)
                        && e.str_of("dashboard") == Some(dashboard)
                        && paths
                            .iter()
                            .any(|p| e.str_of("path").is_some_and(|ep| same_path(ep, p)))
                })
                .map(|(i, _)| i)
                .collect();
            let ordered: Vec<J> = paths
                .iter()
                .flat_map(|p| {
                    slots
                        .iter()
                        .map(|&i| &entries[i])
                        .filter(|e| e.str_of("path").is_some_and(|ep| same_path(ep, p)))
                })
                .cloned()
                .collect();
            // Duplicates in `paths` would place an entry twice; refuse rather than write that.
            if ordered.len() != slots.len() {
                return Err("The tile order is out of date.".into());
            }
            for (slot, entry) in slots.into_iter().zip(ordered) {
                entries[slot] = entry;
            }
        }
        DashboardEdit::MoveTile {
            dashboard,
            path,
            to,
        } => {
            if index_of(&dashboards, to).is_none() {
                return Err(GONE.into());
            }
            let moving = entries
                .iter()
                .find(|e| on_tile(e, dashboard, path))
                .cloned()
                .ok_or(TILE_GONE)?;
            entries.retain(|e| !on_tile(e, dashboard, path));
            if !entries.iter().any(|e| on_tile(e, to, path)) {
                let mut moved = moving;
                moved.set("dashboard", J::Str(to.clone()));
                entries.push(moved);
            }
        }
        DashboardEdit::HideTileOnMobile { dashboard, path } => {
            let mut found = false;
            for e in entries.iter_mut().filter(|e| on_tile(e, dashboard, path)) {
                e.set("skipOnMobile", J::Bool(true));
                found = true;
            }
            if !found {
                return Err(TILE_GONE.into());
            }
        }
    }
    raw.set("dashboards", J::Arr(dashboards));
    raw.set("entries", J::Arr(entries));
    Ok(())
}

/// Applies `edits` in order to the config text (`None` = no file yet) and returns the text to
/// save, formatted as the console writes it. Nothing is saved on the first error (the message is
/// the console's).
pub fn apply_dashboard_edits(
    text: Option<&str>,
    edits: &[DashboardEdit],
) -> Result<String, String> {
    let mut raw = base(text)?;
    for edit in edits {
        apply(&mut raw, edit)?;
    }
    Ok(to_text(&raw))
}

/// A new id in the console's `d<timestamp>` style that no dashboard in `text` uses yet.
pub fn new_dashboard_id(text: Option<&str>, now: i64) -> String {
    let taken: Vec<String> = match text.map(serde_json::from_str::<J>) {
        Some(Ok(raw)) => items_of(&raw, "dashboards")
            .iter()
            .filter_map(|d| dashboard_id(d).map(String::from))
            .collect(),
        _ => vec![],
    };
    let mut n = now;
    while taken.contains(&format!("d{n}")) {
        n += 1;
    }
    format!("d{n}")
}

/// For `ops/files.rs` (a rename or delete in the tree): points every tile at `from` (a file, or a
/// folder: every path below `from/`) at `to`, or drops it when `to` is `None`. Returns the new
/// text, or `None` when no entry changed (or the text is missing or unreadable: never rewritten).
/// Stored legacy `.lifeos/` paths match their `.kh/` form and are rewritten to `to` as given.
pub fn retarget_tiles(text: &str, from: &str, to: Option<&str>) -> Option<String> {
    let mut raw = base(Some(text)).ok()?;
    let from = modern(from);
    let below = format!("{from}/");
    let mut changed = false;
    let mut out = Vec::new();
    for mut e in items_of(&raw, "entries") {
        let hit = if is_entry(&e) {
            let p = modern(e.str_of("path").unwrap_or_default());
            if p == from {
                Some(to.map(String::from))
            } else {
                p.strip_prefix(&below)
                    .map(|rest| to.map(|t| format!("{t}/{rest}")))
            }
        } else {
            None
        };
        match hit {
            None => out.push(e),
            Some(None) => changed = true,
            Some(Some(new_path)) => {
                changed = true;
                e.set("path", J::Str(new_path));
                out.push(e);
            }
        }
    }
    if !changed {
        return None;
    }
    raw.set("entries", J::Arr(out));
    Some(to_text(&raw))
}

// ---------------------------------------------------------------------------------------------
// Navbar and recent files

/// The navbar the console shows with no `navbar` key (`navbar-items.ts`).
pub fn default_navbar(business: bool) -> Vec<String> {
    let mut ids: Vec<String> = ["dashboard", "files", "board", "ideas", "shortcuts"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    if business {
        ids.push("business".into());
    }
    ids
}

/// The `navbar` list of the config, `None` when the file, the key or a list of strings is missing.
pub fn read_navbar(text: Option<&str>) -> Option<Vec<String>> {
    let raw = serde_json::from_str::<Value>(text?).ok()?;
    let items = raw.get("navbar")?.as_array()?;
    Some(
        items
            .iter()
            .filter_map(|v| v.as_str().map(String::from))
            .collect(),
    )
}

/// Checks `ids` against [`NAVBAR_IDS`] (no unknown, no duplicates, not empty).
pub fn check_navbar(ids: &[String]) -> Result<(), String> {
    if ids.is_empty() {
        return Err("The navbar needs at least one item.".into());
    }
    for (i, id) in ids.iter().enumerate() {
        if !NAVBAR_IDS.contains(&id.as_str()) {
            return Err(format!(
                "Unknown navbar item \"{id}\" (one of {}).",
                NAVBAR_IDS.join(" ")
            ));
        }
        if ids[..i].contains(id) {
            return Err(format!("Navbar item \"{id}\" is listed twice."));
        }
    }
    Ok(())
}

/// The config text with `navbar` set to `ids` (validated); other keys keep their place.
pub fn set_navbar(text: Option<&str>, ids: &[String]) -> Result<String, String> {
    check_navbar(ids)?;
    let mut raw = base(text)?;
    raw.set(
        "navbar",
        J::Arr(ids.iter().map(|i| J::Str(i.clone())).collect()),
    );
    Ok(to_text(&raw))
}

/// `files.recentlyOpened` (most recent first, as the console stores it); empty when absent.
pub fn recent_files(text: Option<&str>) -> Vec<String> {
    let Some(Ok(raw)) = text.map(serde_json::from_str::<Value>) else {
        return vec![];
    };
    raw.pointer("/files/recentlyOpened")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const LEGACY: &str = r#"{
  "version": 1,
  "dashboards": [{ "id": "default", "name": "Main" }],
  "entries": [
    { "path": ".lifeos/a.todos.md", "dashboard": "default" },
    { "path": ".lifeos/b.habit.csv", "dashboard": "default" },
    { "path": ".lifeos/gone.events.csv", "dashboard": "default" }
  ],
  "files": {}
}"#;

    const MALFORMED: &str = r#"{
  "dashboards": [{ "id": "ok", "name": "Fine" }, { "id": 3 }, "nope", { "id": "noname" }],
  "entries": [
    { "path": ".kh/a.todos.md", "dashboard": "ok" },
    { "path": 7, "dashboard": "ok" },
    { "dashboard": "ok" },
    { "path": ".kh/b.habit.csv", "dashboard": 1 },
    null,
    { "path": ".kh/c.habit.csv", "dashboard": "ok", "skipOnMobile": "yes" }
  ]
}"#;

    const SEED: &str = r#"{
  "version": 1,
  "dashboards": [
    { "id": "overview", "name": "Overview" },
    { "id": "finance", "name": "Finance" },
    { "id": "reading", "name": "Reading" }
  ],
  "entries": [
    { "path": ".kh/projects.todos.md", "dashboard": "overview" },
    { "path": ".kh/work.timetracking.csv", "dashboard": "overview" },
    { "path": ".kh/health.habit.csv", "dashboard": "overview" },
    { "path": ".kh/personal.events.csv", "dashboard": "overview" },
    { "path": ".kh/board.board-overview.json", "dashboard": "overview" },
    { "path": ".kh/daily.actionlog.md", "dashboard": "overview" },
    { "path": ".kh/world.timezones.json", "dashboard": "overview" },
    { "path": ".kh/monthly.budget.csv", "dashboard": "finance" },
    { "path": ".kh/portfolio.stocks.csv", "dashboard": "finance" },
    { "path": ".kh/utilities.consumption.csv", "dashboard": "finance" },
    { "path": ".kh/metrics.data-collection.csv", "dashboard": "finance" },
    { "path": ".kh/reading.readitlater.json", "dashboard": "reading" },
    { "path": ".kh/browser.bookmarks.json", "dashboard": "reading" },
    { "path": ".kh/news.rss.json", "dashboard": "reading" }
  ],
  "theme": "nexus",
  "files": {}
}"#;

    const STORIES: &str = r#"{
  "version": 1,
  "dashboards": [
    { "id": "d0", "name": "Main" },
    { "id": "d1", "name": "Goals" },
    { "id": "d2", "name": "Learning" },
    { "id": "d3", "name": "Finance" },
    { "id": "d4", "name": "Health & Fitness" },
    { "id": "d5", "name": "Archive 2023" }
  ],
  "entries": [
    { "path": "test2.habit.csv", "dashboard": "d0", "skipOnMobile": false },
    { "path": "my2.achievements.md", "dashboard": "d1", "skipOnMobile": false },
    { "path": "generic-test/generic-other.csv.md", "dashboard": "d3", "skipOnMobile": false },
    { "path": "test-todos.todos.md", "dashboard": "d2", "skipOnMobile": false },
    { "path": "reditlater.readitlater.json", "dashboard": "d2", "skipOnMobile": true }
  ],
  "files": {}
}"#;

    fn main_ws() -> DashboardWorkspace {
        default_dashboard()
    }

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parse_defaults_for_unreadable_text() {
        for text in [
            None,
            Some(""),
            Some("not json"),
            Some("[]"),
            Some("\"x\""),
            Some("null"),
        ] {
            let c = parse_dashboard_config(text);
            assert_eq!(c.dashboards, vec![main_ws()], "{text:?}");
            assert!(c.entries.is_empty());
        }
    }

    #[test]
    fn parse_defaults_dashboards_when_arrays_missing() {
        let c = parse_dashboard_config(Some(r#"{"version":2}"#));
        assert_eq!(c.version, 2);
        assert_eq!(c.dashboards, vec![main_ws()]);
        assert!(c.entries.is_empty());
    }

    #[test]
    fn parse_keeps_the_seed_in_order() {
        let c = parse_dashboard_config(Some(SEED));
        let ids: Vec<_> = c.dashboards.iter().map(|d| d.id.as_str()).collect();
        assert_eq!(ids, ["overview", "finance", "reading"]);
        assert_eq!(c.entries.len(), 14);
    }

    #[test]
    fn parse_drops_malformed_items() {
        let c = parse_dashboard_config(Some(MALFORMED));
        assert_eq!(
            c.dashboards,
            vec![DashboardWorkspace {
                id: "ok".into(),
                name: "Fine".into()
            }]
        );
        let paths: Vec<_> = c.entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, [".kh/a.todos.md", ".kh/c.habit.csv"]);
        assert!(c.entries.iter().all(|e| !e.skip_on_mobile));
    }

    fn tree_of(c: &DashboardConfig) -> Vec<String> {
        c.entries.iter().map(|e| e.path.clone()).collect()
    }

    #[test]
    fn resolve_splits_the_seed_into_pages() {
        let c = parse_dashboard_config(Some(SEED));
        let pages = resolve_dashboards(&c, &tree_of(&c), false);
        let shape: Vec<_> = pages
            .iter()
            .map(|p| (p.name.as_str(), p.paths.len()))
            .collect();
        assert_eq!(shape, [("Overview", 7), ("Finance", 4), ("Reading", 3)]);
        assert_eq!(pages[0].paths[0], ".kh/projects.todos.md");
    }

    #[test]
    fn resolve_drops_entries_missing_from_the_tree() {
        let c = parse_dashboard_config(Some(SEED));
        let pages = resolve_dashboards(&c, &strings(&[".kh/projects.todos.md"]), false);
        let paths: Vec<_> = pages.iter().map(|p| p.paths.clone()).collect();
        assert_eq!(
            paths,
            vec![strings(&[".kh/projects.todos.md"]), vec![], vec![]]
        );
    }

    #[test]
    fn resolve_honours_skip_on_mobile_only_for_mobile() {
        let c = parse_dashboard_config(Some(STORIES));
        let tree = tree_of(&c);
        let all = resolve_dashboards(&c, &tree, false);
        let mobile = resolve_dashboards(&c, &tree, true);
        let d2 = |ps: &[ResolvedDashboard]| ps.iter().find(|p| p.id == "d2").unwrap().paths.clone();
        assert_eq!(
            d2(&all),
            strings(&["test-todos.todos.md", "reditlater.readitlater.json"])
        );
        assert_eq!(d2(&mobile), strings(&["test-todos.todos.md"]));
        assert!(mobile.iter().any(|p| p.name == "Health & Fitness"));
    }

    #[test]
    fn resolve_rewrites_legacy_paths() {
        let c = parse_dashboard_config(Some(LEGACY));
        let pages = resolve_dashboards(&c, &strings(&[".kh/a.todos.md", ".kh/b.habit.csv"]), false);
        assert_eq!(
            pages,
            vec![ResolvedDashboard {
                id: "default".into(),
                name: "Main".into(),
                paths: strings(&[".kh/a.todos.md", ".kh/b.habit.csv"]),
            }]
        );
    }

    #[test]
    fn resolve_shows_nothing_for_a_malformed_config() {
        let c = parse_dashboard_config(Some("{"));
        let pages = resolve_dashboards(&c, &strings(&[".kh/a.todos.md"]), false);
        assert_eq!(pages.len(), 1);
        assert!(pages[0].paths.is_empty());
    }

    #[test]
    fn config_path_prefers_kh_then_lifeos() {
        assert_eq!(app_folder_for(&strings(&[".lifeos/x", ".kh/y"])), ".kh");
        assert_eq!(
            dashboard_config_path(&strings(&[".lifeos/x.md"])),
            ".lifeos/.dashboard.config.json"
        );
        assert_eq!(dashboard_config_path(&[]), ".kh/.dashboard.config.json");
    }

    // --- edits -------------------------------------------------------------------------------

    fn config() -> String {
        r#"{
  "version": 1,
  "theme": "amethyst",
  "navbar": ["dashboard", "files"],
  "files": { "recentlyOpened": [".kh/a.todos.md"], "quickNotes": [".kh/n.md"] },
  "future": { "keep": true },
  "dashboards": [
    { "id": "main", "name": "Main", "icon": "sun" },
    { "id": "fin", "name": "Finance" }
  ],
  "entries": [
    { "path": ".kh/a.todos.md", "dashboard": "main", "skipOnMobile": false, "size": "L" },
    { "path": ".kh/web.csv", "dashboard": "main", "skipOnMobile": true },
    { "path": ".lifeos/b.habit.csv", "dashboard": "main" },
    { "path": ".kh/c.budget.csv", "dashboard": "fin" },
    { "path": ".kh/d.events.csv", "dashboard": "main" }
  ]
}"#
        .to_string()
    }

    /// The text `JSON.stringify(JSON.parse(CONFIG), null, 2)` gives: source key order kept.
    fn config_pretty() -> String {
        to_text(&serde_json::from_str::<J>(&config()).unwrap())
    }

    fn edit(text: Option<&str>, edits: &[DashboardEdit]) -> Value {
        serde_json::from_str(&apply_dashboard_edits(text, edits).unwrap()).unwrap()
    }

    fn error(text: Option<&str>, edits: &[DashboardEdit]) -> String {
        apply_dashboard_edits(text, edits).unwrap_err()
    }

    fn paths_of(cfg: &Value, id: &str) -> Vec<String> {
        let tree = strings(&[
            ".kh/a.todos.md",
            ".kh/web.csv",
            ".kh/b.habit.csv",
            ".kh/c.budget.csv",
            ".kh/d.events.csv",
            ".kh/e.rss.json",
        ]);
        let c = parse_dashboard_config(Some(&cfg.to_string()));
        resolve_dashboards(&c, &tree, true)
            .into_iter()
            .find(|d| d.id == id)
            .unwrap()
            .paths
    }

    fn ids(cfg: &Value) -> Vec<&str> {
        cfg["dashboards"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["id"].as_str().unwrap())
            .collect()
    }

    fn tile(dashboard: &str, path: &str) -> (String, String) {
        (dashboard.into(), path.into())
    }

    fn add_tile(d: &str, p: &str) -> DashboardEdit {
        let (dashboard, path) = tile(d, p);
        DashboardEdit::AddTile { dashboard, path }
    }

    #[test]
    fn edit_keeps_unknown_fields_and_items() {
        let out = edit(
            Some(&config()),
            &[DashboardEdit::RenameDashboard {
                id: "fin".into(),
                name: "Money".into(),
            }],
        );
        let mut expected: Value = serde_json::from_str(&config()).unwrap();
        expected["dashboards"][1] = json!({"id": "fin", "name": "Money"});
        assert_eq!(out, expected);
    }

    #[test]
    fn edit_writes_the_console_format_in_source_order() {
        let text = apply_dashboard_edits(Some(&config()), &[]).unwrap();
        assert_eq!(text, config_pretty());
        // Keys keep the source order (serde_json::Value would sort them).
        assert!(
            text.starts_with("{\n  \"version\": 1,\n  \"theme\": \"amethyst\",\n  \"navbar\": [")
        );
        assert!(!text.ends_with('\n'));
        assert!(text.contains("\"future\": {\n    \"keep\": true\n  }"));
    }

    #[test]
    fn edit_refuses_a_config_that_is_not_valid_json() {
        let e = error(Some("{oops"), &[add_tile("default", "x.todos.md")]);
        assert!(e.contains("not valid JSON"), "{e}");
        assert!(error(Some("[1]"), &[]).contains("not a JSON object"));
    }

    #[test]
    fn edit_creates_a_config_from_nothing() {
        let text = apply_dashboard_edits(None, &[add_tile("default", ".kh/a.todos.md")]).unwrap();
        assert_eq!(
            text,
            "{\n  \"version\": 1,\n  \"dashboards\": [\n    {\n      \"id\": \"default\",\n      \"name\": \"Main\"\n    }\n  ],\n  \"entries\": [\n    {\n      \"path\": \".kh/a.todos.md\",\n      \"dashboard\": \"default\"\n    }\n  ],\n  \"files\": {}\n}"
        );
    }

    #[test]
    fn edit_adds_renames_moves_and_deletes_dashboards() {
        let step = |text: &Value, e: DashboardEdit| edit(Some(&text.to_string()), &[e]);
        let mut out = edit(
            Some(&config()),
            &[DashboardEdit::AddDashboard {
                id: "d1".into(),
                name: "  Reading ".into(),
            }],
        );
        let names: Vec<_> = out["dashboards"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(names, ["Main", "Finance", "Reading"]);
        out = step(
            &out,
            DashboardEdit::MoveDashboard {
                id: "d1".into(),
                to: 0,
            },
        );
        assert_eq!(ids(&out), ["d1", "main", "fin"]);
        out = step(
            &out,
            DashboardEdit::MoveDashboard {
                id: "d1".into(),
                to: 99,
            },
        );
        assert_eq!(ids(&out), ["main", "fin", "d1"]);
        out = step(&out, DashboardEdit::DeleteDashboard { id: "fin".into() });
        assert_eq!(ids(&out), ["main", "d1"]);
        let entries = out["entries"].as_array().unwrap();
        assert!(entries.iter().all(|e| e["dashboard"] != "fin"));
        assert_eq!(entries.len(), 4);
    }

    #[test]
    fn edit_rejects_bad_dashboard_edits() {
        let c = config();
        let add = |id: &str, name: &str| DashboardEdit::AddDashboard {
            id: id.into(),
            name: name.into(),
        };
        assert!(error(Some(&c), &[add("x", "  ")]).contains("name"));
        assert!(error(Some(&c), &[add("fin", "F")]).contains("exists"));
        assert!(
            error(
                Some(&c),
                &[DashboardEdit::RenameDashboard {
                    id: "nope".into(),
                    name: "F".into()
                }]
            )
            .contains("no longer")
        );
        let del = |id: &str| DashboardEdit::DeleteDashboard { id: id.into() };
        assert!(error(Some(&c), &[del("fin"), del("main")]).contains("last"));
    }

    #[test]
    fn new_dashboard_id_skips_taken_ids() {
        let text = json!({"dashboards": [{"id": "d5", "name": "A"}, {"id": "d6", "name": "B"}]})
            .to_string();
        assert_eq!(new_dashboard_id(Some(&text), 5), "d7");
        assert_eq!(new_dashboard_id(None, 5), "d5");
        assert_eq!(new_dashboard_id(Some("{bad"), 5), "d5");
    }

    #[test]
    fn edit_adds_a_tile_once_and_removes_it() {
        let out = edit(Some(&config()), &[add_tile("main", ".kh/e.rss.json")]);
        assert_eq!(
            paths_of(&out, "main"),
            strings(&[
                ".kh/a.todos.md",
                ".kh/b.habit.csv",
                ".kh/d.events.csv",
                ".kh/e.rss.json"
            ])
        );
        let again = edit(
            Some(&out.to_string()),
            &[add_tile("main", ".kh/e.rss.json")],
        );
        assert_eq!(
            again["entries"].as_array().unwrap().len(),
            out["entries"].as_array().unwrap().len()
        );
        // A legacy .lifeos path is the same tile as its .kh form.
        let out = edit(
            Some(&config()),
            &[DashboardEdit::RemoveTile {
                dashboard: "main".into(),
                path: ".kh/b.habit.csv".into(),
            }],
        );
        assert_eq!(
            paths_of(&out, "main"),
            strings(&[".kh/a.todos.md", ".kh/d.events.csv"])
        );
        assert!(error(Some(&config()), &[add_tile("nope", "x")]).contains("no longer"));
    }

    #[test]
    fn edit_reorders_shown_tiles_leaving_hidden_in_their_slots() {
        let out = edit(
            Some(&config()),
            &[DashboardEdit::ReorderTiles {
                dashboard: "main".into(),
                paths: strings(&[".kh/d.events.csv", ".kh/a.todos.md", ".kh/b.habit.csv"]),
            }],
        );
        assert_eq!(
            paths_of(&out, "main"),
            strings(&[".kh/d.events.csv", ".kh/a.todos.md", ".kh/b.habit.csv"])
        );
        assert_eq!(
            out["entries"][1],
            json!({"path": ".kh/web.csv", "dashboard": "main", "skipOnMobile": true})
        );
        assert_eq!(
            out["entries"][3],
            json!({"path": ".kh/c.budget.csv", "dashboard": "fin"})
        );
        assert_eq!(
            out["entries"][2],
            json!({"path": ".kh/a.todos.md", "dashboard": "main", "skipOnMobile": false, "size": "L"})
        );
        // The stored legacy path is not rewritten by a reorder.
        assert_eq!(
            out["entries"][4],
            json!({"path": ".lifeos/b.habit.csv", "dashboard": "main"})
        );
    }

    #[test]
    fn edit_refuses_an_order_that_lists_a_tile_twice() {
        let e = error(
            Some(&config()),
            &[DashboardEdit::ReorderTiles {
                dashboard: "main".into(),
                paths: strings(&[".kh/a.todos.md", ".kh/a.todos.md"]),
            }],
        );
        assert!(e.contains("out of date"));
    }

    #[test]
    fn edit_moves_a_tile_keeping_its_fields() {
        let mv = |path: &str| DashboardEdit::MoveTile {
            dashboard: "main".into(),
            path: path.into(),
            to: "fin".into(),
        };
        let out = edit(Some(&config()), &[mv(".kh/a.todos.md")]);
        assert_eq!(
            paths_of(&out, "main"),
            strings(&[".kh/b.habit.csv", ".kh/d.events.csv"])
        );
        assert_eq!(
            paths_of(&out, "fin"),
            strings(&[".kh/c.budget.csv", ".kh/a.todos.md"])
        );
        assert_eq!(
            out["entries"].as_array().unwrap().last().unwrap(),
            &json!({"path": ".kh/a.todos.md", "dashboard": "fin", "skipOnMobile": false, "size": "L"})
        );
        assert!(error(Some(&config()), &[mv("zz")]).contains("no longer"));
    }

    #[test]
    fn edit_hides_a_tile_on_mobile_only() {
        let out = edit(
            Some(&config()),
            &[DashboardEdit::HideTileOnMobile {
                dashboard: "main".into(),
                path: ".kh/d.events.csv".into(),
            }],
        );
        assert_eq!(
            paths_of(&out, "main"),
            strings(&[".kh/a.todos.md", ".kh/b.habit.csv"])
        );
        assert_eq!(
            out["entries"][4],
            json!({"path": ".kh/d.events.csv", "dashboard": "main", "skipOnMobile": true})
        );
    }

    #[test]
    fn edit_applies_nothing_when_a_later_edit_fails() {
        let r = apply_dashboard_edits(
            Some(&config()),
            &[
                add_tile("main", "x.todos.md"),
                DashboardEdit::DeleteDashboard { id: "nope".into() },
            ],
        );
        assert!(r.is_err());
    }

    // --- not in TS: retarget, navbar, recent ---------------------------------------------------

    #[test]
    fn retarget_renames_files_and_folders_and_drops() {
        let text = json!({
            "dashboards": [{"id": "m", "name": "M"}],
            "entries": [
                {"path": ".kh/a.md", "dashboard": "m", "size": "L"},
                {"path": ".lifeos/dir/b.md", "dashboard": "m"},
                {"path": ".kh/other.md", "dashboard": "m"},
                {"path": ".kh/dirx/c.md", "dashboard": "m"},
            ],
        })
        .to_string();
        let v: Value =
            serde_json::from_str(&retarget_tiles(&text, ".kh/a.md", Some(".kh/z.md")).unwrap())
                .unwrap();
        assert_eq!(
            v["entries"][0],
            json!({"path": ".kh/z.md", "dashboard": "m", "size": "L"})
        );
        let v: Value =
            serde_json::from_str(&retarget_tiles(&text, ".kh/dir", Some(".kh/new")).unwrap())
                .unwrap();
        assert_eq!(v["entries"][1]["path"], ".kh/new/b.md");
        assert_eq!(v["entries"][3]["path"], ".kh/dirx/c.md");
        let v: Value =
            serde_json::from_str(&retarget_tiles(&text, ".kh/dir", None).unwrap()).unwrap();
        assert_eq!(v["entries"].as_array().unwrap().len(), 3);
        assert_eq!(retarget_tiles(&text, ".kh/none.md", None), None);
        assert_eq!(retarget_tiles("{bad", ".kh/a.md", None), None);
    }

    #[test]
    fn navbar_default_and_read() {
        assert_eq!(
            default_navbar(false),
            strings(&["dashboard", "files", "board", "ideas", "shortcuts"])
        );
        assert_eq!(default_navbar(true).last().unwrap(), "business");
        assert_eq!(
            read_navbar(Some(&config())),
            Some(strings(&["dashboard", "files"]))
        );
        assert_eq!(read_navbar(Some(SEED)), None);
        assert_eq!(read_navbar(None), None);
    }

    #[test]
    fn navbar_set_validates_and_keeps_other_keys() {
        let out = set_navbar(Some(&config()), &strings(&["wiki", "files"])).unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["navbar"], json!(["wiki", "files"]));
        assert_eq!(v["future"], json!({"keep": true}));
        // The key keeps its slot in the file.
        assert!(out.find("\"navbar\"").unwrap() < out.find("\"files\": {").unwrap());
        assert!(
            set_navbar(None, &strings(&["dashboard"]))
                .unwrap()
                .contains("\"navbar\"")
        );
        assert!(
            set_navbar(None, &strings(&["nope"]))
                .unwrap_err()
                .contains("Unknown")
        );
        assert!(
            set_navbar(None, &strings(&["files", "files"]))
                .unwrap_err()
                .contains("twice")
        );
        assert!(set_navbar(None, &[]).is_err());
        assert!(set_navbar(Some("{x"), &strings(&["files"])).is_err());
    }

    #[test]
    fn recent_files_reads_the_mru_list() {
        assert_eq!(recent_files(Some(&config())), strings(&[".kh/a.todos.md"]));
        assert!(recent_files(Some(SEED)).is_empty());
        assert!(recent_files(None).is_empty());
    }
}
