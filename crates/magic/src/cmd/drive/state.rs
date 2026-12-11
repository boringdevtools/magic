//! Drive state file `$XDG_STATE_HOME/magic/drive/<name>.json` and exit classification (D8, D10).
#![allow(dead_code)]
use std::path::Path;

use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Deserializer, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    #[serde(rename = "ok")]
    Ok,
    #[serde(rename = "held")]
    Held,
    #[serde(rename = "blocked")]
    Blocked,
    #[serde(rename = "needs resync")]
    NeedsResync,
    #[serde(rename = "error")]
    Error,
    #[serde(rename = "new")]
    New,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Ok => "ok",
            Status::Held => "held",
            Status::Blocked => "blocked",
            Status::NeedsResync => "needs resync",
            Status::Error => "error",
            Status::New => "new",
        }
    }
}

fn v1<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    let v = u32::deserialize(d)?;
    if v == 1 {
        Ok(v)
    } else {
        Err(serde::de::Error::custom(format!(
            "unsupported state version {v}"
        )))
    }
}

fn default_v() -> u32 {
    1
}

fn default_status() -> Status {
    Status::New
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    #[serde(default = "default_v", deserialize_with = "v1")]
    pub v: u32,
    #[serde(default = "default_status")]
    pub status: Status,
    #[serde(default)]
    pub last_run: u64,
    #[serde(default)]
    pub last_exit: i32,
    #[serde(default)]
    pub filters_sha256: String,
    #[serde(default)]
    pub last_mirror: u64,
    #[serde(default)]
    pub conflicts: Vec<String>,
    #[serde(default)]
    pub key_exported: bool,
}

impl Default for State {
    fn default() -> Self {
        State {
            v: 1,
            status: Status::New,
            last_run: 0,
            last_exit: 0,
            filters_sha256: String::new(),
            last_mirror: 0,
            conflicts: Vec::new(),
            key_exported: false,
        }
    }
}

/// D10: `.lst-err` / "Must run --resync" / exit 7 = blocked; "too many deletes" = held; 0 = ok.
pub fn classify(exit: i32, stderr: &str, has_lst_err: bool) -> Status {
    if has_lst_err || stderr.contains("Must run --resync") || exit == 7 {
        Status::Blocked
    } else if stderr.contains("too many deletes") {
        Status::Held
    } else if exit == 0 {
        Status::Ok
    } else {
        Status::Error
    }
}

/// True only when a non-empty stored hash differs from `new_sha`.
pub fn filters_changed(state: &State, new_sha: &str) -> bool {
    !state.filters_sha256.is_empty() && state.filters_sha256 != new_sha
}

pub fn sha256_hex(text: &str) -> String {
    crate::cmd::teach::store::sha256_hex(text.as_bytes())
}

pub fn load(path: &Path) -> Result<Option<State>> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(anyhow!(e).context(path.display().to_string())),
    };
    let st = serde_json::from_str(&text).with_context(|| path.display().to_string())?;
    Ok(Some(st))
}

pub fn save(path: &Path, state: &State) -> Result<()> {
    let mut text = serde_json::to_string_pretty(state)?;
    text.push('\n');
    crate::cmd::teach::store::write_atomic(path, text.as_bytes(), Some(0o600))
}

/// Any file in `workdir` whose name ends in `.lst-err`.
pub fn has_lst_err(workdir: &Path) -> bool {
    std::fs::read_dir(workdir)
        .map(|rd| {
            rd.flatten()
                .any(|e| e.file_name().to_string_lossy().ends_with(".lst-err"))
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_table() {
        let cases = [
            (0, "", false, Status::Ok),
            (1, "boom", false, Status::Error),
            (2, "critical error", false, Status::Error),
            (7, "", false, Status::Blocked),
            (
                2,
                "Bisync aborted. Must run --resync to recover",
                false,
                Status::Blocked,
            ),
            (1, "", true, Status::Blocked),
            (0, "", true, Status::Blocked),
            (6, "Error: too many deletes: 60%", false, Status::Held),
            (7, "too many deletes", false, Status::Blocked),
        ];
        for (exit, err, lst, want) in cases {
            assert_eq!(classify(exit, err, lst), want, "{exit} {err:?} {lst}");
        }
    }

    #[test]
    fn serde_names_and_round_trip() {
        for (s, n) in [
            (Status::Ok, "ok"),
            (Status::Held, "held"),
            (Status::Blocked, "blocked"),
            (Status::NeedsResync, "needs resync"),
            (Status::Error, "error"),
            (Status::New, "new"),
        ] {
            assert_eq!(s.as_str(), n);
            assert_eq!(serde_json::to_string(&s).unwrap(), format!("\"{n}\""));
        }
        let st = State {
            status: Status::NeedsResync,
            last_run: 5,
            last_exit: 7,
            filters_sha256: "ab".into(),
            last_mirror: 9,
            conflicts: vec!["a".into()],
            key_exported: true,
            ..State::default()
        };
        let back: State = serde_json::from_str(&serde_json::to_string(&st).unwrap()).unwrap();
        assert_eq!(back, st);
    }

    #[test]
    fn defaults_and_unknown_version() {
        let st: State = serde_json::from_str("{}").unwrap();
        assert_eq!(st, State::default());
        assert!(serde_json::from_str::<State>(r#"{"v":2}"#).is_err());
        assert!(serde_json::from_str::<State>(r#"{"v":1,"status":"ok"}"#).is_ok());
    }

    #[test]
    fn filters_changed_table() {
        let mut st = State::default();
        assert!(!filters_changed(&st, "x"));
        st.filters_sha256 = "x".into();
        assert!(!filters_changed(&st, "x"));
        assert!(filters_changed(&st, "y"));
        assert_eq!(sha256_hex("abc").len(), 64);
    }

    #[test]
    fn io_round_trip_and_lst_err() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("sub/a.json");
        assert!(load(&p).unwrap().is_none());
        let st = State {
            status: Status::Ok,
            ..State::default()
        };
        save(&p, &st).unwrap();
        assert_eq!(load(&p).unwrap(), Some(st));
        std::fs::write(&p, "{bad").unwrap();
        assert!(load(&p).is_err());
        let wd = dir.path().join("wd");
        assert!(!has_lst_err(&wd));
        std::fs::create_dir(&wd).unwrap();
        std::fs::write(wd.join("x.lst"), "").unwrap();
        assert!(!has_lst_err(&wd));
        std::fs::write(wd.join("x..path1.lst-err"), "").unwrap();
        assert!(has_lst_err(&wd));
    }
}
