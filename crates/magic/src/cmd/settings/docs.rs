//! The config files: what is in them together, which one a change belongs to, and who says that a text is fine.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Map, Value as Json, json};

use super::edit::{self, Change, Step};
use crate::cmd::{
    app, backup, config, drive, drop, palette, search, shot, slack, sync, teach, transcribe,
    tunnel, voice,
};

const GROUPS: &str = include_str!("magic.toml");
pub const COSPACE: &str = "cospace";

/// The files of magic, and what to do after a change that does not count by itself.
const FILES: [(&str, &str); 16] = [
    ("palette", ""),
    ("claude", ""),
    ("github", ""),
    ("apps", "`magic app sync` puts new apps into Chrome."),
    ("search", ""),
    ("shot", ""),
    ("transcribe", ""),
    ("voice", ""),
    ("slack", ""),
    ("teach", ""),
    ("backup", ""),
    (
        "sync",
        "A running job needs `systemctl --user restart magic-sync@NAME`.",
    ),
    (
        "drive",
        "A running drive needs `systemctl --user restart magic-drive@NAME`.",
    ),
    ("drop", "It needs `systemctl --user restart magic-drop`."),
    ("tunnel", ""),
    ("repo", ""),
];

/// Where everything is.
#[derive(Clone, Debug)]
pub struct Places {
    pub home: PathBuf,
    /// `$XDG_CONFIG_HOME`
    pub config: PathBuf,
    /// `$XDG_DATA_HOME`
    pub data: PathBuf,
    /// `$XDG_STATE_HOME`
    pub state: PathBuf,
    pub cospace: Option<PathBuf>,
}

impl Places {
    pub fn from_env(cospace: Option<PathBuf>) -> Places {
        let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
        let base = |var: &str, below: &str| match std::env::var(var) {
            Ok(dir) if dir.starts_with('/') => PathBuf::from(dir),
            _ => home.join(below),
        };
        Places {
            config: base("XDG_CONFIG_HOME", ".config"),
            data: base("XDG_DATA_HOME", ".local/share"),
            state: base("XDG_STATE_HOME", ".local/state"),
            home,
            cospace,
        }
    }

    fn file(&self, id: &str) -> PathBuf {
        match id {
            "palette" => self.config.join("magic/palette/palette.toml"),
            "repo" => self.data.join("magic/config/magic-config.toml"),
            _ => self.config.join(format!("magic/{id}.toml")),
        }
    }

