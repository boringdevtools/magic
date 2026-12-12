//! The repo's `.kh/command-palette.settings.json`: read, validate, serialize. REF
//! `formats/palette-settings.ts` (read/usable/problems/serialize only).
//!
//! Not ported: `buildLinkUrl`, the 15 engines and 5 assistants (owned by `palette-core`
//! `link.rs`/`settings.rs`). A list the file omits is `None` here (= "use core's defaults"); only
//! the repo-default link tools (`l`, `e`) live here, as the contribute entries of the plugin.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::safe_url::to_safe_url;

/// Where the palettes read their settings from, in every repository.
pub const PALETTE_SETTINGS_PATH: &str = ".kh/command-palette.settings.json";

/// Replaced by what is typed, in a URL or a parameter value.
pub const QUERY_PLACEHOLDER: &str = "{query}";

/// Prefixes the palettes' own modes claim; a tool cannot take one of them.
pub const BUILT_IN_PALETTE_PREFIXES: [&str; 17] = [
    "b", "p", "t", "r", "g", "f", "x", "d", "c", "u", "a", "w", "gw", "id", "q", "k", "s",
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkParam {
    pub key: String,
    /// May hold `{query}`.
    pub value: String,
    /// Used instead of `value` when nothing is typed.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub empty: Option<String>,
}

/// A search engine or an assistant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchEngineSetting {
    pub name: String,
    pub url: String,
    pub params: Vec<LinkParam>,
}

/// A link behind a prefix (`>l term`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaletteToolSetting {
    pub prefix: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub description: Option<String>,
    pub url: String,
    pub params: Vec<LinkParam>,
}

/// The file's content; `None` = the file has no such list (the caller's defaults apply).
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoPaletteSettings {
    pub search_engines: Option<Vec<SearchEngineSetting>>,
    pub assistants: Option<Vec<SearchEngineSetting>>,
    pub tools: Option<Vec<PaletteToolSetting>>,
}

/// The repo-default tools `l` and `e` (the plugin's contributed tools; `m n i` are core's).
pub fn default_repo_tools() -> Vec<PaletteToolSetting> {
    vec![
        PaletteToolSetting {
            prefix: "l".into(),
            name: "Tsuga logs".into(),
            description: Some("Tsuga’s log explorer, searching for what is typed".into()),
            url: "https://app.tsuga.com/explorer".into(),
            params: vec![LinkParam {
                key: "query".into(),
                value: "{query}".into(),
                empty: None,
            }],
        },
        PaletteToolSetting {
            prefix: "e".into(),
            name: "LEO".into(),
            description: Some("LEO’s German ⇄ English dictionary, for what is typed".into()),
            url: "https://dict.leo.org/german-english/{query}".into(),
            params: vec![],
        },
    ]
}

/// What the plugin has with no settings file: tools `l e`, no engines or assistants of its own.
pub fn default_repo_settings() -> RepoPaletteSettings {
    RepoPaletteSettings {
        search_engines: None,
        assistants: None,
        tools: Some(default_repo_tools()),
    }
}

/// `new URL(template with {query} -> x)` has an http(s) scheme.
fn is_web_url(template: &str) -> bool {
    to_safe_url(&template.replace(QUERY_PLACEHOLDER, "x")).is_some()
}

fn has_unnamed_param(params: &[LinkParam]) -> bool {
    params.iter().any(|p| p.key.trim().is_empty())
}

/// Why an engine (or an assistant; `kind` says which) cannot be used, or `None` when it can.
pub fn search_engine_problem(engine: &SearchEngineSetting, kind: &str) -> Option<String> {
    if engine.name.trim().is_empty() {
        return Some(format!("{kind} needs a name"));
    }
    if !is_web_url(&engine.url) {
        return Some(format!(
            "{}: the URL must start with https:// or http://",
            engine.name
        ));
    }
    if has_unnamed_param(&engine.params) {
        return Some(format!("{}: a parameter has no name", engine.name));
    }
    None
}

