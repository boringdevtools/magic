//! `plugin.toml`, schema 1 (plan section 2): types, parse, lint, prefix clash check.
//!
//! ≤ 64 KiB, ≤ 40 modes, ≤ 500 static items; an unknown key is a lint error. `lint` covers every
//! rule that needs only the file; `prefix_clashes` runs at enable time against built-ins and
//! enabled plugins. Permissions are consent text; enforced only for `runtime = "declarative"`.

use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::model::PaletteKey;
use crate::proto::{LinkParam, Syntax};

pub const SCHEMA: u32 = 1;
pub const MAX_BYTES: usize = 64 * 1024;
pub const MAX_MODES: usize = 40;
pub const MAX_STATIC_ITEMS: usize = 500;
pub const MAX_SUMMARY: usize = 120;
/// Interpreters an `exec` argv[0] may name instead of a path inside the plugin dir.
pub const INTERPRETERS: &[&str] = &["sh", "bash", "python3", "node", "deno", "bun"];
/// Variables an `fs` permission may start with.
pub const FS_ROOTS: &[&str] = &[
    "$XDG_CONFIG_HOME",
    "$XDG_DATA_HOME",
    "$XDG_STATE_HOME",
    "$XDG_CACHE_HOME",
    "$HOME",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema: u32,
    pub protocol: u32,
    pub name: String,
    pub version: String,
    pub summary: String,
    pub runtime: Runtime,
    #[serde(default)]
    pub exec: Vec<String>,
    #[serde(default)]
    pub background: bool,
    #[serde(default = "default_idle")]
    pub idle_secs: u64,
    #[serde(default)]
    pub permissions: Permissions,
    #[serde(default, rename = "mode")]
    pub modes: Vec<ModeDecl>,
    #[serde(default, rename = "action")]
    pub actions: Vec<ActionDecl>,
    #[serde(default, rename = "view")]
    pub views: Vec<ViewDecl>,
    #[serde(default)]
    pub cli: Option<CliDecl>,
    /// Oldest palette version that understands this manifest (plan palette-7 section 3); older
    /// binaries fail on the unknown key, which is the point.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_palette: Option<String>,
}

fn default_idle() -> u64 {
    300
}