    pub fn shown(&self, path: &Path) -> String {
        match path.strip_prefix(&self.home) {
            Ok(rest) if self.home.as_os_str().len() > 1 => format!("~/{}", rest.display()),
            _ => path.display().to_string(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Main,
    /// `cospace theme` writes it.
    Theme,
    /// An `include` of `cospace.toml`.
    Own,
    Profiles,
}

#[derive(Clone, Debug)]
pub struct Layer {
    pub path: PathBuf,
    pub kind: Kind,
    /// `None`: there is no such file yet.
    pub text: Option<String>,
    pub value: Map<String, Json>,
    pub error: Option<String>,
}

impl Layer {
    pub fn read(path: PathBuf, kind: Kind) -> Layer {
        match std::fs::read_to_string(&path) {
            Ok(text) => Layer::with(path, kind, text),
            Err(e) => {
                let error = (e.kind() != std::io::ErrorKind::NotFound).then(|| e.to_string());
                Layer {
                    path,
                    kind,
                    text: None,
                    value: Map::new(),
                    error,
                }
            }
        }
    }

    pub fn with(path: PathBuf, kind: Kind, text: String) -> Layer {
        let (value, error) = match table(&text) {
            Ok(value) => (value, None),
            Err(e) => (Map::new(), Some(e)),
        };
        Layer {
            path,
            kind,
            text: Some(text),
            value,
            error,
        }
    }
}

fn table(text: &str) -> Result<Map<String, Json>, String> {
    let all: toml::Table = toml::from_str(text).map_err(|e| {
        let line = e
            .span()
            .map(|s| text[..s.start.min(text.len())].matches('\n').count() + 1);
        let line = line.map(|n| format!("line {n}: ")).unwrap_or_default();
        format!("{line}{}", e.message())
    })?;
    match serde_json::to_value(all) {
        Ok(Json::Object(map)) => Ok(map),
        _ => Err("not a TOML table".into()),
    }
}

/// All files of one config, the last one wins.
#[derive(Clone, Debug)]
pub struct Doc {
    pub id: String,
    pub layers: Vec<Layer>,
    pub note: &'static str,
}

/// What counts, and which file says so. Paths are JSON lists, lists count as one value.
#[derive(Debug, Default, PartialEq)]
pub struct Merged {
    pub value: Map<String, Json>,
    pub from: BTreeMap<String, usize>,
    /// What would count without the file that wins.
    pub under: BTreeMap<String, Json>,
}

fn name(path: &[Json]) -> String {
    Json::from(path).to_string()
}

fn steps(path: &[Step]) -> Vec<Json> {
    path.iter()
        .map(|s| match s {
            Step::At(i) => (*i).into(),
            Step::Key(k) => k.as_str().into(),
        })
        .collect()
}

/// `{ action = "..", .. }` is one shortcut, not the keys of a mode.
fn binding(value: &Json) -> bool {
    value.get("action").is_some()
}

/// Modifiers, sorted, and the key, as cospace compares them.
pub fn combo(text: &str) -> (Vec<String>, String) {
    let text = text.to_lowercase();
    let (head, key) = match text.strip_suffix('+') {
        Some(head) => (head.strip_suffix('+').unwrap_or(head), "+"),
        None => text.rsplit_once('+').unwrap_or(("", &text)),
    };
    let mut mods: Vec<String> = head
        .split('+')
        .filter(|m| !m.is_empty())
        .map(|m| match m {
            "control" => "ctrl".into(),
            "mod1" => "alt".into(),
            "logo" | "mod4" => "super".into(),
            "mod5" => "altgr".into(),
            m => m.to_owned(),
        })
        .collect();
    mods.sort();
    mods.dedup();
    (mods, key.to_owned())
}

struct Merge<'a> {
    from: &'a mut BTreeMap<String, usize>,
    under: &'a mut BTreeMap<String, Json>,
    layer: usize,
}

impl Merge<'_> {
    fn go(
        &mut self,
        into: &mut Map<String, Json>,
        new: &Map<String, Json>,
        path: &mut Vec<Json>,
        keys: bool,
    ) {
        for (key, value) in new {
            path.push(key.as_str().into());
            match value {
                Json::Object(value) if !(keys && binding(&Json::Object(value.clone()))) => {
                    let old = into
                        .entry(key.clone())
                        .or_insert_with(|| Json::Object(Map::new()));
                    if !old.is_object() || keys && binding(old) {
                        self.forget(path);
                        *old = Json::Object(Map::new());
                    }
                    if let Json::Object(old) = old {
                        self.go(old, value, path, keys);
                    }
                }
                _ => {
                    let spelled = if keys && !into.contains_key(key) {
                        into.keys().find(|k| combo(k) == combo(key)).cloned()
                    } else {
                        None
                    };
                    let mut old = into.remove(key);
                    if let Some(other) = spelled {
                        old = into.remove(&other);
                        let last = path.pop();
                        path.push(other.into());
                        self.forget(path);
                        path.pop();
                        path.extend(last);
                    }
                    self.forget(path);
                    if let Some(old) = old {
                        self.under.insert(name(path), old);
                    }
                    self.from.insert(name(path), self.layer);
                    into.insert(key.clone(), value.clone());
                }
            }
            path.pop();
        }
    }

    /// A value takes the place of all that was at and below `path`.
    fn forget(&mut self, path: &[Json]) {
        let own = name(path);
        let below = format!("{},", own.trim_end_matches(']'));
        self.from.retain(|k, _| *k != own && !k.starts_with(&below));
        self.under
            .retain(|k, _| *k != own && !k.starts_with(&below));
    }
}

/// `theme = "nord"` of the palette means `theme = { name = "nord" }`.
const SHORT: (&str, &str, &str) = ("palette", "theme", "name");

impl Doc {
    pub fn merged(&self) -> Merged {
        let mut all = Merged::default();
        for (layer, file) in self.layers.iter().enumerate() {
            let Merged { value, from, under } = &mut all;
            for (key, one) in &file.value {
                let mut new = Map::new();
                let one = match one {
                    Json::String(name) if self.is_short(key) => json!({ SHORT.2: name }),
                    one => one.clone(),
                };
                new.insert(key.clone(), one);
                let mut merge = Merge { from, under, layer };
                if self.id == COSPACE && key == "keys" {
                    let Json::Object(keys) = &new[key] else {
                        continue;
                    };
                    let old = value.entry("keys").or_insert_with(|| json!({}));
                    if let Json::Object(old) = old {
                        merge.go(old, keys, &mut vec!["keys".into()], true);
                    }
                } else {
                    merge.go(value, &new, &mut Vec::new(), false);
                }
            }
        }
        all
    }

    fn is_short(&self, key: &str) -> bool {
        (self.id.as_str(), key) == (SHORT.0, SHORT.1)
    }

    /// Where values go that no own file has yet.
    fn own(&self) -> usize {
        self.layers
            .iter()
            .rposition(|l| l.kind == Kind::Own)
            .unwrap_or(0)
    }

    /// The file that a change belongs to.
    fn target(&self, merged: &Merged, path: &[Step], change: &Change) -> Result<usize, String> {
        let all = steps(path);
        let found = (1..=all.len())
            .rev()
            .find_map(|n| Some((n, *merged.from.get(&name(&all[..n]))?)));
        let own = self.own();
        let theme = "this comes from the theme, and there is no file of your own yet: add `include = [\"desktop.toml\"]`";
        match found {
            // Another value for the same key may stand in a file that wins.
            Some((n, layer))
                if n == all.len() && matches!(change, Change::Set(_) | Change::Table(_)) =>
            {
                match self.layers[layer].kind {
                    Kind::Main | Kind::Theme if own > layer => Ok(own),
                    Kind::Theme => Err(theme.into()),
                    _ => Ok(layer),
                }
            }
            Some((_, layer)) if self.layers[layer].kind == Kind::Theme => {
                Err("this comes from the theme (`cospace theme`)".into())
            }
            Some((_, layer)) => Ok(layer),
            // A whole table: from the last file that has it.
            None if matches!(change, Change::Remove) => {
                let has = |l: &Layer| {
                    l.kind != Kind::Theme && at(&Json::Object(l.value.clone()), path).is_some()
                };
                self.layers
                    .iter()
                    .rposition(has)
                    .ok_or("this is in no file of yours".into())
            }
            None => Ok(own),
        }
    }
}

/// What stands at `path`.
pub fn at<'a>(value: &'a Json, path: &[Step]) -> Option<&'a Json> {
    path.iter().try_fold(value, |v, step| match step {
        Step::At(i) => v.get(i),
        Step::Key(k) => v.get(k),
    })
}

