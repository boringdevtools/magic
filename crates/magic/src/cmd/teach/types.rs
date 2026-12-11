//! Serde structs of the teach formats (doc schema 1, overlay) and the shared data the pure
//! modules exchange (`Merged`, `Meta`, `Issue`). Plan: docs/plans/teach-3-plan.md.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Cli,
    Api,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Cli => "cli",
            Kind::Api => "api",
        }
    }
}

/// A tool doc, schema 1. Unknown keys are ignored here (`doc::lint` warns about them).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Doc {
    pub schema: i64,
    pub name: String,
    pub kind: Kind,
    pub summary: String,
    pub doc_version: i64,
    #[serde(default)]
    pub tool_version: Option<String>,
    #[serde(default, rename = "var")]
    pub vars: Vec<Var>,
    #[serde(default)]
    pub auth: Option<Auth>,
    #[serde(default, rename = "task")]
    pub tasks: Vec<Task>,
    #[serde(default, rename = "gotcha")]
    pub gotchas: Vec<Gotcha>,
    #[serde(default)]
    pub output: Option<Output>,
    #[serde(default, rename = "command")]
    pub commands: Vec<Command>,
    #[serde(default)]
    pub api: Option<Api>,
    #[serde(default, rename = "endpoint")]
    pub endpoints: Vec<Endpoint>,
}

/// `kind` of a `[[var]]`: one value, or a list of named entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VarKind {
    #[default]
    String,
    List,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Var {
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub example: Option<String>,
    #[serde(default)]
    pub default: Option<String>,
    #[serde(default)]
    pub secret: bool,
    #[serde(default)]
    pub kind: VarKind,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct Auth {
    #[serde(default)]
    pub steps: Vec<String>,
    #[serde(default)]
    pub check: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Task {
    pub title: String,
    pub run: String,
    #[serde(default)]
    pub parse: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Gotcha {
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct Output {
    #[serde(default)]
    pub json_flag: Option<String>,
    #[serde(default)]
    pub errors: Option<String>,
    #[serde(default)]
    pub paging: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Command {
    pub name: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Api {
    pub base_url: String,
    /// `bearer` | `basic` | `header:<Name>`
    pub auth: String,
    pub token_var: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Endpoint {
    pub method: String,
    pub path: String,
    pub summary: String,
}

/// An overlay value: a plain string, or a reference (`{ env = "N" }`, `{ ee = "f", env = "N" }`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum VarValue {
    Plain(String),
    Ref {
        env: String,
        #[serde(default)]
        ee: Option<String>,
    },
    List(Vec<ListEntry>),
}

/// One entry of a list var (`env` is a reference name, rendered `$ENV`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ListEntry {
    pub name: String,
    pub value: String,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub env: Option<String>,
}

/// A user or project overlay. Unknown keys are ignored here (`overlay::parse` warns).
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct Overlay {
    #[serde(default)]
    pub vars: BTreeMap<String, VarValue>,
    #[serde(default, rename = "task")]
    pub tasks: Vec<Task>,
    #[serde(default, rename = "gotcha")]
    pub gotchas: Vec<Gotcha>,
}

/// Where a var value or a list entry comes from. Doc entries of lists carry no scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    Default,
    /// An installed marketplace overlay, by market name.
    Market(String),
    User,
    Project,
}

impl Scope {
    pub fn as_str(&self) -> &str {
        match self {
            Scope::Default => "default",
            Scope::Market(m) => m,
            Scope::User => "user",
            Scope::Project => "project",
        }
    }
}

/// One `[[var]]` of the doc with its winning value (`None` = missing).
#[derive(Debug, Clone, PartialEq)]
pub struct MergedVar {
    pub var: Var,
    pub value: Option<(VarValue, Scope)>,
}

/// Doc + overlays after `overlay::merge`. Lists: doc entries (`None`), then markets, user, project.
#[derive(Debug, Clone, PartialEq)]
pub struct Merged {
    pub doc: Doc,
    pub vars: Vec<MergedVar>,
    pub tasks: Vec<(Option<Scope>, Task)>,
    pub gotchas: Vec<(Option<Scope>, Gotcha)>,
    pub user_overlay: bool,
    pub project_overlay: bool,
    /// Names of the market overlays merged, in resolution order.
    pub market_overlays: Vec<String>,
}

/// Provenance of the shown doc.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Local,
    /// Installed copy: marketplace name, 40-hex commit, 64-hex sha256 of the file.
    Market {
        name: String,
        commit: String,
        sha256: String,
    },
}

/// Page metadata that does not come from the doc.
#[derive(Debug, Clone, PartialEq)]
pub struct Meta {
    pub source: Source,
    /// The user overlay path named in MISSING hints.
    pub user_overlay_path: PathBuf,
    /// A project overlay found but not trusted (adds header line 4).
    pub untrusted: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Vars,
    Auth,
    Tasks,
    Gotchas,
    Output,
    Commands,
    Endpoints,
}

impl Section {
    pub fn parse(s: &str) -> Option<Section> {
        Some(match s {
            "vars" => Section::Vars,
            "auth" => Section::Auth,
            "tasks" => Section::Tasks,
            "gotchas" => Section::Gotchas,
            "output" => Section::Output,
            "commands" => Section::Commands,
            "endpoints" => Section::Endpoints,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Error,
    Warning,
}

/// A lint finding; printed as `<file>: error|warning: <msg>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub level: Level,
    pub msg: String,
}

impl Issue {
    pub fn error(msg: impl Into<String>) -> Issue {
        Issue {
            level: Level::Error,
            msg: msg.into(),
        }
    }
    pub fn warning(msg: impl Into<String>) -> Issue {
        Issue {
            level: Level::Warning,
            msg: msg.into(),
        }
    }
}

/// Subcommand words; a doc cannot use one as its name (D2).
pub const RESERVED: [&str; 13] = [
    "list",
    "search",
    "lint",
    "trust",
    "agent",
    "marketplace",
    "install",
    "update",
    "remove",
    "index",
    "new",
    "guide",
    "help",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn var_value_untagged() {
        let o: Overlay = toml::from_str(
            "[vars]\na = \"x\"\nb = { env = \"B\" }\nc = { ee = \"f\", env = \"C\" }\n",
        )
        .unwrap();
        assert_eq!(o.vars["a"], VarValue::Plain("x".into()));
        assert_eq!(
            o.vars["b"],
            VarValue::Ref {
                env: "B".into(),
                ee: None
            }
        );
        assert_eq!(
            o.vars["c"],
            VarValue::Ref {
                env: "C".into(),
                ee: Some("f".into())
            }
        );
    }

    #[test]
    fn doc_fixture_deserializes() {
        let d: Doc = toml::from_str(include_str!(
            "../../../tests/fixtures/teach/docs/auth0.toml"
        ))
        .unwrap();
        assert_eq!(d.kind, Kind::Cli);
        assert_eq!(d.vars.len(), 3);
        assert!(d.vars[2].secret);
        assert_eq!(d.commands.len(), 2);
    }
}