fn default_debounce() -> u32 {
    30
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Runtime {
    Declarative,
    Exec,
    Bundled,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Permissions {
    /// Host names.
    #[serde(default)]
    pub net: Vec<String>,
    /// Program names.
    #[serde(default)]
    pub run: Vec<String>,
    /// Host keyring: service `magic-palette/<plugin>`, user `<name>`.
    #[serde(default)]
    pub secrets: Vec<String>,
    /// Loopback only.
    #[serde(default)]
    pub listen: Option<String>,
    /// Must start with an XDG variable or `$HOME/`.
    #[serde(default)]
    pub fs: Vec<String>,
    /// `type_text` effects (consent line: "can type into other windows").
    #[serde(default, skip_serializing_if = "is_false")]
    pub input: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModeDecl {
    pub id: String,
    pub prefix: String,
    pub title: String,
    #[serde(default)]
    pub placeholder: Option<String>,
    #[serde(default)]
    pub main: bool,
    #[serde(default)]
    pub submit: bool,
    #[serde(default)]
    pub history: bool,
    #[serde(default = "default_debounce")]
    pub debounce_ms: u32,
    /// Declarative link mode: https:// (or http://localhost), `{query}` in path/query only.
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub params: Vec<ParamDecl>,
    #[serde(default, rename = "item")]
    pub items: Vec<StaticItem>,
    /// Reserve the split preview column for the whole mode.
    #[serde(default, skip_serializing_if = "is_false")]
    pub preview: bool,
    /// The text may have several lines (Shift+Enter).
    #[serde(default, skip_serializing_if = "is_false")]
    pub multiline: bool,
    /// The host may reorder rows that carry `score` by usage.
    #[serde(default, skip_serializing_if = "is_false")]
    pub frecency: bool,
}

/// `[[mode]] params` entry: [`LinkParam`] with unknown keys rejected (the protocol type ignores them).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParamDecl {
    pub key: String,
    pub value: String,
    #[serde(default)]
    pub empty: Option<String>,
}

impl From<&ParamDecl> for LinkParam {
    fn from(p: &ParamDecl) -> LinkParam {
        LinkParam {
            key: p.key.clone(),
            value: p.value.clone(),
            empty: p.empty.clone(),
        }
    }
}

/// Declarative static item: title, subtitle?, then exactly one of url | copy | run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StaticItem {
    pub title: String,
    #[serde(default)]
    pub subtitle: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub copy: Option<String>,
    #[serde(default)]
    pub run: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionDecl {
    pub id: String,
    pub title: String,
    /// Target mode id (O10); absent = the plugin's first mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewKind {
    Editor,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViewDecl {
    pub id: String,
    pub kind: ViewKind,
    /// Forwarded to the plugin as `editor.key`; the rest is host.
    #[serde(default)]
    pub keys: Vec<String>,
    pub window: WindowDecl,
    /// Built-in editor highlighting (default plain).
    #[serde(default, skip_serializing_if = "is_plain")]
    pub syntax: Syntax,
    /// Built-in editor soft wrap (default on).
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub wrap: bool,
}

fn is_plain(s: &Syntax) -> bool {
    *s == Syntax::Plain
}

fn yes() -> bool {
    true
}

fn is_true(b: &bool) -> bool {
    *b
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowDecl {
    pub title: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CliDecl {
    #[serde(default)]
    pub commands: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Warning,
    Error,
}

/// One lint finding. `at` is a TOML-ish path (`mode[2].prefix`), empty for the whole file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub level: Level,
    pub at: String,
    pub msg: String,
}

impl fmt::Display for Issue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let lvl = match self.level {
            Level::Error => "error",
            Level::Warning => "warning",
        };
        if self.at.is_empty() {
            write!(f, "{lvl}: {}", self.msg)
        } else {
            write!(f, "{lvl}: {}: {}", self.at, self.msg)
        }
    }
}

/// Parse and lint. `Err` holds at least one error (parse failures are one error each).
/// `Ok` may carry warnings.
pub fn load(text: &str) -> Result<(Manifest, Vec<Issue>), Vec<Issue>> {
    let m = parse(text).map_err(|e| vec![e])?;
    let issues = lint(&m);
    if issues.iter().any(|i| i.level == Level::Error) {
        Err(issues)
    } else {
        Ok((m, issues))
    }
}

/// Parse only (size limit, TOML, unknown keys).
pub fn parse(text: &str) -> Result<Manifest, Issue> {
    if text.len() > MAX_BYTES {
        return Err(err(
            "",
            format!("{} bytes; the limit is 64 KiB", text.len()),
        ));
    }
    toml::from_str(text).map_err(|e| err("", e.message().to_string()))
}

fn err(at: impl Into<String>, msg: impl Into<String>) -> Issue {
    Issue {
        level: Level::Error,
        at: at.into(),
        msg: msg.into(),
    }
}

fn warn(at: impl Into<String>, msg: impl Into<String>) -> Issue {
    Issue {
        level: Level::Warning,
        at: at.into(),
        msg: msg.into(),
    }
}

fn charset(s: &str, min: usize, max: usize, ok: fn(char) -> bool) -> bool {
    let n = s.chars().count();
    (min..=max).contains(&n) && s.chars().all(ok)
}

fn is_slug(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'
}

fn is_name(s: &str) -> bool {
    charset(s, 1, 32, is_slug)
}

fn is_id(s: &str) -> bool {
    charset(s, 1, 24, is_slug)
}

fn is_prefix(s: &str) -> bool {
    charset(s, 1, 3, |c| c.is_ascii_lowercase())
}

fn is_host(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 253
        && !s.starts_with(['.', '-'])
        && !s.ends_with(['.', '-'])
        && !s.contains("..")
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '.')
}

fn is_program(s: &str) -> bool {
    charset(s, 1, 64, |c| {
        c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+')
    }) && s != "."
        && s != ".."
}

/// Link URL rule (mode `url`, static item `url`): `https://`, or `http://localhost[:port]`;
/// `{query}` only after the host. Returns the problem.
pub fn url_problem(url: &str) -> Option<String> {
    let rest = if let Some(r) = url.strip_prefix("https://") {
        r
    } else if let Some(r) = url.strip_prefix("http://") {
        let host = r.split(['/', '?', '#']).next().unwrap_or("");
        let name = host.split(':').next().unwrap_or("");
        if name != "localhost" && name != "127.0.0.1" {
            return Some("http:// only for localhost; use https://".into());
        }
        r
    } else {
        return Some("must start with https:// (or http://localhost)".into());
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() {
        return Some("no host".into());
    }
    if authority.contains('{') || authority.contains('@') {
        return Some("{query} (and user info) may only appear in the path or query".into());
    }
    if url
        .split_once('#')
        .is_some_and(|(_, frag)| frag.contains('{'))
    {
        return Some("{query} may only appear in the path or query, not the fragment".into());
    }
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Some("contains whitespace".into());
    }
    None
}

/// Every file-local rule of plan section 2.
pub fn lint(m: &Manifest) -> Vec<Issue> {
    let mut out = Vec::new();
    let decl = m.runtime == Runtime::Declarative;
    if m.schema != SCHEMA {
        out.push(err(
            "schema",
            format!("schema {} is not supported (want 1)", m.schema),
        ));
    }
    if m.protocol != crate::proto::VERSION {
        out.push(err(
            "protocol",
            format!("protocol {} is not supported (want 1)", m.protocol),
        ));
    }
    if !is_name(&m.name) {
        out.push(err("name", "want [a-z0-9-]{1,32}"));
    }
    if m.version.trim().is_empty() || m.version.chars().any(char::is_whitespace) {
        out.push(err("version", "want a version without spaces, e.g. 0.1.0"));
    }
    if m.summary.trim().is_empty() || m.summary.contains('\n') {
        out.push(err("summary", "want one non-empty line"));
    } else if m.summary.chars().count() > MAX_SUMMARY {
        out.push(err("summary", "longer than 120 chars"));
    }

    // runtime / exec
    match m.runtime {
        Runtime::Exec => match m.exec.first() {
            None => out.push(err("exec", "runtime \"exec\" needs exec = [\"./bin/x\"]")),
            Some(a0) => {
                if let Some(p) = argv0_problem(a0) {
                    out.push(err("exec[0]", p));
                }
            }
        },
        _ if !m.exec.is_empty() => out.push(err("exec", "only for runtime = \"exec\"")),
        _ => {}
    }
    if decl {
        if m.background {
            out.push(err("background", "a declarative plugin has no process"));
        }
        if !m.actions.is_empty() {
            out.push(err(
                "action",
                "a declarative plugin has no process to run actions",
            ));
        }
        if !m.views.is_empty() {
            out.push(err(
                "view",
                "a declarative plugin has no process to drive a view",
            ));
        }
        if m.cli.as_ref().is_some_and(|c| !c.commands.is_empty()) {
            out.push(err(
                "cli",
                "a declarative plugin has no process to run commands",
            ));
        }
    }

    // permissions
    let p = &m.permissions;
    for (i, h) in p.net.iter().enumerate() {
        if !is_host(h) {
            out.push(err(
                format!("permissions.net[{i}]"),
                "want a host name (no scheme, port, path or wildcard)",
            ));
        }
    }
    for (i, r) in p.run.iter().enumerate() {
        if !is_program(r) {
            out.push(err(
                format!("permissions.run[{i}]"),
                "want a program name (no path)",
            ));
        }
    }
    for (i, s) in p.secrets.iter().enumerate() {
        if !charset(s, 1, 64, |c| is_slug(c) || c == '_' || c == '.') {
            out.push(err(
                format!("permissions.secrets[{i}]"),
                "want [a-z0-9._-]{1,64}",
            ));
        }
    }
    if let Some(l) = &p.listen
        && !matches!(l.as_str(), "127.0.0.1" | "::1" | "localhost")
    {
        out.push(err("permissions.listen", "loopback only (127.0.0.1)"));
    }
    for (i, f) in p.fs.iter().enumerate() {
        if let Some(pr) = fs_problem(f) {
            out.push(err(format!("permissions.fs[{i}]"), pr));
        }
    }

    // modes
    if m.modes.len() > MAX_MODES {
        out.push(err("mode", format!("{} modes; at most 40", m.modes.len())));
    }
    let mut ids = BTreeSet::new();
    let mut prefixes = BTreeSet::new();
    let mut static_items = 0;
    for (i, md) in m.modes.iter().enumerate() {
        let at = |f: &str| format!("mode[{i}].{f}");
        if !is_id(&md.id) {
            out.push(err(at("id"), "want [a-z0-9-]{1,24}"));
        } else if !ids.insert(md.id.as_str()) {
            out.push(err(at("id"), format!("duplicate mode id {:?}", md.id)));
        }
        if !is_prefix(&md.prefix) {
            out.push(err(at("prefix"), "want [a-z]{1,3}"));
        } else if !prefixes.insert(md.prefix.as_str()) {
            out.push(err(
                at("prefix"),
                format!("prefix {:?} used twice", md.prefix),
            ));
        }
        if md.title.trim().is_empty() {
            out.push(err(at("title"), "empty"));
        }
        if md.debounce_ms > 500 {
            out.push(err(at("debounce_ms"), "0-500"));
        }
        if let Some(u) = &md.url {
            if !decl {
                out.push(err(at("url"), "only for runtime = \"declarative\""));
            } else if let Some(pr) = url_problem(u) {
                out.push(err(at("url"), pr));
            }
        }
        if !md.params.is_empty() && md.url.is_none() {
            out.push(err(at("params"), "params need url"));
        }
        for (j, pa) in md.params.iter().enumerate() {
            if pa.key.is_empty() {
                out.push(err(format!("mode[{i}].params[{j}].key"), "empty"));
            }
        }
        if !md.items.is_empty() && !decl {
            out.push(err(
                at("item"),
                "static items only for runtime = \"declarative\"",
            ));
        }
        if decl && md.url.is_none() && md.items.is_empty() {
            out.push(err(
                at("url"),
                "a declarative mode needs url or [[mode.item]]",
            ));
        }
        if decl && md.url.is_some() && !md.items.is_empty() {
            out.push(err(at("item"), "a link mode (url) has no static items"));
        }
        if decl && md.url.is_some() {
            let in_url = md.url.as_deref().is_some_and(|u| u.contains("{query}"));
            let in_params = md.params.iter().any(|p| p.value.contains("{query}"));
            if !in_url && !in_params {
                out.push(warn(
                    at("url"),
                    "{query} appears neither in url nor in params",
                ));
            }
        }
        static_items += md.items.len();
        for (j, it) in md.items.iter().enumerate() {
            let at = |f: &str| format!("mode[{i}].item[{j}].{f}");
            if it.title.trim().is_empty() {
                out.push(err(at("title"), "empty"));
            }
            let n = [it.url.is_some(), it.copy.is_some(), it.run.is_some()]
                .iter()
                .filter(|b| **b)
                .count();
            if n != 1 {
                out.push(err(
                    format!("mode[{i}].item[{j}]"),
                    "want exactly one of url, copy, run",
                ));
            }
            if let Some(pr) = it.url.as_deref().and_then(url_problem) {
                out.push(err(at("url"), pr));
            }
            if let Some(argv) = &it.run {
                match argv.first() {
                    None => out.push(err(at("run"), "empty argv")),
                    Some(a0) if !p.run.contains(a0) => {
                        out.push(err(at("run"), format!("{a0:?} is not in permissions.run")))
                    }
                    _ => {}
                }
            }
        }
    }
    if static_items > MAX_STATIC_ITEMS {
        out.push(err(
            "mode",
            format!("{static_items} static items; at most 500"),
        ));
    }

    // actions
    let mut aids = BTreeSet::new();
    for (i, a) in m.actions.iter().enumerate() {
        if !is_id(&a.id) {
            out.push(err(format!("action[{i}].id"), "want [a-z0-9-]{1,24}"));
        } else if !aids.insert(a.id.as_str()) {
            out.push(err(
                format!("action[{i}].id"),
                format!("duplicate action id {:?}", a.id),
            ));
        }
        if a.title.trim().is_empty() {
            out.push(err(format!("action[{i}].title"), "empty"));
        }
        if let Some(id) = &a.mode
            && !m.modes.iter().any(|x| &x.id == id)
        {
            out.push(err(
                format!("action[{i}].mode"),
                format!("no mode with id {id:?}"),
            ));
        }
    }

    // views
    let mut vids = BTreeSet::new();
    for (i, v) in m.views.iter().enumerate() {
        let at = |f: &str| format!("view[{i}].{f}");
        if !is_id(&v.id) {
            out.push(err(at("id"), "want [a-z0-9-]{1,24}"));
        } else if !vids.insert(v.id.as_str()) {
            out.push(err(at("id"), format!("duplicate view id {:?}", v.id)));
        }
        for (j, k) in v.keys.iter().enumerate() {
            if let Err(e) = k.parse::<PaletteKey>() {
                out.push(err(format!("view[{i}].keys[{j}]"), e.to_string()));
            }
        }
        if v.window.title.trim().is_empty() {
            out.push(err(at("window.title"), "empty"));
        }
        for (f, n) in [
            ("window.width", v.window.width),
            ("window.height", v.window.height),
        ] {
            if !(200..=4000).contains(&n) {
                out.push(err(at(f), "200-4000"));
            }
        }
    }

    // cli
    if let Some(c) = &m.cli {
        let mut seen = BTreeSet::new();
        for (i, cmd) in c.commands.iter().enumerate() {
            if !is_name(cmd) {
                out.push(err(format!("cli.commands[{i}]"), "want [a-z0-9-]{1,32}"));
            } else if !seen.insert(cmd.as_str()) {
                out.push(err(format!("cli.commands[{i}]"), "duplicate"));
            }
        }
    }

    if m.background && m.idle_secs != default_idle() {
        out.push(warn("idle_secs", "ignored while background = true"));
    }
    out
}

/// `exec[0]`: a relative path inside the plugin dir (no `..`, not absolute) or an interpreter.
pub fn argv0_problem(a0: &str) -> Option<String> {
    if INTERPRETERS.contains(&a0) {
        return None;
    }
    if a0.is_empty() {
        return Some("empty".into());
    }
    if a0.starts_with('/') || a0.starts_with('~') || a0.contains('\\') {
        return Some(
            "must be relative to the plugin dir (./bin/x) or one of sh bash python3 node deno bun"
                .into(),
        );
    }
    let rel = a0.strip_prefix("./").unwrap_or(a0);
    if !a0.starts_with("./") && !rel.contains('/') {
        return Some(format!(
            "{a0:?} would be looked up on PATH; write ./{a0} or use one of sh bash python3 node deno bun"
        ));
    }
    if rel.split('/').any(|c| c == ".." || c.is_empty()) {
        return Some("must stay inside the plugin dir".into());
    }
    None
}

/// `fs` permission: starts with an XDG variable or `$HOME/`, no `..`.
pub fn fs_problem(f: &str) -> Option<String> {
    let root = FS_ROOTS.iter().find(|r| {
        f.strip_prefix(**r)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    });
    match root {
        None => Some("must start with $XDG_CONFIG_HOME, $XDG_DATA_HOME, $XDG_STATE_HOME, $XDG_CACHE_HOME or $HOME/".into()),
        Some(&"$HOME") if f == "$HOME" || f == "$HOME/" => Some("the whole home directory is too broad".into()),
        Some(_) if f.split('/').any(|c| c == "..") => Some("no ..".into()),
        Some(_) => None,
    }
}

/// Enable-time check: each mode prefix against `taken` (`(prefix, owner)`, e.g. built-ins from
/// `modes::reserved_prefixes()` and enabled plugins). The engine's `>l` / `>le` space rule makes
/// a prefix that starts another legal, so only equal prefixes clash.
pub fn prefix_clashes(m: &Manifest, taken: &[(String, String)]) -> Vec<Issue> {
    let mut out = Vec::new();
    for (i, md) in m.modes.iter().enumerate() {
        if let Some((_, owner)) = taken.iter().find(|(p, o)| *p == md.prefix && *o != m.name) {
            out.push(err(
                format!("mode[{i}].prefix"),
                format!("prefix {:?} is taken by {owner}", md.prefix),
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const KAIHUMAN: &str = r#"
schema = 1
protocol = 1
name = "kaihuman"
version = "0.1.0"
summary = "kaihuman notes, bookmarks and braindumps from GitHub"
runtime = "bundled"
background = true

[permissions]
net = ["api.github.com", "app.kaihuman.com"]
run = ["xdg-open"]
secrets = ["github-token"]
listen = "127.0.0.1"
fs = ["$XDG_DATA_HOME/kaihuman", "$XDG_CONFIG_HOME/kaihuman"]

[[mode]]
id = "bookmarks"
prefix = "b"
title = "Bookmarks"
placeholder = "Search bookmarks"
main = true

[[mode]]
id = "github-work"
prefix = "gw"
title = "GitHub work"
debounce_ms = 0

[[action]]
id = "sync-now"
title = "Sync with GitHub now"

[[view]]
id = "braindump"
kind = "editor"
keys = ["ctrl+n", "ctrl+o", "ctrl+enter", "ctrl+i", "ctrl+s"]
window = { title = "kaihuman-braindump", width = 760, height = 520 }
syntax = "markdown"

[cli]
commands = ["login", "logout", "native-host"]
"#;

    const LINKS: &str = r#"
schema = 1
protocol = 1
name = "links-example"
version = "0.1.0"
summary = "Example declarative links"
runtime = "declarative"

[permissions]
run = ["git"]

[[mode]]
id = "logs"
prefix = "lg"
title = "Logs"
url = "https://logs.example.com/search"
params = [{ key = "q", value = "level:error AND \"{query}\"", empty = "level:error" }]

[[mode]]
id = "links"
prefix = "ln"
title = "Links"
[[mode.item]]
title = "Docs"
url = "https://example.com/docs"
[[mode.item]]
title = "Email"
copy = "me@example.com"
[[mode.item]]
title = "Status"
run = ["git", "status"]
"#;

    #[test]
    fn good_manifests() {
        let (m, w) = load(KAIHUMAN).unwrap_or_else(|e| panic!("{e:?}"));
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(m.idle_secs, 300);
        assert_eq!(m.modes[0].debounce_ms, 30);
        assert_eq!(m.modes[1].debounce_ms, 0);
        assert_eq!(m.views[0].window.width, 760);
        assert_eq!(m.views[0].syntax, Syntax::Markdown);
        assert!(m.views[0].wrap);
        let (m, w) = load(LINKS).unwrap_or_else(|e| panic!("{e:?}"));
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(m.modes[0].params[0].empty.as_deref(), Some("level:error"));
        assert_eq!(m.modes[1].items.len(), 3);
    }

    #[test]
    fn manifest_new_keys() {
        let text = KAIHUMAN
            .replace(
                "runtime = \"bundled\"",
                "runtime = \"bundled\"\nmin_palette = \"0.3.0\"",
            )
            .replace(
                "main = true",
                "main = true\npreview = true\nfrecency = true",
            )
            .replace(
                "title = \"Sync with GitHub now\"",
                "title = \"Sync with GitHub now\"\nmode = \"bookmarks\"",
            )
            .replace("fs = [", "input = true\nfs = [");
        let (m, w) = load(&text).unwrap_or_else(|e| panic!("{e:?}"));
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(m.min_palette.as_deref(), Some("0.3.0"));
        assert!(m.modes[0].preview && m.modes[0].frecency);
        assert!(!m.modes[1].preview && !m.modes[1].frecency);
        assert_eq!(m.actions[0].mode.as_deref(), Some("bookmarks"));
        assert!(m.permissions.input);
        let (old, _) = load(KAIHUMAN).unwrap();
        assert!(
            old.min_palette.is_none() && !old.permissions.input && old.actions[0].mode.is_none()
        );
    }

    /// (edit to KAIHUMAN or LINKS, expected issue `at`, substring of msg).
    fn bad(base: &str, from: &str, to: &str, at: &str, msg: &str) {
        assert!(base.contains(from), "fixture lacks {from:?}");
        let text = base.replacen(from, to, 1);
        let issues = match load(&text) {
            Ok((_, w)) => w,
            Err(e) => e,
        };
        assert!(
            issues.iter().any(|i| i.at == at && i.msg.contains(msg)),
            "{from:?} -> {to:?}: want {at}: {msg}; got {issues:?}"
        );
    }

    #[test]
    fn lint_table() {
        let k = KAIHUMAN;
        let l = LINKS;
        // parse level
        bad(
            k,
            "background = true",
            "background = true\ncolour = 1",
            "",
            "unknown field",
        );
        bad(
            k,
            "title = \"Bookmarks\"",
            "title = \"Bookmarks\"\nicons = 1",
            "",
            "unknown field",
        );
        bad(
            k,
            "syntax = \"markdown\"",
            "syntax = \"rich\"",
            "",
            "unknown variant",
        );
        bad(k, "schema = 1", "schema = 2", "schema", "not supported");
        bad(
            k,
            "protocol = 1",
            "protocol = 3",
            "protocol",
            "not supported",
        );
        bad(
            k,
            "name = \"kaihuman\"",
            "name = \"Kai Human\"",
            "name",
            "[a-z0-9-]",
        );
        bad(
            k,
            "version = \"0.1.0\"",
            "version = \"0.1 beta\"",
            "version",
            "without spaces",
        );
        bad(
            k,
            "summary = \"kaihuman notes",
            "summary = \"x\\nkaihuman notes",
            "summary",
            "one",
        );
        bad(
            k,
            "summary = \"kaihuman",
            &format!("summary = \"{}", "x".repeat(121)),
            "summary",
            "120",
        );
        // bad prefix / clash inside the file
        bad(
            k,
            "prefix = \"b\"",
            "prefix = \"B\"",
            "mode[0].prefix",
            "[a-z]{1,3}",
        );
        bad(
            k,
            "prefix = \"b\"",
            "prefix = \"book\"",
            "mode[0].prefix",
            "[a-z]{1,3}",
        );
        bad(
            k,
            "prefix = \"gw\"",
            "prefix = \"b\"",
            "mode[1].prefix",
            "used twice",
        );
        bad(
            k,
            "id = \"github-work\"",
            "id = \"bookmarks\"",
            "mode[1].id",
            "duplicate",
        );
        bad(
            k,
            "debounce_ms = 0",
            "debounce_ms = 900",
            "mode[1].debounce_ms",
            "0-500",
        );
        // runtime / argv[0]
        bad(
            k,
            "runtime = \"bundled\"",
            "runtime = \"exec\"",
            "exec",
            "needs exec",
        );
        bad(
            k,
            "runtime = \"bundled\"",
            "runtime = \"bundled\"\nexec = [\"x\"]",
            "exec",
            "only for",
        );
        let exec = |a0: &str| {
            k.replacen(
                "runtime = \"bundled\"",
                &format!("runtime = \"exec\"\nexec = [\"{a0}\"]"),
                1,
            )
        };
        for (a0, msg) in [
            ("/usr/bin/x", "relative"),
            ("x", "PATH"),
            ("./../x", "inside"),
            ("bin/../../x", "inside"),
            ("perl", "PATH"),
        ] {
            bad(&exec(a0), "summary", "summary", "exec[0]", msg);
        }
        for a0 in ["./bin/x", "bin/x", "python3", "sh"] {
            assert!(load(&exec(a0)).is_ok(), "{a0}");
        }
        // permissions / fs
        bad(
            k,
            "\"api.github.com\"",
            "\"https://api.github.com\"",
            "permissions.net[0]",
            "host name",
        );
        bad(
            k,
            "\"api.github.com\"",
            "\"*.github.com\"",
            "permissions.net[0]",
            "host name",
        );
        bad(
            k,
            "run = [\"xdg-open\"]",
            "run = [\"/usr/bin/xdg-open\"]",
            "permissions.run[0]",
            "no path",
        );
        bad(
            k,
            "listen = \"127.0.0.1\"",
            "listen = \"0.0.0.0\"",
            "permissions.listen",
            "loopback",
        );
        bad(
            k,
            "\"$XDG_DATA_HOME/kaihuman\"",
            "\"/etc\"",
            "permissions.fs[0]",
            "must start",
        );
        bad(
            k,
            "\"$XDG_DATA_HOME/kaihuman\"",
            "\"$HOME\"",
            "permissions.fs[0]",
            "too broad",
        );
        bad(
            k,
            "\"$XDG_DATA_HOME/kaihuman\"",
            "\"$XDG_DATA_HOMEX\"",
            "permissions.fs[0]",
            "must start",
        );
        bad(
            k,
            "\"$XDG_DATA_HOME/kaihuman\"",
            "\"$XDG_DATA_HOME/../x\"",
            "permissions.fs[0]",
            "no ..",
        );
        // views / cli / actions
        bad(
            k,
            "\"ctrl+i\"",
            "\"hyper+i\"",
            "view[0].keys[3]",
            "not a key",
        );
        bad(
            k,
            "width = 760",
            "width = 50",
            "view[0].window.width",
            "200-4000",
        );
        bad(
            k,
            "kind = \"editor\"",
            "kind = \"canvas\"",
            "",
            "unknown variant",
        );
        bad(
            k,
            "\"native-host\"",
            "\"login\"",
            "cli.commands[2]",
            "duplicate",
        );
        bad(
            k,
            "id = \"sync-now\"",
            "id = \"Sync now\"",
            "action[0].id",
            "[a-z0-9-]",
        );
        bad(
            k,
            "background = true",
            "background = true\nidle_secs = 5",
            "idle_secs",
            "ignored",
        );
        // declarative rules and URL template
        bad(
            l,
            "https://logs.example.com/search",
            "http://logs.example.com/search",
            "mode[0].url",
            "localhost",
        );
        bad(
            l,
            "https://logs.example.com/search",
            "ftp://x",
            "mode[0].url",
            "https://",
        );
        bad(
            l,
            "https://logs.example.com/search",
            "https://{query}.example.com/",
            "mode[0].url",
            "path or query",
        );
        bad(
            l,
            "https://logs.example.com/search",
            "https://logs.example.com/s#{query}",
            "mode[0].url",
            "fragment",
        );
        bad(
            l,
            "empty = \"level:error\" }",
            "empty = \"level:error\", extra = 1 }",
            "",
            "unknown field",
        );
        bad(
            l,
            "\"level:error AND \\\"{query}\\\"\"",
            "\"x\"",
            "mode[0].url",
            "neither",
        );
        bad(
            l,
            "run = [\"git\", \"status\"]",
            "run = [\"rm\", \"-rf\"]",
            "mode[1].item[2].run",
            "permissions.run",
        );
        bad(
            l,
            "copy = \"me@example.com\"",
            "copy = \"x\"\nurl = \"https://x\"",
            "mode[1].item[1]",
            "exactly one",
        );
        bad(
            l,
            "runtime = \"declarative\"",
            "runtime = \"declarative\"\nbackground = true",
            "background",
            "no process",
        );
        bad(
            l,
            "url = \"https://example.com/docs\"",
            "url = \"javascript:alert(1)\"",
            "mode[1].item[0].url",
            "https://",
        );
        bad(
            k,
            "main = true",
            "main = true\nurl = \"https://x/{query}\"",
            "mode[0].url",
            "only for",
        );
        let many_modes: String = (0..41)
            .map(|i| {
                format!(
                    "[[mode]]\nid = \"m{i}\"\nprefix = \"{}\"\ntitle = \"M\"\n",
                    prefix_n(i)
                )
            })
            .collect();
        let text = format!(
            "schema = 1\nprotocol = 1\nname = \"x\"\nversion = \"1\"\nsummary = \"x\"\nruntime = \"bundled\"\n{many_modes}"
        );
        let e = load(&text).unwrap_err();
        assert!(
            e.iter().any(|i| i.at == "mode" && i.msg.contains("40")),
            "{e:?}"
        );
    }

    fn prefix_n(i: usize) -> String {
        let a = (b'a' + (i / 26) as u8) as char;
        let b = (b'a' + (i % 26) as u8) as char;
        format!("{a}{b}")
    }

    #[test]
    fn size_limit() {
        let text = format!("{KAIHUMAN}\n# {}", "x".repeat(MAX_BYTES));
        let e = load(&text).unwrap_err();
        assert!(e[0].msg.contains("64 KiB"), "{e:?}");
    }

    #[test]
    fn clash_with_builtins_and_plugins() {
        let (m, _) = load(KAIHUMAN).unwrap();
        let taken = vec![
            ("k".to_string(), "built-in convert".to_string()),
            ("b".to_string(), "other-plugin".to_string()),
        ];
        let c = prefix_clashes(&m, &taken);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].at, "mode[0].prefix");
        assert!(c[0].msg.contains("other-plugin"));
        // re-enabling itself is not a clash
        let own = vec![("b".to_string(), "kaihuman".to_string())];
        assert!(prefix_clashes(&m, &own).is_empty());
        // reserved built-ins
        let reserved: Vec<(String, String)> = crate::modes::reserved_prefixes()
            .into_iter()
            .map(|p| (p, "built-in".to_string()))
            .collect();
        assert!(
            prefix_clashes(&m, &reserved).is_empty(),
            "b and gw are free"
        );
    }
}
