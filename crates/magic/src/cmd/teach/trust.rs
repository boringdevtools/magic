//! Project overlay trust (teach-2-eval.md 2.1 Q7): pure `Store` of path + sha256, project lookup,
//! tty prompt.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use super::paths::Paths;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trusted {
    pub path: PathBuf,
    pub sha256: String,
}

/// `trust.toml`: `schema = 1`, `[[trusted]] path, sha256`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Store {
    pub trusted: Vec<Trusted>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectOverlay {
    Absent,
    Untrusted(PathBuf),
    Trusted(PathBuf, String),
}

/// Walk up from `cwd`: first dir holding `.magic/teach/<tool>.toml`; stop after the dir with `.git`.
pub fn project_overlay(_cwd: &Path, _tool: &str, _paths: &Paths) -> Result<ProjectOverlay> {
    Ok(ProjectOverlay::Absent)
}

/// `teach trust [--revoke]`; tty only.
pub fn run(_revoke: bool, _paths: &Paths) -> Result<()> {
    bail!("todo")
}
