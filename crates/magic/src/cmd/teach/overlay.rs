//! Overlays (teach-2-eval.md 2.7): parse, value rules against the doc, merge. Pure.

use anyhow::{Result, bail};

use super::types::{Doc, Issue, Merged, Overlay};

/// Deserialize an overlay and check it against `doc`; warnings (unknown keys) are returned,
/// rule violations are an error naming the key, never the value.
pub fn parse(_text: &str, _doc: &Doc) -> Result<(Overlay, Vec<Issue>)> {
    bail!("todo")
}

/// doc `default` < user < project for vars; lists append doc, user, project.
pub fn merge(_doc: &Doc, _user: Option<&Overlay>, _project: Option<&Overlay>) -> Merged {
    todo!()
}