/// Why a tool cannot be used (`others` = the tools listed before it), or `None` when it can.
pub fn tool_problem(tool: &PaletteToolSetting, others: &[PaletteToolSetting]) -> Option<String> {
    let label = if tool.name.trim().is_empty() {
        format!(">{}", tool.prefix)
    } else {
        tool.name.trim().to_string()
    };
    if tool.name.trim().is_empty() {
        return Some(format!(">{}: a tool needs a name", tool.prefix));
    }
    let valid = !tool.prefix.is_empty()
        && tool
            .prefix
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    if !valid {
        return Some(format!(
            "{label}: the prefix must be lowercase letters or digits"
        ));
    }
    if BUILT_IN_PALETTE_PREFIXES.contains(&tool.prefix.as_str()) {
        return Some(format!(
            "{label}: >{} is one of the palette’s own prefixes",
            tool.prefix
        ));
    }
    if others.iter().any(|o| o.prefix == tool.prefix) {
        return Some(format!(
            "{label}: >{} is already taken by a tool above",
            tool.prefix
        ));
    }
    if !is_web_url(&tool.url) {
        return Some(format!(
            "{label}: the URL must start with https:// or http://"
        ));
    }
    if has_unnamed_param(&tool.params) {
        return Some(format!("{label}: a parameter has no name"));
    }
    None
}

/// Every reason an entry will be left out, in file order. `None` lists count as empty.
pub fn palette_settings_problems(settings: &RepoPaletteSettings) -> Vec<String> {
    let mut problems = Vec::new();
    for engine in settings.search_engines.iter().flatten() {
        problems.extend(search_engine_problem(engine, "A search engine"));
    }
    for assistant in settings.assistants.iter().flatten() {
        problems.extend(search_engine_problem(assistant, "An assistant"));
    }
    let tools = settings.tools.as_deref().unwrap_or_default();
    for (index, tool) in tools.iter().enumerate() {
        problems.extend(tool_problem(tool, &tools[..index]));
    }
    problems
}

fn text(value: Option<&Value>) -> String {
    value.and_then(Value::as_str).unwrap_or("").to_string()
}

/// JS `typeof x === 'object'` and truthy: objects, arrays (their fields read as absent).
fn is_entry(value: &Value) -> bool {
    value.is_object() || value.is_array()
}

fn read_params(value: Option<&Value>) -> Vec<LinkParam> {
    let Some(Value::Array(items)) = value else {
        return Vec::new();
    };
    items
        .iter()
        .filter(|p| is_entry(p))
        .map(|p| LinkParam {
            key: text(p.get("key")),
            value: text(p.get("value")),
            empty: p.get("empty").and_then(Value::as_str).map(String::from),
        })
        .collect()
}

fn list<'a>(parsed: &'a Value, key: &str) -> Option<Vec<&'a Value>> {
    match parsed.get(key) {
        Some(Value::Array(items)) => Some(items.iter().filter(|e| is_entry(e)).collect()),
        _ => None,
    }
}

fn links(entries: Vec<&Value>) -> Vec<SearchEngineSetting> {
    entries
        .into_iter()
        .map(|e| SearchEngineSetting {
            name: text(e.get("name")),
            url: text(e.get("url")),
            params: read_params(e.get("params")),
        })
        .collect()
}

/// The settings as written, every entry kept. No file or an empty one is [`default_repo_settings`];
/// invalid JSON returns the same plus the error text.
pub fn read_palette_settings(content: Option<&str>) -> (RepoPaletteSettings, Option<String>) {
    let content = match content {
        Some(c) if !c.trim().is_empty() => c,
        _ => return (default_repo_settings(), None),
    };
    let parsed = match serde_json::from_str::<Value>(content) {
        Ok(v) if v.is_object() => v,
        Ok(_) => {
            return (
                default_repo_settings(),
                Some("The settings file is not a JSON object".into()),
            );
        }
        Err(_) => {
            return (
                default_repo_settings(),
                Some("The settings file is not valid JSON".into()),
            );
        }
    };
    let tools = list(&parsed, "tools").map(|entries| {
        entries
            .into_iter()
            .map(|t| PaletteToolSetting {
                prefix: text(t.get("prefix")),
                name: text(t.get("name")),
                description: t
                    .get("description")
                    .and_then(Value::as_str)
                    .map(String::from),
                url: text(t.get("url")),
                params: read_params(t.get("params")),
            })
            .collect()
    });
    (
        RepoPaletteSettings {
            search_engines: list(&parsed, "searchEngines").map(links),
            assistants: list(&parsed, "assistants").map(links),
            // A tools list the file omits is the plugin's `l e` defaults.
            tools: tools.or_else(|| Some(default_repo_tools())),
        },
        None,
    )
}

