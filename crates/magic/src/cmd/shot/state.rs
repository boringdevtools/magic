//! `$XDG_STATE_HOME/magic/shot.json`: last editor color/tool and the last saved file.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub v: u32,
    pub color: u8,
    pub tool: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<String>,
}

impl Default for State {
    fn default() -> Self {
        State {
            v: 1,
            color: 0,
            tool: "rect".into(),
            last: None,
        }
    }
}

impl State {
    /// Unreadable or bad file = defaults; out-of-range values are clamped.
    pub fn parse(text: &str) -> State {
        let mut s: State = serde_json::from_str(text).unwrap_or_default();
        if s.color > 9 {
            s.color = 0;
        }
        if s.tool != "rect" && s.tool != "arrow" {
            s.tool = "rect".into();
        }
        s.v = 1;
        s
    }
}

pub fn path(xdg: Option<&str>, home: &Path) -> PathBuf {
    match xdg {
        Some(x) if !x.is_empty() => PathBuf::from(x),
        _ => home.join(".local/state"),
    }
    .join("magic/shot.json")
}

pub fn load(p: &Path) -> State {
    std::fs::read_to_string(p)
        .map(|t| State::parse(&t))
        .unwrap_or_default()
}

/// Atomic: unique temp file beside `p`, then rename.
pub fn save(p: &Path, s: &State) -> Result<()> {
    let dir = p.parent().context("state path has no parent")?;
    std::fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(&mut tmp, s)?;
    tmp.persist(p).with_context(|| p.display().to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a/shot.json");
        assert_eq!(load(&p), State::default());
        let s = State {
            color: 3,
            tool: "arrow".into(),
            last: Some("/x.png".into()),
            ..State::default()
        };
        save(&p, &s).unwrap();
        assert_eq!(load(&p), s);
        assert_eq!(
            std::fs::read_to_string(&p).unwrap(),
            r#"{"v":1,"color":3,"tool":"arrow","last":"/x.png"}"#
        );
    }

    #[test]
    fn bad_values_clamped() {
        let s = State::parse(r#"{"v":1,"color":12,"tool":"pen"}"#);
        assert_eq!((s.color, s.tool.as_str()), (0, "rect"));
        assert_eq!(State::parse("nope"), State::default());
    }

    #[test]
    fn location() {
        let h = Path::new("/h");
        assert_eq!(path(None, h), Path::new("/h/.local/state/magic/shot.json"));
        assert_eq!(path(Some("/s"), h), Path::new("/s/magic/shot.json"));
    }
}