/// What the page sends.
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    pub doc: String,
    pub path: Vec<Step>,
    pub op: Op,
    #[serde(default)]
    pub value: Json,
    /// What the page showed at `path`.
    #[serde(default)]
    pub was: Json,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Op {
    Set,
    Table,
    Add,
    Remove,
    Move,
}

#[derive(Debug, PartialEq)]
pub enum No {
    /// The files are not what the page showed.
    Changed,
    /// Not possible, or not valid.
    Bad(String),
}

impl From<String> for No {
    fn from(why: String) -> No {
        No::Bad(why)
    }
}

/// A new text for a file.
#[derive(Debug, PartialEq)]
pub struct Plan {
    pub layer: usize,
    pub text: String,
}

/// Works out one change; writes nothing.
pub fn plan(doc: &Doc, edit: &Edit) -> Result<Plan, No> {
    if edit.path.is_empty() {
        return Err(No::Bad("the path is empty".into()));
    }
    let merged = doc.merged();
    let now = Json::Object(merged.value.clone());
    let now = at(&now, &edit.path).cloned().unwrap_or_default();
    let key = match edit.path.last() {
        Some(Step::Key(k)) => k,
        _ => "",
    };
    if !edit::same(&hidden(key, &now), &edit.was) {
        return Err(No::Changed);
    }
    let value = open(edit.value.clone(), &now)?;
    let change = match edit.op {
        Op::Set => Change::Set(value.clone()),
        Op::Table => Change::Table(value.as_object().cloned().ok_or("not a table".to_owned())?),
        Op::Add => Change::Add(value.clone()),
        Op::Remove => Change::Remove,
        Op::Move => Change::Move(value.as_u64().ok_or("not a place".to_owned())? as usize),
    };
    let layer = doc.target(&merged, &edit.path, &change)?;
    let file = &doc.layers[layer];
    if let Some(error) = &file.error {
        return Err(No::Bad(format!("fix the file first: {error}")));
    }
    let mut text = file.text.clone().unwrap_or_default();
    let mut path = edit.path.clone();
    if let Some(Step::Key(first)) = path.first()
        && doc.is_short(first)
        && let Some(Json::String(short)) = file.value.get(first)
        && path.len() > 1
    {
        if path[1] == Step::Key(SHORT.2.into()) {
            path.truncate(1);
        } else {
            text = edit::apply(&text, &path[..1], &Change::Set(json!({ SHORT.2: short })))?;
        }
    }
    let text = edit::apply(&text, &path, &change)?;
    let mut after = doc.clone();
    after.layers[layer] = Layer::with(file.path.clone(), file.kind, text.clone());
    if edit.op == Op::Set {
        let value_now = Json::Object(after.merged().value);
        if !at(&value_now, &edit.path).is_some_and(|v| edit::same(v, &value)) {
            return Err(No::Bad(
                "a file that is read later still says something else".into(),
            ));
        }
    }
    Ok(Plan { layer, text })
}

fn is_hidden(value: &Json) -> bool {
    value.get("hidden") == Some(&Json::Bool(true))
}

/// `value` as the page may see it.
pub fn hidden(key: &str, value: &Json) -> Json {
    match value {
        Json::String(text)
            if !key.ends_with("_env")
                && config::files::secret(format!("{key} = {text:?}").as_bytes()) =>
        {
            json!({ "hidden": true })
        }
        Json::Array(all) => all.iter().map(|v| hidden(key, v)).collect(),
        Json::Object(all) => {
            Json::Object(all.iter().map(|(k, v)| (k.clone(), hidden(k, v))).collect())
        }
        other => other.clone(),
    }
}

/// Reads what somebody typed as TOML (`{ "$raw": ".." }`), and puts back what the page could not see.
fn open(new: Json, old: &Json) -> Result<Json, String> {
    if let Some(raw) = new.get("$raw").and_then(Json::as_str) {
        return edit::typed(raw);
    }
    if is_hidden(&new) {
        return match old {
            Json::String(_) => Ok(old.clone()),
            _ => Err("this has a hidden value: change it in the file".into()),
        };
    }
    match new {
        Json::Array(all) => {
            let same = old.as_array().filter(|o| o.len() == all.len());
            let one = |(i, v)| open(v, same.map_or(&Json::Null, |o| &o[i]));
            all.into_iter()
                .enumerate()
                .map(one)
                .collect::<Result<_, _>>()
                .map(Json::Array)
        }
        Json::Object(all) => {
            let one = |(k, v): (String, Json)| {
                let v = open(v, old.get(&k).unwrap_or(&Json::Null))?;
                Ok((k, v))
            };
            all.into_iter()
                .map(one)
                .collect::<Result<_, String>>()
                .map(Json::Object)
        }
        other => Ok(other),
    }
}

