//! palette.toml (default, marketplaces, enabled plugins, modes, theme, terminal), link list
//! problems and merging (built-in < `palette.toml` < plugin `contribute`), and the REF
//! `.kh/command-palette.settings.json` reader the kaihuman plugin uses for `contribute`.
//!
//! Owner: T1.2 (docs/plans/palette-3-plan.md); port of REF `formats/palette-settings.ts`.

use std::collections::BTreeMap;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::link::{default_assistants, default_engines, default_tools, is_web_url};
use crate::modes::{Links, reserved_prefixes};
use crate::proto::{Contribute, LinkEntry, LinkParam};

/// Where the kaihuman plugin reads link settings from, in every repository.
pub const PALETTE_SETTINGS_PATH: &str = ".kh/command-palette.settings.json";

/// `palette.toml`. Unknown keys are an error (typos should not pass silently).
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// Use the default marketplace (`boringdevtools/magic` or `MAGIC_PALETTE_DEFAULT_URL`).
    #[serde(default = "yes")]
    pub default: bool,
    #[serde(default, rename = "marketplace")]
    pub marketplaces: Vec<Marketplace>,
    #[serde(default)]
    pub plugins: PluginsSection,
    /// `<mode id> = false` turns a mode off.
    #[serde(default)]
    pub modes: BTreeMap<String, bool>,
    /// `theme = "<name>|auto"` or `[theme]` + `[theme.overrides]` (see `crate::theme`).
    /// A malformed value never fails the whole file: it becomes a problem (`ThemeTable::invalid`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::theme::lenient"
    )]
    pub theme: Option<crate::theme::ThemeSetting>,
    /// Terminal command for `run_terminal` (else `$TERMINAL`, ghostty, foot, kitty, alacritty).
    #[serde(default)]
    pub terminal: Option<String>,
    /// Plugin editor views: the built-in editor (default) or `$VISUAL`/`$EDITOR` in a terminal.
    #[serde(default, skip_serializing_if = "EditorChoice::is_builtin")]
    pub editor: EditorChoice,
    /// Extra search engines, assistants and link tools (override a built-in of the same name).
    #[serde(default, rename = "engine")]
    pub engines: Vec<LinkEntry>,
    #[serde(default, rename = "assistant")]
    pub assistants: Vec<LinkEntry>,
    #[serde(default, rename = "tool")]
    pub tools: Vec<LinkEntry>,
    /// `[alias] ff = "apps:firefox.desktop"`: item (`mode:item`), mode id or URL with `{query}`
    /// (lane A applies it; plan palette-7 section 4).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub alias: BTreeMap<String, String>,
    /// `[prefix] wifi = "wf"`: a mode's prefix; `""` removes it (lane A).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub prefix: BTreeMap<String, String>,
    /// `[fallback] order = [...]`; absent = today's order (lane A).
    #[serde(default, skip_serializing_if = "FallbackCfg::is_empty")]
    pub fallback: FallbackCfg,
    /// `[[quicklink]]` rows in the root search (lane E).
    #[serde(default, rename = "quicklink", skip_serializing_if = "Vec::is_empty")]
    pub quicklinks: Vec<Quicklink>,
    /// `[base] disable = ["wifi"]`: palette-base modes not registered.
    #[serde(default, skip_serializing_if = "BaseCfg::is_empty")]
    pub base: BaseCfg,
    /// `[clipboard]` history (lane D validates `max` 1-1000).
    #[serde(default, skip_serializing_if = "ClipboardCfg::is_empty")]
    pub clipboard: ClipboardCfg,
    /// `[input] paste_key` for `type_text` paste (lane C validates it).
    #[serde(default, skip_serializing_if = "InputCfg::is_empty")]
    pub input: InputCfg,
    /// `[search]` folders of the `find` base mode (`>gr`).
    #[serde(default, skip_serializing_if = "SearchCfg::is_empty")]
    pub search: SearchCfg,
}