/// What the palettes use: the file's settings without the entries they cannot use. A broken file
/// warns on stderr and yields the defaults.
pub fn usable_palette_settings(content: Option<&str>) -> RepoPaletteSettings {
    let (settings, error) = read_palette_settings(content);
    if let Some(error) = error {
        eprintln!("[palette-settings] {error}; using the defaults");
    }
    let tools = settings.tools.map(|tools| {
        tools
            .iter()
            .enumerate()
            .filter(|(i, t)| tool_problem(t, &tools[..*i]).is_none())
            .map(|(_, t)| t.clone())
            .collect()
    });
    RepoPaletteSettings {
        search_engines: settings.search_engines.map(|v| {
            v.into_iter()
                .filter(|e| search_engine_problem(e, "").is_none())
                .collect()
        }),
        assistants: settings.assistants.map(|v| {
            v.into_iter()
                .filter(|e| search_engine_problem(e, "").is_none())
                .collect()
        }),
        tools,
    }
}

/// `JSON.stringify(settings, null, 2) + "\n"`; an absent list is written empty.
pub fn serialize_palette_settings(settings: &RepoPaletteSettings) -> String {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Out<'a> {
        search_engines: &'a [SearchEngineSetting],
        assistants: &'a [SearchEngineSetting],
        tools: &'a [PaletteToolSetting],
    }
    let out = Out {
        search_engines: settings.search_engines.as_deref().unwrap_or_default(),
        assistants: settings.assistants.as_deref().unwrap_or_default(),
        tools: settings.tools.as_deref().unwrap_or_default(),
    };
    format!(
        "{}\n",
        serde_json::to_string_pretty(&out).expect("settings serialize")
    )
}

/// Like [`serialize_palette_settings`], but a list that is `None` is left out of the file (the
/// palette then keeps using its defaults for it) instead of being written empty. Edits use this so
/// changing one list does not switch the others off.
pub fn serialize_palette_settings_sparse(settings: &RepoPaletteSettings) -> String {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Out<'a> {
        #[serde(skip_serializing_if = "Option::is_none")]
        search_engines: Option<&'a [SearchEngineSetting]>,
        #[serde(skip_serializing_if = "Option::is_none")]
        assistants: Option<&'a [SearchEngineSetting]>,
        #[serde(skip_serializing_if = "Option::is_none")]
        tools: Option<&'a [PaletteToolSetting]>,
    }
    let out = Out {
        search_engines: settings.search_engines.as_deref(),
        assistants: settings.assistants.as_deref(),
        tools: settings.tools.as_deref(),
    };
    format!(
        "{}\n",
        serde_json::to_string_pretty(&out).expect("settings serialize")
    )
}

/// Like [`serialize_palette_settings_sparse`] over the existing file text: keys other than the
/// three lists are kept. Text that is not a JSON object is treated as empty.
pub fn serialize_palette_settings_over(
    old: Option<&str>,
    settings: &RepoPaletteSettings,
) -> String {
    let mut obj = old
        .and_then(|t| serde_json::from_str::<Value>(t).ok())
        .and_then(|v| match v {
            Value::Object(o) => Some(o),
            _ => None,
        })
        .unwrap_or_default();
    let sparse: Value =
        serde_json::from_str(&serialize_palette_settings_sparse(settings)).unwrap_or_default();
    for key in ["searchEngines", "assistants", "tools"] {
        obj.remove(key);
    }
    if let Value::Object(new) = sparse {
        obj.extend(new);
    }
    format!(
        "{}\n",
        serde_json::to_string_pretty(&Value::Object(obj)).expect("settings serialize")
    )
}

// ---------------------------------------------------------------------------------------------
// Edits (not in REF: the widget edits in React state; these are its add / remove / move)

/// Which link list an edit targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkList {
    SearchEngines,
    Assistants,
}

impl LinkList {
    /// "A search engine" / "An assistant", as in [`search_engine_problem`].
    pub fn kind(self) -> &'static str {
        match self {
            Self::SearchEngines => "A search engine",
            Self::Assistants => "An assistant",
        }
    }

    fn of(self, s: &mut RepoPaletteSettings) -> &mut Option<Vec<SearchEngineSetting>> {
        match self {
            Self::SearchEngines => &mut s.search_engines,
            Self::Assistants => &mut s.assistants,
        }
    }
}