/// Everything there is now.
pub struct All {
    pub groups: Vec<Json>,
    pub docs: Vec<Doc>,
    /// What `cospace settings --json` says besides the groups.
    pub cospace: Json,
    pub notice: Option<String>,
}

pub fn magic_groups() -> Vec<Json> {
    let all: Json = toml::from_str(GROUPS).unwrap_or_default();
    all["group"].as_array().cloned().unwrap_or_default()
}

pub fn load(places: &Places) -> All {
    let mut all = All {
        groups: Vec::new(),
        docs: Vec::new(),
        cospace: json!({}),
        notice: None,
    };
    if let Some(program) = &places.cospace {
        match ask(program, &["settings", "--json"], None) {
            Some(answer) if answer["groups"].is_array() => {
                for group in answer["groups"].as_array().into_iter().flatten() {
                    let mut group = group.clone();
                    group["doc"] = COSPACE.into();
                    all.groups.push(group);
                }
                all.docs.push(Doc { id: COSPACE.into(), layers: cospace_files(&answer["files"]), note: "" });
                all.cospace = answer;
            }
            _ => all.notice = Some("The settings of cospace need a newer cospace: update it, then open this page again.".into()),
        }
    }
    all.groups.extend(magic_groups());
    for (id, note) in FILES {
        let path = places.file(id);
        if id == "repo" && !path.parent().is_some_and(|d| d.join(".git").is_dir()) {
            all.groups.retain(|g| g["doc"] != id);
            continue;
        }
        all.docs.push(Doc {
            id: id.into(),
            layers: vec![Layer::read(path, Kind::Main)],
            note,
        });
    }
    all
}

fn cospace_files(files: &Json) -> Vec<Layer> {
    let files = files.as_array().into_iter().flatten();
    files
        .filter_map(|f| {
            let kind = match f["kind"].as_str()? {
                "theme" => Kind::Theme,
                "own" => Kind::Own,
                "profiles" => Kind::Profiles,
                _ => Kind::Main,
            };
            Some(Layer::read(PathBuf::from(f["path"].as_str()?), kind))
        })
        .collect()
}

/// The JSON that `program` prints, whatever its exit code.
fn ask(program: &Path, args: &[&str], input: Option<&str>) -> Option<Json> {
    use std::io::Write;
    let mut child = Command::new(program)
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
        // It may answer without reading all of it.
        let _ = stdin.write_all(text.as_bytes());
    }
    let out = child.wait_with_output().ok()?;
    serde_json::from_slice(&out.stdout).ok()
}

/// What is wrong with the files as they are, or with `text` in place of the one at `layer`.
pub fn problems(places: &Places, doc: &Doc, new: Option<(usize, &str)>) -> Vec<String> {
    if doc.id != COSPACE {
        let text = new.map(|n| n.1).or(doc.layers[0].text.as_deref());
        return text
            .map(|t| magic_problems(&doc.id, t, &places.home))
            .unwrap_or_default();
    }
    let (Some(program), Some(main)) = (&places.cospace, doc.layers.first()) else {
        return Vec::new();
    };
    // Without a file the built-in config counts.
    if new.is_none() && main.text.is_none() {
        return Vec::new();
    }
    let path = main.path.to_string_lossy();
    let answer = match new {
        Some((layer, text)) => {
            let file = doc.layers[layer].path.to_string_lossy();
            ask(
                program,
                &["check", &path, "--instead", &file, "--json"],
                Some(text),
            )
        }
        None => ask(program, &["check", &path, "--json"], None),
    };
    let Some(answer) = answer else {
        return vec!["`cospace check` gave no answer".into()];
    };
    if answer["ok"] == true {
        return Vec::new();
    }
    let why = answer["problem"]
        .as_str()
        .or(answer["error"]["message"].as_str())
        .unwrap_or("not valid");
    let place = match (new, answer["file"].as_str(), answer["line"].as_u64()) {
        (None, Some(file), Some(line)) => {
            format!("{}, line {line}: ", places.shown(Path::new(file)))
        }
        _ => String::new(),
    };
    vec![format!("{place}{}", tidy(why))]
}

/// What the tool says of its file `name`, such as `config/magic/shot.toml`.
pub fn file_problems(name: &str, text: &str, home: &Path) -> Vec<String> {
    let name = name.strip_prefix("config/magic/").unwrap_or_default();
    let name = name.strip_prefix("palette/").unwrap_or(name);
    match name.strip_suffix(".toml") {
        Some(id) if id != "repo" => magic_problems(id, text, home),
        _ => Vec::new(),
    }
}