/// `[fallback]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FallbackCfg {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<Vec<String>>,
}

impl FallbackCfg {
    pub fn is_empty(&self) -> bool {
        *self == FallbackCfg::default()
    }
}

/// One `[[quicklink]]`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Quicklink {
    pub name: String,
    /// http(s), may contain `{query}`.
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
}

/// `[base]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BaseCfg {
    /// Mode ids `palette_base::register` skips.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disable: Vec<String>,
}

impl BaseCfg {
    pub fn is_empty(&self) -> bool {
        self.disable.is_empty()
    }
}

/// `[clipboard]`; `None` = the lane's default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ClipboardCfg {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub days: Option<u32>,
    /// Largest image copy kept (MB, 1-100; default 10).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_image_mb: Option<u32>,
}

impl ClipboardCfg {
    pub fn is_empty(&self) -> bool {
        *self == ClipboardCfg::default()
    }
}

/// `[search]`; `None` = the mode's default (`palette_base::find`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SearchCfg {
    /// Folders to search (`~/` expanded); default: the existing ones of ~/Documents, ~/notes,
    /// ~/Notes, ~/Desktop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dirs: Option<Vec<String>>,
    /// Extra name globs left out (`*` only), beside `.git`, `node_modules`, `target`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<String>,
    /// Contents of larger files are not searched (KiB).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_size_kb: Option<u64>,
    /// Also hidden (dot) files and folders.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
}

impl SearchCfg {
    pub fn is_empty(&self) -> bool {
        *self == SearchCfg::default()
    }
}

/// `[input]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct InputCfg {
    /// `"ctrl+v"` or `"shift+insert"` (a string here so a bad value is a problem line, not a
    /// parse error).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paste_key: Option<String>,
}

impl InputCfg {
    pub fn is_empty(&self) -> bool {
        *self == InputCfg::default()
    }
}

/// `palette.toml` `editor`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EditorChoice {
    #[default]
    Builtin,
    External,
}

