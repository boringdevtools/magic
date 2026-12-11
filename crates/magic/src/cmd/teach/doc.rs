//! Doc schema 1: parse and lint (caps, charset, names, `TODO`, undeclared vars). Pure.

use anyhow::{Result, bail};

use super::types::{Doc, Issue};

/// Deserialize a doc; `schema > 1` = error "update magic". Does not lint.
pub fn parse(_text: &str) -> Result<Doc> {
    bail!("todo")
}

/// Every rule of the plan's "Data formats" table; `stem` = the file stem the name must equal.
pub fn lint(_text: &str, _stem: &str) -> Vec<Issue> {
    vec![Issue::error("todo")]
}