fn magic_problems(id: &str, text: &str, home: &Path) -> Vec<String> {
    let one = |r: anyhow::Result<()>| {
        r.err()
            .map(|e| format!("{e:#}"))
            .into_iter()
            .collect::<Vec<_>>()
    };
    let said = |r: Result<(), String>| r.err().into_iter().collect::<Vec<_>>();
    // The tools go on with a default, here it should not come that far.
    let lines = |bad: Vec<String>| {
        bad.into_iter()
            .map(|b| b.replace(", using the default", ""))
            .collect()
    };
    let all: Vec<String> = match id {
        "palette" => palette_problems(text),
        "claude" => match palette_core::claude_conf::parse_toml(text) {
            Ok(t) => t.presets_checked().1,
            Err(e) => vec![e],
        },
        "github" => said(palette_core::github::Config::parse(text).map(|_| ())),
        "apps" => one(app::config::parse(text).map(|_| ())),
        "search" => lines(search::config::parse(text).1),
        "shot" => lines(shot::config::parse(text).1),
        "transcribe" => lines(transcribe::config::parse(text).1),
        "voice" => lines(voice::config::parse(text).1),
        "drop" => lines(drop::config::parse(text).1),
        "tunnel" => lines(tunnel::config::parse(text).1),
        "slack" => one(toml::from_str::<slack::auth::Config>(text)
            .map(|_| ())
            .map_err(Into::into)),
        "teach" => one(teach::index::parse_config(text, true).map(|_| ())),
        "backup" => one(backup::parse_config(text).map(|_| ())),
        "sync" => one(sync::config::parse(text, &home.to_string_lossy()).map(|_| ())),
        "drive" => said(drive::config::parse(text, home).map(|_| ())),
        "repo" => one(toml::from_str::<config::files::Settings>(text)
            .map(|_| ())
            .map_err(Into::into)),
        _ => Vec::new(),
    };
    all.iter().map(|p| tidy(p)).collect()
}

/// TOML errors show the place in the file over several lines; the last one says what is wrong.
fn tidy(problem: &str) -> String {
    let last = problem
        .lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .unwrap_or(problem);
    if problem.contains("TOML parse error") {
        last.to_owned()
    } else {
        problem.trim().to_owned()
    }
}

fn palette_problems(text: &str) -> Vec<String> {
    use palette_core::{settings, theme};
    let all = match settings::Settings::parse(text) {
        Ok(all) => all,
        Err(e) => return vec![format!("{e:#}")],
    };
    let mut bad = settings::JsonSettings {
        engines: all.engines,
        assistants: all.assistants,
        tools: all.tools,
    }
    .problems();
    match &all.theme {
        Some(theme::ThemeSetting::Name(name)) => bad.extend(theme_problem(name)),
        Some(theme::ThemeSetting::Table(t)) => {
            bad.extend(t.invalid.clone());
            bad.extend(
                [&t.name, &t.dark, &t.light]
                    .into_iter()
                    .flatten()
                    .filter_map(|n| theme_problem(n)),
            );
            bad.extend(theme::parse_overrides(&t.overrides).1);
        }
        None => {}
    }
    for link in &all.quicklinks {
        if link.name.trim().is_empty() {
            bad.push("a quicklink needs a name".into());
        } else if !link.url.starts_with("https://") && !link.url.starts_with("http://") {
            bad.push(format!(
                "quicklink {:?}: the address must start with https://",
                link.name
            ));
        }
    }
    let ranges = [
        ("max", all.clipboard.max, 1000),
        ("max_image_mb", all.clipboard.max_image_mb, 100),
        ("days", all.clipboard.days, u32::MAX),
    ];
    for (key, value, most) in ranges {
        if value.is_some_and(|v| v < 1 || v > most) {
            bad.push(if most == u32::MAX {
                format!("clipboard.{key}: at least 1")
            } else {
                format!("clipboard.{key}: 1 to {most}")
            });
        }
    }
    bad.extend(palette_core::fx::type_text::PasteKey::parse(all.input.paste_key.as_deref()).err());
    bad
}

