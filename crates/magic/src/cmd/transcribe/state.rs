//! Pure parts: transcript cleanup, recorder choice, state file, status JSON.

use super::config::RecorderPref;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Drop whisper's WARNING/bracket lines, squeeze whitespace, trim.
pub fn clean_transcript(raw: &str) -> String {
    raw.lines()
        .filter(|l| !l.contains("WARNING") && !l.contains('['))
        .flat_map(str::split_whitespace)
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recorder {
    Parecord,
    PwRecord,
}

impl Recorder {
    pub fn bin(self) -> &'static str {
        match self {
            Recorder::Parecord => "parecord",
            Recorder::PwRecord => "pw-record",
        }
    }

    /// Whisper wants 16 kHz.
    pub fn args(self, wav: &Path) -> Vec<String> {
        self.args_at(16_000, wav)
    }

    /// Record mono s16 at `rate` Hz into `wav`.
    pub fn args_at(self, rate: u32, wav: &Path) -> Vec<String> {
        let rate = rate.to_string();
        let mut args: Vec<String> = match self {
            Recorder::Parecord => vec![
                "--channels=1".into(),
                format!("--rate={rate}"),
                "--format=s16le".into(),
            ],
            Recorder::PwRecord => ["--rate", &rate, "--channels", "1", "--format", "s16"]
                .map(String::from)
                .to_vec(),
        };
        args.push(wav.display().to_string());
        args
    }
}

pub fn choose_recorder(
    pref: RecorderPref,
    have: &dyn Fn(&str) -> bool,
) -> Result<Recorder, String> {
    match pref {
        RecorderPref::Parecord if have("parecord") => Ok(Recorder::Parecord),
        RecorderPref::PwRecord if have("pw-record") => Ok(Recorder::PwRecord),
        RecorderPref::Parecord => Err("parecord not found".into()),
        RecorderPref::PwRecord => Err("pw-record not found".into()),
        RecorderPref::Auto if have("parecord") => Ok(Recorder::Parecord),
        RecorderPref::Auto if have("pw-record") => Ok(Recorder::PwRecord),
        RecorderPref::Auto => Err("no recorder found (parecord or pw-record)".into()),
    }
}

/// First problem that stops a recording from working, if any.
pub fn problem(
    recorder: &Result<Recorder, String>,
    cli_ok: bool,
    cli: &Path,
    model_ok: bool,
    model: &Path,
) -> Option<String> {
    if !cli_ok {
        return Some(format!("whisper-cli not found at {}", cli.display()));
    }
    if !model_ok {
        return Some(format!("model not found at {}", model.display()));
    }
    recorder.as_ref().err().cloned()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Recording,
    Transcribing,
}

impl Phase {
    pub fn name(self) -> &'static str {
        match self {
            Phase::Idle => "idle",
            Phase::Recording => "recording",
            Phase::Transcribing => "transcribing",
        }
    }
}

/// `state.json`: written at start (recording) and during stop's whisper run (transcribing).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StateFile {
    pub state: String,
    pub since: Option<u64>,
    /// Owner of a `transcribing` state (the `stop` process).
    #[serde(default)]
    pub pid: Option<u32>,
}