fn same_name(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

fn clamp_move<T>(items: &mut Vec<T>, from: usize, to: usize) {
    let item = items.remove(from);
    items.insert(to.min(items.len()), item);
}

/// Appends an engine or assistant. The file's list is created when it has none (the palette's
/// defaults then no longer apply). Errors: it has a problem, or its name is taken (any case).
pub fn add_link(
    settings: &mut RepoPaletteSettings,
    list: LinkList,
    entry: SearchEngineSetting,
) -> Result<(), String> {
    if let Some(problem) = search_engine_problem(&entry, list.kind()) {
        return Err(problem);
    }
    let items = list.of(settings).get_or_insert_with(Vec::new);
    if items.iter().any(|e| same_name(&e.name, &entry.name)) {
        return Err(format!("{} is already in the list", entry.name.trim()));
    }
    items.push(entry);
    Ok(())
}

fn find_link<'a>(
    settings: &'a mut RepoPaletteSettings,
    list: LinkList,
    name: &str,
) -> Result<(usize, &'a mut Vec<SearchEngineSetting>), String> {
    let items = list
        .of(settings)
        .as_mut()
        .ok_or_else(|| "The file has no such list (the palette uses its defaults)".to_string())?;
    let i = items
        .iter()
        .position(|e| same_name(&e.name, name))
        .ok_or_else(|| format!("No entry named {name}"))?;
    Ok((i, items))
}

/// Removes the entry called `name` (any case) and returns it.
pub fn remove_link(
    settings: &mut RepoPaletteSettings,
    list: LinkList,
    name: &str,
) -> Result<SearchEngineSetting, String> {
    let (i, items) = find_link(settings, list, name)?;
    Ok(items.remove(i))
}

/// Moves the entry called `name` to index `to` (clamped to the end).
pub fn move_link(
    settings: &mut RepoPaletteSettings,
    list: LinkList,
    name: &str,
    to: usize,
) -> Result<(), String> {
    let (i, items) = find_link(settings, list, name)?;
    clamp_move(items, i, to);
    Ok(())
}

/// Appends a tool; refused with [`tool_problem`] (prefix taken, built-in, bad URL...).
pub fn add_tool(
    settings: &mut RepoPaletteSettings,
    tool: PaletteToolSetting,
) -> Result<(), String> {
    let tools = settings.tools.get_or_insert_with(Vec::new);
    if let Some(problem) = tool_problem(&tool, tools) {
        return Err(problem);
    }
    tools.push(tool);
    Ok(())
}

fn find_tool<'a>(
    settings: &'a mut RepoPaletteSettings,
    prefix: &str,
) -> Result<(usize, &'a mut Vec<PaletteToolSetting>), String> {
    let tools = settings.tools.get_or_insert_with(Vec::new);
    let i = tools
        .iter()
        .position(|t| t.prefix == prefix)
        .ok_or_else(|| format!("No tool with the prefix >{prefix}"))?;
    Ok((i, tools))
}

/// Removes the tool with this prefix and returns it.
pub fn remove_tool(
    settings: &mut RepoPaletteSettings,
    prefix: &str,
) -> Result<PaletteToolSetting, String> {
    let (i, tools) = find_tool(settings, prefix)?;
    Ok(tools.remove(i))
}