fn theme_problem(name: &str) -> Option<String> {
    (!palette::theme::names().contains(&name)).then(|| format!("there is no theme {name:?}"))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn layer(kind: Kind, text: Option<&str>) -> Layer {
        let path = PathBuf::from(format!("/{kind:?}.toml"));
        match text {
            Some(text) => Layer::with(path, kind, text.into()),
            None => Layer {
                path,
                kind,
                text: None,
                value: Map::new(),
                error: None,
            },
        }
    }

    fn cospace(main: &str, theme: &str, own: Option<&str>) -> Doc {
        let layers = vec![
            layer(Kind::Main, Some(main)),
            layer(Kind::Theme, Some(theme)),
            layer(Kind::Own, own),
        ];
        Doc {
            id: COSPACE.into(),
            layers,
            note: "",
        }
    }

    fn magic(id: &str, text: &str) -> Doc {
        Doc {
            id: id.into(),
            layers: vec![layer(Kind::Main, Some(text))],
            note: "",
        }
    }

    fn edit(op: &str, path: Json, value: Json, was: Json) -> Edit {
        serde_json::from_value(
            json!({ "doc": "x", "path": path, "op": op, "value": value, "was": was }),
        )
        .unwrap()
    }

    fn planned(doc: &Doc, op: &str, path: Json, value: Json, was: Json) -> (Kind, String) {
        let plan = plan(doc, &edit(op, path, value, was)).unwrap();
        (doc.layers[plan.layer].kind, plan.text)
    }

    const MAIN: &str = "[look]\ngap = 1\nborder = 2\n\n[keys]\n\"super+shift+q\" = \"close\"\n[keys.resize]\nh = \"x\"\n\n[[rule]]\nid = 1\n";

    #[test]
    fn the_last_file_wins() {
        let own = "[look]\ngap = 3\n[keys]\n\"shift+Super+q\" = { action = \"quit\", locked = true }\n[keys.resize]\nl = \"y\"\n";
        let all = cospace(MAIN, "[look]\ngap = 2\nborder = 5\n", Some(own)).merged();
        assert_eq!(all.value["look"], json!({"gap": 3, "border": 5}));
        let keys = json!({"shift+Super+q": {"action": "quit", "locked": true}, "resize": {"h": "x", "l": "y"}});
        assert_eq!(all.value["keys"], keys);
        assert_eq!(all.from[r#"["look","gap"]"#], 2);
        assert_eq!(all.from[r#"["look","border"]"#], 1);
        assert_eq!(all.from[r#"["keys","shift+Super+q"]"#], 2);
        assert_eq!(all.from[r#"["keys","resize","h"]"#], 0);
        assert!(!all.from.contains_key(r#"["keys","super+shift+q"]"#));
        assert_eq!(all.under[r#"["look","gap"]"#], 2);
        assert_eq!(all.under[r#"["keys","shift+Super+q"]"#], "close");
        assert_eq!(all.from[r#"["rule"]"#], 0);
    }

    #[test]
    fn changes_go_to_the_own_file() {
        let doc = cospace(MAIN, "[look]\nborder = 5\n", None);
        let (kind, text) = planned(&doc, "set", json!(["look", "gap"]), json!(9), json!(1));
        assert_eq!((kind, text.as_str()), (Kind::Own, "[look]\ngap = 9\n"));
        let (kind, _) = planned(&doc, "set", json!(["look", "border"]), json!(9), json!(5));
        assert_eq!(kind, Kind::Own, "never the file of the theme");
        let (kind, _) = planned(&doc, "set", json!(["new", "x"]), json!(9), json!(null));
        assert_eq!(kind, Kind::Own);
        let (kind, text) = planned(
            &doc,
            "add",
            json!(["rule"]),
            json!({"id": 2}),
            json!([{"id": 1}]),
        );
        assert_eq!(
            (kind, text),
            (Kind::Main, format!("{MAIN}\n[[rule]]\nid = 2\n")),
            "a list is in one file"
        );
        let (kind, _) = planned(&doc, "set", json!(["rule", 0, "x"]), json!(2), json!(null));
        assert_eq!(kind, Kind::Main);
        let (kind, _) = planned(
            &doc,
            "remove",
            json!(["look", "gap"]),
            json!(null),
            json!(1),
        );
        assert_eq!(kind, Kind::Main);
        assert!(
            plan(
                &doc,
                &edit("remove", json!(["look", "border"]), json!(null), json!(5))
            )
            .is_err()
        );
        let mut alone = doc.clone();
        alone.layers.pop();
        assert_eq!(
            planned(&alone, "set", json!(["look", "gap"]), json!(9), json!(1)).0,
            Kind::Main
        );
        assert!(
            plan(
                &alone,
                &edit("set", json!(["look", "border"]), json!(9), json!(5))
            )
            .is_err()
        );
    }

    #[test]
    fn an_old_page_changes_nothing() {
        let doc = cospace(MAIN, "", Some(""));
        assert_eq!(
            plan(
                &doc,
                &edit("set", json!(["look", "gap"]), json!(9), json!(4))
            ),
            Err(No::Changed)
        );
        assert_eq!(
            plan(
                &doc,
                &edit("remove", json!(["rule", 0]), json!(null), json!({"id": 7}))
            ),
            Err(No::Changed)
        );
    }

    #[test]
    fn a_file_with_a_mistake_is_left_alone() {
        let doc = magic("shot", "a = \nb = 1\n");
        assert!(
            doc.layers[0]
                .error
                .as_deref()
                .unwrap()
                .starts_with("line 1: ")
        );
        assert!(matches!(
            plan(&doc, &edit("set", json!(["width"]), json!(9), json!(null))),
            Err(No::Bad(_))
        ));
    }

    #[test]
    fn the_short_form_of_a_theme() {
        let doc = magic("palette", "theme = \"nord\" # c\n");
        assert_eq!(doc.merged().value["theme"], json!({"name": "nord"}));
        let (_, text) = planned(
            &doc,
            "set",
            json!(["theme", "name"]),
            json!("dark"),
            json!("nord"),
        );
        assert_eq!(text, "theme = \"dark\" # c\n");
        let (_, text) = planned(
            &doc,
            "set",
            json!(["theme", "overrides", "radius"]),
            json!(4),
            json!(null),
        );
        assert_eq!(
            text,
            "theme = { name = \"nord\", overrides = { radius = 4 } } # c\n"
        );
        let (_, text) = planned(
            &doc,
            "remove",
            json!(["theme", "name"]),
            json!(null),
            json!("nord"),
        );
        assert_eq!(text, "");
    }

    #[test]
    fn what_somebody_typed() {
        let doc = magic("x", "");
        let (_, text) = planned(
            &doc,
            "add",
            json!(["a"]),
            json!({"b": {"$raw": "[1, 2]"}}),
            json!(null),
        );
        assert_eq!(text, "[[a]]\nb = [1, 2]\n");
        assert!(
            plan(
                &doc,
                &edit("set", json!(["a"]), json!({"$raw": "[1"}), json!(null))
            )
            .is_err()
        );
    }

    #[test]
    fn secrets_are_not_shown() {
        let token = format!("ghp_{}", "a1".repeat(18));
        let doc = magic(
            "x",
            &format!(
                "api_token = \"{token}\"\nlist = [\"a\", \"--k={token}\"]\npassword_env = \"MY_BACKUP_PASSWORD\"\n"
            ),
        );
        let shown = hidden("", &Json::Object(doc.merged().value));
        assert!(!shown.to_string().contains(&token));
        assert_eq!(shown["api_token"], json!({"hidden": true}));
        assert_eq!(shown["password_env"], "MY_BACKUP_PASSWORD");
        let was = shown["list"].clone();
        let (_, text) = planned(
            &doc,
            "set",
            json!(["list"]),
            json!(["b", {"hidden": true}]),
            was.clone(),
        );
        assert!(
            text.contains(&format!("[\"b\", \"--k={token}\"]")),
            "it stays in the file"
        );
        assert!(
            plan(
                &doc,
                &edit("set", json!(["list"]), json!([{"hidden": true}]), was)
            )
            .is_err()
        );
        let (_, text) = planned(
            &doc,
            "set",
            json!(["api_token"]),
            json!("new"),
            json!({"hidden": true}),
        );
        assert!(text.starts_with("api_token = \"new\"\n"));
    }

    fn group(id: &str) -> Json {
        magic_groups()
            .into_iter()
            .find(|g| g["id"] == id)
            .unwrap_or_else(|| panic!("{id}"))
    }

    fn keys(fields: &Json) -> BTreeSet<String> {
        fields
            .as_array()
            .into_iter()
            .flatten()
            .map(|f| f["key"].as_str().unwrap().to_owned())
            .collect()
    }

    /// The keys that a table takes, from what serde says about one that it does not.
    fn taken(id: &str, text: &str) -> BTreeSet<String> {
        let all = magic_problems(id, &format!("{text}\nzzz = 1\n"), Path::new("/h"));
        let (_, keys) = all[0]
            .split_once("expected ")
            .unwrap_or_else(|| panic!("{id}: {all:?}"));
        keys.split('`')
            .skip(1)
            .step_by(2)
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn every_key_of_the_strict_files_is_there() {
        for (id, at) in [
            ("quicklinks", "[[quicklink]]"),
            ("claude-presets", "[[preset]]"),
            ("claude-profiles", "[[profile]]"),
            ("claude-defaults", "[defaults]"),
            ("apps", "[[app]]"),
            ("backup", ""),
            ("sync", "[[job]]"),
            ("drives", "[[drive]]"),
            ("repo", ""),
        ] {
            let group = group(id);
            assert_eq!(
                keys(&group["fields"]),
                taken(group["doc"].as_str().unwrap(), at),
                "{id}"
            );
        }
        // serde says nothing about other keys of these.
        let link = ["name", "url", "params", "description", "prefix"]
            .map(String::from)
            .into();
        for id in ["engines", "assistants", "tools"] {
            assert_eq!(keys(&group(id)["fields"]), link, "{id}");
        }
        for (id, field, at) in [
            ("palette", "clipboard", "[clipboard]"),
            ("palette", "search", "[search]"),
            ("palette", "input", "[input]"),
            ("palette-modes", "base", "[base]"),
            ("palette-modes", "fallback", "[fallback]"),
            ("plugins", "plugins", "[plugins]"),
            ("plugins", "marketplace", "[[marketplace]]"),
            ("github", "watch", "[[watch]]"),
        ] {
            let group = group(id);
            let field = group["fields"]
                .as_array()
                .unwrap()
                .iter()
                .find(|f| f["key"] == field)
                .unwrap();
            assert_eq!(
                keys(&field["fields"]),
                taken(group["doc"].as_str().unwrap(), at),
                "{id} {at}"
            );
        }
    }

    #[test]
    fn every_key_at_the_top_is_there() {
        // A group with a place of its own is a key at the top too.
        let top = |doc: &str| {
            let mut all = BTreeSet::new();
            for g in magic_groups().iter().filter(|g| g["doc"] == doc) {
                match g["at"].as_str().unwrap() {
                    "" => all.extend(keys(&g["fields"])),
                    at => drop(all.insert(at.to_owned())),
                }
            }
            all
        };
        for doc in ["palette", "claude", "github", "drive"] {
            assert_eq!(top(doc), taken(doc, ""), "{doc}");
        }
        // Their templates name every key, some in a comment.
        for (doc, template) in [
            ("search", search::config::TEMPLATE),
            ("shot", shot::config::TEMPLATE),
            ("transcribe", transcribe::config::TEMPLATE),
            ("voice", voice::config::TEMPLATE),
        ] {
            let named = template
                .lines()
                .filter_map(|l| l.trim_start_matches(['#', ' ']).split_once(" = "));
            let named = named
                .map(|(k, _)| k.to_owned())
                .filter(|k| !k.contains(' '))
                .collect();
            assert_eq!(top(doc), named, "{doc}");
        }
        let slack = serde_json::to_value(slack::auth::Config::default()).unwrap();
        assert_eq!(
            top("slack"),
            slack.as_object().unwrap().keys().cloned().collect()
        );
        assert_eq!(
            top("teach"),
            ["default", "marketplace"].map(String::from).into()
        );
        assert_eq!(
            top("drop"),
            ["dir", "port", "max_mb", "notify"].map(String::from).into()
        );
        assert_eq!(top("tunnel"), ["domain"].map(String::from).into());
    }

    #[test]
    fn every_default_is_valid_and_true() {
        fn fits(field: &Json) {
            let kind = field["type"].as_str().unwrap();
            let known = "table tables map keys list numbers bool int number text command path color choice action regex time any";
            assert!(known.split(' ').any(|k| k == kind), "{field}");
            assert!(field["title"].is_string(), "{field}");
            assert!(
                kind != "choice" || field["options"].is_array() || field["options"] == "themes",
                "{field}"
            );
            field["fields"]
                .as_array()
                .into_iter()
                .flatten()
                .for_each(fits);
        }
        for g in magic_groups() {
            assert!(FILES.iter().any(|(id, _)| g["doc"] == *id), "{}", g["id"]);
            g["fields"].as_array().unwrap().iter().for_each(fits);
        }
        let file = |doc: &str| {
            let mut all = Map::new();
            for g in magic_groups()
                .iter()
                .filter(|g| g["doc"] == doc && g["at"] == "")
            {
                for f in g["fields"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|f| !f["default"].is_null())
                {
                    all.insert(f["key"].as_str().unwrap().into(), f["default"].clone());
                }
            }
            toml::to_string(&all).unwrap()
        };
        for (doc, _) in FILES {
            assert_eq!(
                magic_problems(doc, &file(doc), Path::new("/h")),
                Vec::<String>::new(),
                "{doc}"
            );
        }
        assert_eq!(
            search::config::parse(&file("search")).0,
            search::config::Config::default()
        );
        assert_eq!(
            shot::config::parse(&file("shot")).0,
            shot::config::Config::default()
        );
        assert_eq!(
            voice::config::parse(&file("voice")).0,
            voice::config::Config::default()
        );
        assert_eq!(
            transcribe::config::parse(&file("transcribe")).0,
            transcribe::config::Config::default()
        );
        assert_eq!(
            drop::config::parse(&file("drop")).0,
            drop::config::Config::default()
        );
        // The file sets `paths` only if somebody does.
        assert_eq!(
            backup::parse_config(&file("backup")).unwrap(),
            backup::parse_config("").unwrap()
        );
        let slack = |text: &str| toml::from_str::<slack::auth::Config>(text).unwrap();
        assert_eq!(slack(&file("slack")), slack(""));
    }

    #[test]
    fn defaults_of_jobs_and_drives() {
        let file = |id: &str, start: &str| {
            let mut all = Map::new();
            for f in group(id)["fields"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|f| !f["default"].is_null())
            {
                all.insert(f["key"].as_str().unwrap().into(), f["default"].clone());
            }
            format!("{start}{}", toml::to_string(&all).unwrap())
        };
        let job = "[[job]]\nname = \"a\"\nsource = \"/a\"\ndest = \"b:c\"\n";
        assert_eq!(
            sync::config::parse(&file("sync", job), "/h").unwrap(),
            sync::config::parse(job, "/h").unwrap()
        );
        let one = "[[drive]]\nname = \"a\"\nlocal = \"/a\"\nremote = \"b:c\"\n";
        let parse = |text: &str| drive::config::parse(text, Path::new("/h")).unwrap();
        assert_eq!(parse(&file("drives", one)), parse(one));
        assert_eq!(parse(&file("drive-host", "")), parse(""));
        let watch = "[[watch]]\nname = \"a\"\nrepos = [\"a/b\"]\n";
        let github = |text: &str| palette_core::github::Config::parse(text).unwrap();
        assert_eq!(
            github(
                &(watch.to_owned()
                    + "labels = []\nauthors = []\nexclude_authors = []\ndraft = true\nstate = \"open\"\napprove = false\nforce = false\n")
            ),
            github(watch)
        );
        let app = "[[app]]\nname = \"a\"\nurl = \"https://a\"\n";
        assert_eq!(
            app::config::parse(&format!("{app}profile = \"\"\n")).unwrap(),
            app::config::parse(app).unwrap()
        );
    }

    #[test]
    fn what_a_tool_would_not_take() {
        let bad = |id: &str, text: &str| magic_problems(id, text, Path::new("/h"));
        for (id, text, part) in [
            ("search", "results = 99", "results"),
            ("shot", "width = 99", "width"),
            ("voice", "lufs = -99", "lufs"),
            ("palette", "theme = \"nope\"", "no theme"),
            ("palette", "[theme.overrides]\nradius = 99", "radius"),
            ("palette", "[theme]\nnam = 1", "theme"),
            ("palette", "[clipboard]\nmax = 0", "1 to 1000"),
            ("palette", "[clipboard]\ndays = 0", "at least 1"),
            ("palette", "[input]\npaste_key = \"x\"", "paste_key"),
            (
                "palette",
                "[[quicklink]]\nname = \"a\"\nurl = \"javascript:1\"",
                "https://",
            ),
            ("palette", "zzz = 1", "unknown field"),
            ("claude", "[[preset]]\nname = \"a\"", "a"),
            ("apps", "[[app]]\nname = \"a\"\nurl = \"b\"", "https"),
        ] {
            let all = bad(id, text);
            assert!(
                all.len() == 1 && all[0].contains(part) && !all[0].contains('\n'),
                "{id} {text}: {all:?}"
            );
        }
        assert!(bad("palette", "theme = \"auto\"\n[clipboard]\nmax = 1000\n").is_empty());
    }
}