impl StateFile {
    pub fn parse(text: &str) -> Option<StateFile> {
        serde_json::from_str(text).ok()
    }
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

/// Effective phase: a dead recorder or dead transcriber is idle.
pub fn derive(
    recorder_alive: bool,
    st: Option<&StateFile>,
    owner_alive: &dyn Fn(u32) -> bool,
) -> (Phase, Option<u64>) {
    let since = st.and_then(|s| s.since);
    if recorder_alive {
        return (Phase::Recording, since);
    }
    match st {
        Some(s) if s.state == "transcribing" && s.pid.is_some_and(owner_alive) => {
            (Phase::Transcribing, since)
        }
        _ => (Phase::Idle, None),
    }
}

pub fn status_json(
    phase: Phase,
    since: Option<u64>,
    model: &Path,
    problem: Option<&str>,
) -> String {
    serde_json::json!({
        "state": phase.name(),
        "since": since,
        "model": model.display().to_string(),
        "ready": problem.is_none(),
        "problem": problem,
    })
    .to_string()
}

pub fn stop_json(text: &str, typed: bool, copied: bool) -> String {
    serde_json::json!({"text": text, "typed": typed, "copied": copied}).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleaning() {
        let raw = "whisper_init WARNING: x\n[BLANK_AUDIO]\n  hello   world \n\n again\t!\n";
        assert_eq!(clean_transcript(raw), "hello world again !");
        assert_eq!(clean_transcript("[BLANK_AUDIO]\nWARNING\n \n"), "");
        assert_eq!(clean_transcript(""), "");
    }

    #[test]
    fn recorder_choice() {
        let both = |b: &str| b == "parecord" || b == "pw-record";
        let pw = |b: &str| b == "pw-record";
        let none = |_: &str| false;
        assert_eq!(
            choose_recorder(RecorderPref::Auto, &both),
            Ok(Recorder::Parecord)
        );
        assert_eq!(
            choose_recorder(RecorderPref::Auto, &pw),
            Ok(Recorder::PwRecord)
        );
        assert!(choose_recorder(RecorderPref::Auto, &none).is_err());
        assert!(choose_recorder(RecorderPref::Parecord, &pw).is_err());
        assert_eq!(
            choose_recorder(RecorderPref::PwRecord, &both),
            Ok(Recorder::PwRecord)
        );
    }

    #[test]
    fn recorder_argv() {
        let w = Path::new("/r/a.wav");
        assert_eq!(
            Recorder::Parecord.args(w),
            ["--channels=1", "--rate=16000", "--format=s16le", "/r/a.wav"]
        );
        assert_eq!(
            Recorder::PwRecord.args(w),
            [
                "--rate",
                "16000",
                "--channels",
                "1",
                "--format",
                "s16",
                "/r/a.wav"
            ]
        );
    }

    #[test]
    fn phases() {
        let alive = |_: u32| true;
        let dead = |_: u32| false;
        let rec = StateFile {
            state: "recording".into(),
            since: Some(5),
            pid: None,
        };
        let tr = StateFile {
            state: "transcribing".into(),
            since: Some(6),
            pid: Some(9),
        };
        assert_eq!(derive(true, Some(&rec), &dead), (Phase::Recording, Some(5)));
        assert_eq!(derive(false, Some(&rec), &alive), (Phase::Idle, None));
        assert_eq!(
            derive(false, Some(&tr), &alive),
            (Phase::Transcribing, Some(6))
        );
        assert_eq!(derive(false, Some(&tr), &dead), (Phase::Idle, None));
        assert_eq!(derive(false, None, &alive), (Phase::Idle, None));
    }

    #[test]
    fn state_file_roundtrip() {
        let s = StateFile {
            state: "recording".into(),
            since: Some(1),
            pid: None,
        };
        assert_eq!(StateFile::parse(&s.to_json()), Some(s));
        assert_eq!(StateFile::parse("junk"), None);
    }

    #[test]
    fn status_lines() {
        let v: serde_json::Value = serde_json::from_str(&status_json(
            Phase::Idle,
            None,
            Path::new("/m"),
            Some("bad"),
        ))
        .unwrap();
        assert_eq!(v["state"], "idle");
        assert!(v["since"].is_null());
        assert_eq!(v["model"], "/m");
        assert_eq!(v["ready"], false);
        assert_eq!(v["problem"], "bad");
        let v: serde_json::Value = serde_json::from_str(&status_json(
            Phase::Recording,
            Some(7),
            Path::new("/m"),
            None,
        ))
        .unwrap();
        assert_eq!(
            (v["since"].as_u64(), v["ready"].as_bool()),
            (Some(7), Some(true))
        );
        assert!(v["problem"].is_null());
        let v: serde_json::Value = serde_json::from_str(&stop_json("hi", true, false)).unwrap();
        assert_eq!(v["text"], "hi");
        assert_eq!(v["typed"], true);
        assert_eq!(v["copied"], false);
    }

    #[test]
    fn problems() {
        let r = Ok(Recorder::Parecord);
        let p = Path::new("/x");
        assert_eq!(problem(&r, true, p, true, p), None);
        assert!(
            problem(&r, false, p, true, p)
                .unwrap()
                .contains("whisper-cli")
        );
        assert!(problem(&r, true, p, false, p).unwrap().contains("model"));
        assert!(problem(&Err("no recorder".into()), true, p, true, p).is_some());
    }
}