impl EditorChoice {
    pub fn is_builtin(&self) -> bool {
        *self == EditorChoice::Builtin
    }
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PluginsSection {
    #[serde(default)]
    pub enabled: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Marketplace {
    pub name: String,
    pub url: String,
    /// Written by `magic palette marketplace add --ref`; only the CLI fetches markets.
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub git_ref: Option<String>,
}

impl Settings {
    /// Missing text is the defaults.
    pub fn parse(text: &str) -> Result<Settings> {
        if text.trim().is_empty() {
            return Ok(Settings::new());
        }
        toml::from_str(text).context("palette.toml")
    }

    pub fn new() -> Settings {
        Settings {
            default: true,
            ..Settings::default()
        }
    }

    /// Whether mode `id` may run (everything is on unless `[modes] id = false`).
    pub fn mode_enabled(&self, id: &str) -> bool {
        self.modes.get(id).copied().unwrap_or(true)
    }

    pub fn plugin_enabled(&self, name: &str) -> bool {
        self.plugins.enabled.iter().any(|p| p == name)
    }

    /// Entries without a usable shape are dropped (the problems list says why).
    pub fn links(&self, contribute: &[Contribute]) -> Links {
        merge_links(
            Links {
                engines: default_engines(),
                assistants: default_assistants(),
                tools: default_tools(),
            },
            &Links {
                engines: self.engines.clone(),
                assistants: self.assistants.clone(),
                tools: self.tools.clone(),
            },
            contribute,
        )
    }
}

/// `base`, then `user`, then every `contribute` in order: a later entry with the same name
/// (tools: same prefix) replaces the earlier one in place, a new one is appended. Entries that
/// cannot be used (bad URL, name, taken prefix) are left out.
pub fn merge_links(base: Links, user: &Links, contribute: &[Contribute]) -> Links {
    let mut out = base;
    let put = |list: &mut Vec<LinkEntry>, e: &LinkEntry, tool: bool| {
        let same = |x: &LinkEntry| {
            if tool {
                x.prefix == e.prefix
            } else {
                x.name == e.name
            }
        };
        match list.iter().position(same) {
            Some(i) => list[i] = e.clone(),
            None => list.push(e.clone()),
        }
    };
    let lists = [user]
        .into_iter()
        .map(|u| (u.engines.clone(), u.assistants.clone(), u.tools.clone()))
        .chain(
            contribute
                .iter()
                .map(|c| (c.engines.clone(), c.assistants.clone(), c.tools.clone())),
        );
    for (engines, assistants, tools) in lists {
        for e in engines
            .iter()
            .filter(|e| engine_problem(e, "A search engine").is_none())
        {
            put(&mut out.engines, e, false);
        }
        for e in assistants
            .iter()
            .filter(|e| engine_problem(e, "An assistant").is_none())
        {
            put(&mut out.assistants, e, false);
        }
        for e in &tools {
            // Replacing an own earlier tool is fine; a built-in non-tool prefix is not.
            let others: Vec<&LinkEntry> =
                out.tools.iter().filter(|x| x.prefix != e.prefix).collect();
            if tool_problem(e, &others).is_none() {
                put(&mut out.tools, e, true);
            }
        }
    }
    out
}

/// Why an engine (or an assistant; `kind` says which) cannot be used, or `None` when it can.
pub fn engine_problem(e: &LinkEntry, kind: &str) -> Option<String> {
    if e.name.trim().is_empty() {
        return Some(format!("{kind} needs a name"));
    }
    // Row ids are `<kind>:<name>:<query>`: a `:` in the name would split wrong.
    if e.name.contains(':') {
        return Some(format!("{}: a name cannot contain ':'", e.name));
    }
    if !is_web_url(&e.url) {
        return Some(format!(
            "{}: the URL must start with https:// or http://",
            e.name
        ));
    }
    if e.params.iter().any(|p| p.key.trim().is_empty()) {
        return Some(format!("{}: a parameter has no name", e.name));
    }
    None
}

/// Why a tool cannot be used (`others` = the tools listed before it), or `None`.
pub fn tool_problem(t: &LinkEntry, others: &[&LinkEntry]) -> Option<String> {
    let prefix = t.prefix.as_deref().unwrap_or("");
    let label = if t.name.trim().is_empty() {
        format!(">{prefix}")
    } else {
        t.name.clone()
    };
    if t.name.trim().is_empty() {
        return Some(format!(">{prefix}: a tool needs a name"));
    }
    if prefix.is_empty()
        || !prefix
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    {
        return Some(format!(
            "{label}: the prefix must be lowercase letters or digits"
        ));
    }
    // The tool prefixes `m n i` themselves are tools, not own modes.
    let own = reserved_prefixes()
        .into_iter()
        .any(|r| r == prefix && !crate::modes::TOOL_PREFIXES.contains(&prefix));
    if own {
        return Some(format!(
            "{label}: >{prefix} is one of the palette’s own prefixes"
        ));
    }
    if others.iter().any(|o| o.prefix.as_deref() == Some(prefix)) {
        return Some(format!(
            "{label}: >{prefix} is already taken by a tool above"
        ));
    }
    if !is_web_url(&t.url) {
        return Some(format!(
            "{label}: the URL must start with https:// or http://"
        ));
    }
    if t.params.iter().any(|p| p.key.trim().is_empty()) {
        return Some(format!("{label}: a parameter has no name"));
    }
    None
}

/// The REF settings file as written (every entry kept, so a widget can edit it).
#[derive(Debug, Clone, PartialEq)]
pub struct JsonSettings {
    pub engines: Vec<LinkEntry>,
    pub assistants: Vec<LinkEntry>,
    pub tools: Vec<LinkEntry>,
}

impl JsonSettings {
    /// What is offered with no file: the defaults plus nothing.
    pub fn defaults() -> JsonSettings {
        JsonSettings {
            engines: default_engines(),
            assistants: default_assistants(),
            tools: default_tools(),
        }
    }

    /// Every reason an entry will be left out, in file order.
    pub fn problems(&self) -> Vec<String> {
        let mut p = Vec::new();
        p.extend(
            self.engines
                .iter()
                .filter_map(|e| engine_problem(e, "A search engine")),
        );
        p.extend(
            self.assistants
                .iter()
                .filter_map(|e| engine_problem(e, "An assistant")),
        );
        for (i, t) in self.tools.iter().enumerate() {
            let before: Vec<&LinkEntry> = self.tools[..i].iter().collect();
            p.extend(tool_problem(t, &before));
        }
        p
    }

    /// The entries the palette can use, as a `contribute` block.
    pub fn usable(&self) -> Contribute {
        let tools = self
            .tools
            .iter()
            .enumerate()
            .filter(|(i, t)| {
                let before: Vec<&LinkEntry> = self.tools[..*i].iter().collect();
                tool_problem(t, &before).is_none()
            })
            .map(|(_, t)| t.clone())
            .collect();
        Contribute {
            engines: self
                .engines
                .iter()
                .filter(|e| engine_problem(e, "").is_none())
                .cloned()
                .collect(),
            assistants: self
                .assistants
                .iter()
                .filter(|e| engine_problem(e, "").is_none())
                .cloned()
                .collect(),
            tools,
        }
    }
}

fn text(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

fn read_params(v: Option<&Value>) -> Vec<LinkParam> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter(|p| p.is_object())
                .map(|p| LinkParam {
                    key: text(p, "key"),
                    value: text(p, "value"),
                    empty: p.get("empty").and_then(Value::as_str).map(String::from),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn read_list(parsed: &Value, key: &str, tool: bool) -> Option<Vec<LinkEntry>> {
    let arr = parsed.get(key)?.as_array()?;
    Some(
        arr.iter()
            .filter(|e| e.is_object())
            .map(|e| LinkEntry {
                name: text(e, "name"),
                prefix: tool.then(|| text(e, "prefix")),
                url: text(e, "url"),
                params: read_params(e.get("params")),
                description: if tool {
                    e.get("description")
                        .and_then(Value::as_str)
                        .map(String::from)
                } else {
                    None
                },
            })
            .collect(),
    )
}

/// Read the file. No/empty file = defaults; a list the file lacks = its default, an empty list
/// stays empty. `Err` carries the defaults too: invalid JSON.
pub fn read_json(content: Option<&str>) -> (JsonSettings, Option<String>) {
    let Some(content) = content.filter(|c| !c.trim().is_empty()) else {
        return (JsonSettings::defaults(), None);
    };
    let parsed: Value = match serde_json::from_str(content) {
        Ok(v @ Value::Object(_)) => v,
        Ok(_) => Value::Object(Default::default()),
        Err(_) => {
            return (
                JsonSettings::defaults(),
                Some("The settings file is not valid JSON".into()),
            );
        }
    };
    let d = JsonSettings::defaults();
    (
        JsonSettings {
            engines: read_list(&parsed, "searchEngines", false).unwrap_or(d.engines),
            assistants: read_list(&parsed, "assistants", false).unwrap_or(d.assistants),
            tools: read_list(&parsed, "tools", true).unwrap_or(d.tools),
        },
        None,
    )
}

/// The file as the widget writes it (camelCase keys, 2-space indent, trailing newline).
pub fn serialize_json(s: &JsonSettings) -> String {
    let link = |e: &LinkEntry, tool: bool| {
        let mut o = serde_json::Map::new();
        if tool {
            o.insert("prefix".into(), e.prefix.clone().unwrap_or_default().into());
        }
        o.insert("name".into(), e.name.clone().into());
        if tool && let Some(d) = &e.description {
            o.insert("description".into(), d.clone().into());
        }
        o.insert("url".into(), e.url.clone().into());
        o.insert(
            "params".into(),
            serde_json::to_value(&e.params).unwrap_or(Value::Null),
        );
        Value::Object(o)
    };
    let v = serde_json::json!({
        "searchEngines": s.engines.iter().map(|e| link(e, false)).collect::<Vec<_>>(),
        "assistants": s.assistants.iter().map(|e| link(e, false)).collect::<Vec<_>>(),
        "tools": s.tools.iter().map(|e| link(e, true)).collect::<Vec<_>>(),
    });
    format!("{}\n", serde_json::to_string_pretty(&v).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    #[test]
    fn settings_new_tables() {
        let text = r#"
[alias]
ff = "apps:firefox.desktop"
[prefix]
wifi = "wf"
[fallback]
order = ["search:google", "ask", "translate", "files", "run"]
[[quicklink]]
name = "GitHub search"
url = "https://github.com/search?q={query}"
alias = "gh"
[base]
disable = ["wifi"]
[clipboard]
history = true
max = 200
days = 7
[input]
paste_key = "ctrl+v"
[search]
dirs = ["~/notes"]
exclude = ["*.log"]
max_size_kb = 512
hidden = true
"#;
        let s = Settings::parse(text).unwrap();
        assert_eq!(s.alias["ff"], "apps:firefox.desktop");
        assert_eq!(s.prefix["wifi"], "wf");
        assert_eq!(s.fallback.order.as_ref().unwrap().len(), 5);
        assert_eq!(s.quicklinks[0].alias.as_deref(), Some("gh"));
        assert_eq!(s.base.disable, ["wifi"]);
        assert_eq!(
            (s.clipboard.history, s.clipboard.max, s.clipboard.days),
            (Some(true), Some(200), Some(7))
        );
        assert_eq!(s.input.paste_key.as_deref(), Some("ctrl+v"));
        assert_eq!(s.search.dirs.as_deref(), Some(&["~/notes".to_string()][..]));
        assert_eq!(
            (
                s.search.exclude.len(),
                s.search.max_size_kb,
                s.search.hidden
            ),
            (1, Some(512), Some(true))
        );
        // Round trip, and an empty file serialises none of the new tables.
        let back = Settings::parse(&toml::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
        let empty = toml::to_string(&Settings::new()).unwrap();
        for t in [
            "alias",
            "prefix",
            "fallback",
            "quicklink",
            "base",
            "clipboard",
            "input",
            "search",
        ] {
            assert!(!empty.contains(t), "{t} in {empty}");
        }
        assert!(Settings::parse("[base]\nnope = 1").is_err());
    }

    use super::*;

    fn tool(over: impl FnOnce(&mut LinkEntry)) -> LinkEntry {
        let mut t = LinkEntry {
            name: "Kibana".into(),
            prefix: Some("j".into()),
            url: "https://kibana.example.com/app?q={query}".into(),
            params: vec![],
            description: None,
        };
        over(&mut t);
        t
    }

    fn eng(name: &str, url: &str) -> LinkEntry {
        LinkEntry {
            name: name.into(),
            prefix: None,
            url: url.into(),
            params: vec![],
            description: None,
        }
    }

    #[test]
    fn a_colon_in_a_name_is_a_problem() {
        let e = LinkEntry {
            name: "a:b".into(),
            url: "https://x.example/?q={query}".into(),
            prefix: None,
            params: Vec::new(),
            description: None,
        };
        assert!(engine_problem(&e, "An assistant").unwrap().contains("':'"));
    }

    #[test]
    fn json_no_file_is_defaults() {
        for c in [None, Some(""), Some("  ")] {
            assert_eq!(read_json(c), (JsonSettings::defaults(), None));
        }
    }

    #[test]
    fn json_empty_list_stays_empty_missing_list_defaults() {
        let (s, e) = read_json(Some(r#"{"searchEngines": []}"#));
        assert!(e.is_none() && s.engines.is_empty());
        assert_eq!(s.assistants, default_assistants());
        assert_eq!(s.tools, default_tools());
    }

    #[test]
    fn json_invalid_says_so_and_defaults() {
        let (s, e) = read_json(Some("{nope"));
        assert_eq!(e.as_deref(), Some("The settings file is not valid JSON"));
        assert_eq!(s, JsonSettings::defaults());
        // A JSON array/scalar is an object-less file: all defaults.
        assert_eq!(read_json(Some("[1]")), (JsonSettings::defaults(), None));
    }

    #[test]
    fn json_round_trip_in_order() {
        let mut engines = default_engines();
        engines.reverse();
        let s = JsonSettings {
            engines,
            assistants: vec![eng("Ask", "https://ask.test/?q={query}")],
            tools: vec![tool(|t| {
                t.description = Some("Logs".into());
                t.params = vec![LinkParam {
                    key: "a".into(),
                    value: "b".into(),
                    empty: Some(String::new()),
                }];
            })],
        };
        let text = serialize_json(&s);
        assert!(text.ends_with("}\n") && text.contains("\"searchEngines\""));
        assert_eq!(read_json(Some(&text)), (s, None));
    }

    #[test]
    fn json_usable_leaves_out_what_cannot_be_used() {
        let content = serde_json::json!({
            "searchEngines": [
                {"name": "Ok", "url": "https://ok.test/?q={query}"},
                {"name": "Script", "url": "javascript:alert(1)"},
                {"name": "", "url": "https://x.test"},
            ],
            "assistants": [
                {"name": "Ask", "url": "https://ask.test/?q={query}"},
                {"name": "Local", "url": "file:///ask"},
            ],
            "tools": [
                {"prefix": "j", "name": "Kibana", "url": "https://kibana.example.com/app?q={query}"},
                {"prefix": "a", "name": "Taken", "url": "https://kibana.example.com/app?q={query}"},
                {"prefix": "j", "name": "Twice", "url": "https://kibana.example.com/app?q={query}"},
                {"prefix": "a b", "name": "Spaced", "url": "https://kibana.example.com/app?q={query}"},
                {"prefix": "z", "name": "Unnamed param", "url": "https://kibana.example.com/app?q={query}", "params": [{"key": "", "value": "x"}]},
            ],
        })
        .to_string();
        let (s, _) = read_json(Some(&content));
        let u = s.usable();
        let names = |l: &[LinkEntry]| l.iter().map(|e| e.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&u.engines), ["Ok"]);
        assert_eq!(names(&u.assistants), ["Ask"]);
        assert_eq!(names(&u.tools), ["Kibana"]);
    }

    #[test]
    fn problems_defaults_have_none() {
        assert!(JsonSettings::defaults().problems().is_empty());
    }

    #[test]
    fn problems_name_each_entry_and_why() {
        let s = JsonSettings {
            engines: vec![eng("Bad", "ftp://x")],
            assistants: vec![eng("", "https://ask.test/?q={query}")],
            tools: vec![
                tool(|_| {}),
                tool(|t| t.name = "Again".into()),
                tool(|t| {
                    t.name = "Own".into();
                    t.prefix = Some("t".into());
                }),
            ],
        };
        assert_eq!(
            s.problems(),
            [
                "Bad: the URL must start with https:// or http://",
                "An assistant needs a name",
                "Again: >j is already taken by a tool above",
                "Own: >t is one of the palette’s own prefixes",
            ]
        );
    }

    #[test]
    fn problems_keep_id_and_gw_prefixes_for_the_modes() {
        let ids = |p: &str| {
            let s = JsonSettings {
                engines: vec![],
                assistants: vec![],
                tools: vec![tool(|t| {
                    t.name = "X".into();
                    t.prefix = Some(p.into());
                })],
            };
            s.problems()
        };
        // `id` (ideas) and `gw` come from the kaihuman plugin, which is not a reserved built-in here;
        // plugin prefix clashes are caught at enable time (manifest::prefix_clashes).
        for p in ["a", "k", "s", "w", "o", "t", "c"] {
            assert_eq!(
                ids(p),
                [format!("X: >{p} is one of the palette’s own prefixes")],
                "{p}"
            );
        }
        assert!(ids("m").is_empty(), "m/n/i are the tools' own prefixes");
    }

    #[test]
    fn merge_order_builtin_then_user_then_contribute() {
        let base = Links {
            engines: default_engines(),
            assistants: default_assistants(),
            tools: default_tools(),
        };
        let user = Links {
            engines: vec![
                eng("Google", "https://g.test/?q={query}"),
                eng("Mine", "https://m.test/?q={query}"),
            ],
            assistants: vec![],
            tools: vec![tool(|t| {
                t.name = "My npm".into();
                t.prefix = Some("n".into());
            })],
        };
        let contribute = Contribute {
            engines: vec![
                eng("Mine", "https://m2.test/?q={query}"),
                eng("Bad", "ftp://x"),
            ],
            assistants: vec![eng("Ask", "https://ask.test/?q={query}")],
            tools: vec![
                tool(|t| {
                    t.name = "Logs".into();
                    t.prefix = Some("j".into());
                }),
                tool(|t| t.prefix = Some("k".into())), // built-in `k`: left out
            ],
        };
        let m = merge_links(base, &user, &[contribute]);
        assert_eq!(m.engines[0].name, "Google");
        assert_eq!(
            m.engines[0].url, "https://g.test/?q={query}",
            "user replaces in place"
        );
        assert_eq!(m.engines.len(), 16);
        assert_eq!(
            m.engines.last().map(|e| e.url.as_str()),
            Some("https://m2.test/?q={query}")
        );
        assert!(m.engines.iter().all(|e| e.name != "Bad"));
        assert_eq!(m.assistants.last().map(|e| e.name.as_str()), Some("Ask"));
        let prefixes: Vec<_> = m.tools.iter().filter_map(|t| t.prefix.as_deref()).collect();
        assert_eq!(prefixes, ["m", "n", "i", "j"]);
        assert_eq!(m.tools[1].name, "My npm");
    }

    #[test]
    fn palette_toml_parse() {
        let s = Settings::parse(
            r#"
default = false
theme = "light"
terminal = "foot"
editor = "external"

[[marketplace]]
name = "mine"
url = "me/palette-plugins"

[plugins]
enabled = ["kaihuman"]

[modes]
wifi = false

[[engine]]
name = "Kagi"
url = "https://kagi.com/search?q={query}"

[[tool]]
name = "Logs"
prefix = "j"
url = "https://logs.test/?q={query}"
"#,
        )
        .unwrap();
        assert!(!s.default);
        assert_eq!(s.marketplaces[0].name, "mine");
        assert!(s.plugin_enabled("kaihuman") && !s.plugin_enabled("x"));
        assert!(!s.mode_enabled("wifi") && s.mode_enabled("files"));
        assert_eq!(s.theme.as_ref().and_then(|t| t.name()), Some("light"));
        assert_eq!(s.editor, EditorChoice::External);
        let l = s.links(&[]);
        assert_eq!(l.engines.last().map(|e| e.name.as_str()), Some("Kagi"));
        assert_eq!(l.tools.last().and_then(|t| t.prefix.as_deref()), Some("j"));
    }

    #[test]
    fn palette_toml_defaults_and_errors() {
        let d = Settings::parse("").unwrap();
        assert!(d.default && d.marketplaces.is_empty() && d.mode_enabled("anything"));
        assert_eq!(d.editor, EditorChoice::Builtin);
        assert!(Settings::parse("editor = \"vim\"").is_err());
        assert!(!toml::to_string(&d).unwrap().contains("editor"));
        assert_eq!(d.links(&[]).engines, default_engines());
        assert!(Settings::parse("defualt = true").is_err(), "unknown key");
        assert!(Settings::parse("[plugins]\nenabled = 3").is_err());
    }
}
