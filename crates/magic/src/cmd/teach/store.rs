//! Doc files: resolve a name to file + source, sha256, atomic write, list. IO.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use super::paths::Paths;
use super::types::Source;

/// A resolved doc file.
#[derive(Debug, Clone, PartialEq)]
pub struct Resolved {
    pub path: PathBuf,
    pub source: Source,
    pub text: String,
}

/// S1: local docs only (`market` other than `local` = not found).
pub fn resolve(_tool: &str, _market: Option<&str>, _paths: &Paths) -> Result<Option<Resolved>> {
    bail!("todo")
}

pub fn sha256_hex(_bytes: &[u8]) -> String {
    String::new()
}

/// tmp file in the same dir + rename; `mode` applied before the rename.
pub fn write_atomic(_path: &Path, _bytes: &[u8], _mode: Option<u32>) -> Result<()> {
    bail!("todo")
}