/// Moves the tool with this prefix to index `to` (clamped to the end).
pub fn move_tool(
    settings: &mut RepoPaletteSettings,
    prefix: &str,
    to: usize,
) -> Result<(), String> {
    let (i, tools) = find_tool(settings, prefix)?;
    clamp_move(tools, i, to);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(name: &str, prefix: &str) -> PaletteToolSetting {
        PaletteToolSetting {
            prefix: prefix.into(),
            name: name.into(),
            description: None,
            url: "https://kibana.example.com/app?q={query}".into(),
            params: vec![],
        }
    }

    fn link(name: &str, url: &str) -> SearchEngineSetting {
        SearchEngineSetting {
            name: name.into(),
            url: url.into(),
            params: vec![],
        }
    }

    #[test]
    fn default_tools_are_l_and_e() {
        let tools = default_repo_tools();
        let prefixes: Vec<_> = tools.iter().map(|t| t.prefix.as_str()).collect();
        assert_eq!(prefixes, ["l", "e"]);
        assert_eq!(tools[0].url, "https://app.tsuga.com/explorer");
        assert_eq!(tools[0].params[0].key, "query");
        assert_eq!(tools[1].url, "https://dict.leo.org/german-english/{query}");
        assert!(palette_settings_problems(&default_repo_settings()).is_empty());
    }

    #[test]
    fn no_file_or_empty_is_the_defaults() {
        assert_eq!(read_palette_settings(None).0, default_repo_settings());
        assert_eq!(read_palette_settings(Some("  ")).0, default_repo_settings());
    }

    #[test]
    fn emptied_list_stays_empty_missing_list_defaults() {
        let (s, _) = read_palette_settings(Some(r#"{"searchEngines": []}"#));
        assert_eq!(s.search_engines, Some(vec![]));
        assert_eq!(s.assistants, None);
        assert_eq!(s.tools, Some(default_repo_tools()));
        // A non-object top level reads as an empty object.
        assert_eq!(
            read_palette_settings(Some("[1]")).0,
            default_repo_settings()
        );
    }

    #[test]
    fn invalid_json_says_so() {
        let (s, error) = read_palette_settings(Some("{nope"));
        assert_eq!(
            error.as_deref(),
            Some("The settings file is not valid JSON")
        );
        assert_eq!(s, default_repo_settings());
    }

    #[test]
    fn reads_back_what_it_wrote() {
        let settings = RepoPaletteSettings {
            search_engines: Some(vec![
                link("B", "https://b.test/?q={query}"),
                link("A", "https://a.test/?q={query}"),
            ]),
            assistants: Some(vec![link("Ask", "https://ask.test/?q={query}")]),
            tools: Some(vec![PaletteToolSetting {
                description: Some("Logs".into()),
                params: vec![LinkParam {
                    key: "a".into(),
                    value: "b".into(),
                    empty: Some(String::new()),
                }],
                ..tool("Kibana", "j")
            }]),
        };
        let text = serialize_palette_settings(&settings);
        assert!(text.ends_with("}\n"));
        assert_eq!(read_palette_settings(Some(&text)).0, settings);
    }

    #[test]
    fn serialize_matches_json_stringify_layout() {
        let settings = RepoPaletteSettings {
            search_engines: Some(vec![]),
            assistants: None,
            tools: Some(vec![PaletteToolSetting {
                description: Some("Logs ⇄".into()),
                params: vec![LinkParam {
                    key: "k".into(),
                    value: "{query}".into(),
                    empty: None,
                }],
                ..tool("Kibana", "j")
            }]),
        };
        assert_eq!(
            serialize_palette_settings(&settings),
            r#"{
  "searchEngines": [],
  "assistants": [],
  "tools": [
    {
      "prefix": "j",
      "name": "Kibana",
      "description": "Logs ⇄",
      "url": "https://kibana.example.com/app?q={query}",
      "params": [
        {
          "key": "k",
          "value": "{query}"
        }
      ]
    }
  ]
}
"#
        );
    }

    #[test]
    fn usable_leaves_out_what_cannot_be_used() {
        let json = serde_json::json!({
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
                tool("Kibana", "j"), tool("Taken", "p"), tool("Twice", "j"),
                tool("Spaced", "a b"),
                {"prefix": "z", "name": "Unnamed param", "url": "https://x.test/{query}",
                 "params": [{"key": "", "value": "x"}]},
            ],
        });
        let s = usable_palette_settings(Some(&json.to_string()));
        let names = |v: Option<Vec<SearchEngineSetting>>| {
            v.unwrap().into_iter().map(|e| e.name).collect::<Vec<_>>()
        };
        assert_eq!(names(s.search_engines), ["Ok"]);
        assert_eq!(names(s.assistants), ["Ask"]);
        let tools: Vec<_> = s.tools.unwrap().into_iter().map(|t| t.name).collect();
        assert_eq!(tools, ["Kibana"]);
    }

    #[test]
    fn usable_falls_back_to_defaults_on_broken_file() {
        assert_eq!(
            usable_palette_settings(Some("{nope")),
            default_repo_settings()
        );
    }

    #[test]
    fn problems_name_each_left_out_entry() {
        let settings = RepoPaletteSettings {
            search_engines: Some(vec![link("Bad", "ftp://x")]),
            assistants: Some(vec![link("", "https://ask.test/?q={query}")]),
            tools: Some(vec![
                tool("Kibana", "j"),
                tool("Again", "j"),
                tool("Own", "t"),
            ]),
        };
        assert_eq!(
            palette_settings_problems(&settings),
            [
                "Bad: the URL must start with https:// or http://",
                "An assistant needs a name",
                "Again: >j is already taken by a tool above",
                "Own: >t is one of the palette’s own prefixes",
            ]
        );
    }

    #[test]
    fn problems_keep_id_for_ideas_and_check_prefix_chars() {
        let settings = RepoPaletteSettings {
            search_engines: None,
            assistants: None,
            tools: Some(vec![tool("Ids", "id"), tool("Up", "J"), tool("", "q")]),
        };
        assert_eq!(
            palette_settings_problems(&settings),
            [
                "Ids: >id is one of the palette’s own prefixes",
                "Up: the prefix must be lowercase letters or digits",
                ">q: a tool needs a name",
            ]
        );
    }

    #[test]
    fn add_link_creates_the_list_and_checks_the_entry() {
        let mut s = default_repo_settings();
        add_link(
            &mut s,
            LinkList::SearchEngines,
            link("Mine", "https://m.test/?q={query}"),
        )
        .unwrap();
        assert_eq!(s.search_engines.as_ref().unwrap().len(), 1);
        let dup = add_link(
            &mut s,
            LinkList::SearchEngines,
            link(" mine ", "https://m.test"),
        );
        assert_eq!(dup.unwrap_err(), "mine is already in the list");
        let bad = add_link(&mut s, LinkList::Assistants, link("Ask", "ftp://x"));
        assert_eq!(
            bad.unwrap_err(),
            "Ask: the URL must start with https:// or http://"
        );
        assert_eq!(s.assistants, None);
        let unnamed = add_link(&mut s, LinkList::Assistants, link(" ", "https://x.test"));
        assert_eq!(unnamed.unwrap_err(), "An assistant needs a name");
    }

    #[test]
    fn remove_and_move_link_by_name() {
        let mut s = RepoPaletteSettings {
            assistants: Some(vec![
                link("A", "https://a.test"),
                link("B", "https://b.test"),
                link("C", "https://c.test"),
            ]),
            ..Default::default()
        };
        move_link(&mut s, LinkList::Assistants, "c", 0).unwrap();
        let names = |s: &RepoPaletteSettings| {
            s.assistants
                .iter()
                .flatten()
                .map(|e| e.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&s), ["C", "A", "B"]);
        move_link(&mut s, LinkList::Assistants, "C", 99).unwrap();
        assert_eq!(names(&s), ["A", "B", "C"]);
        assert_eq!(
            remove_link(&mut s, LinkList::Assistants, "b").unwrap().name,
            "B"
        );
        assert_eq!(names(&s), ["A", "C"]);
        assert_eq!(
            remove_link(&mut s, LinkList::Assistants, "zz").unwrap_err(),
            "No entry named zz"
        );
        assert!(
            remove_link(&mut s, LinkList::SearchEngines, "A")
                .unwrap_err()
                .contains("no such list")
        );
    }

    #[test]
    fn add_remove_move_tools_by_prefix() {
        let mut s = default_repo_settings();
        add_tool(&mut s, tool("Kibana", "j")).unwrap();
        let prefixes = |s: &RepoPaletteSettings| {
            s.tools
                .iter()
                .flatten()
                .map(|t| t.prefix.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(prefixes(&s), ["l", "e", "j"]);
        assert_eq!(
            add_tool(&mut s, tool("Again", "j")).unwrap_err(),
            "Again: >j is already taken by a tool above"
        );
        assert_eq!(
            add_tool(&mut s, tool("Own", "t")).unwrap_err(),
            "Own: >t is one of the palette’s own prefixes"
        );
        move_tool(&mut s, "j", 0).unwrap();
        assert_eq!(prefixes(&s), ["j", "l", "e"]);
        assert_eq!(remove_tool(&mut s, "l").unwrap().name, "Tsuga logs");
        assert_eq!(prefixes(&s), ["j", "e"]);
        assert_eq!(
            remove_tool(&mut s, "zz").unwrap_err(),
            "No tool with the prefix >zz"
        );
        assert!(palette_settings_problems(&s).is_empty());
    }

    #[test]
    fn sparse_serialize_omits_absent_lists_and_matches_full_layout() {
        let full = RepoPaletteSettings {
            search_engines: Some(vec![link("A", "https://a.test")]),
            assistants: Some(vec![]),
            tools: Some(vec![tool("Kibana", "j")]),
        };
        assert_eq!(
            serialize_palette_settings_sparse(&full),
            serialize_palette_settings(&full)
        );
        let some = RepoPaletteSettings {
            tools: Some(vec![]),
            ..Default::default()
        };
        assert_eq!(
            serialize_palette_settings_sparse(&some),
            "{\n  \"tools\": []\n}\n"
        );
        assert_eq!(
            serialize_palette_settings_sparse(&RepoPaletteSettings::default()),
            "{}\n"
        );
    }
}
