//! Teach paths (teach-2-eval.md 2.5). Pure: built from the env values passed in.

use std::path::{Path, PathBuf};

/// Base dirs, each already ending in `magic` (`$XDG_CONFIG_HOME/magic`, …).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub config: PathBuf,
    pub data: PathBuf,
    pub state: PathBuf,
    pub cache: PathBuf,
}

impl Paths {
    /// Unset or empty `XDG_*` = `~/.config`, `~/.local/share`, `~/.local/state`, `~/.cache`.
    pub fn from(
        _config: Option<&str>,
        _data: Option<&str>,
        _state: Option<&str>,
        _cache: Option<&str>,
        _home: &Path,
    ) -> Paths {
        todo!()
    }
}
