//! `$XDG_CONFIG_HOME/magic/voice.toml`: every key optional; an unknown key or a bad value is
//! one problem line and the default is used for it. Also the voice data and cache directories.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecorderPref {
    Auto,
    Parecord,
    PwRecord,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// Default voice; empty = none chosen.
    pub voice: String,
    pub lufs: f64,
    pub guidance: f64,
    /// Seconds of silence after a sentence chunk.
    pub pause: f64,
    pub paragraph_pause: f64,
    /// `None` = the machine's.
    pub threads: Option<u32>,
    pub recorder: RecorderPref,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            voice: String::new(),
            lufs: -16.0,
            guidance: 3.0,
            pause: 0.3,
            paragraph_pause: 0.7,
            threads: None,
            recorder: RecorderPref::Auto,
        }
    }
}

/// Parse `text`; returns the config and one line per problem (`voice.toml: <key>: …`).
pub fn parse(text: &str) -> (Config, Vec<String>) {
    let mut c = Config::default();
    let mut bad = Vec::new();
    let table: toml::Table = match text.parse() {
        Ok(t) => t,
        Err(e) => {
            let first = e.to_string().lines().next().unwrap_or("").to_string();
            return (c, vec![format!("voice.toml: {first}")]);
        }
    };
    for (k, v) in &table {
        let mut problem =
            |what: &str| bad.push(format!("voice.toml: {k}: {what}, using the default"));
        let number = |min: f64, max: f64| {
            v.as_float()
                .or_else(|| v.as_integer().map(|n| n as f64))
                .filter(|n| (min..=max).contains(n))
        };
        match k.as_str() {
            "voice" => match v.as_str().filter(|s| s.is_empty() || is_voice_name(s)) {
                Some(s) => c.voice = s.into(),
                None => problem("expected a voice name ([a-z0-9_-], up to 32)"),
            },
            "lufs" => match number(-30.0, -9.0) {
                Some(n) => c.lufs = n,
                None => problem("expected a number -30 to -9"),
            },
            "guidance" => match number(1.0, 4.0) {
                Some(n) => c.guidance = n,
                None => problem("expected a number 1 to 4"),
            },
            "pause" => match number(0.0, 5.0) {
                Some(n) => c.pause = n,
                None => problem("expected seconds 0 to 5"),
            },
            "paragraph_pause" => match number(0.0, 5.0) {
                Some(n) => c.paragraph_pause = n,
                None => problem("expected seconds 0 to 5"),
            },
            "threads" => match v.as_integer().filter(|n| (1..=256).contains(n)) {
                Some(n) => c.threads = Some(n as u32),
                None => problem("expected a number 1-256"),
            },
            "recorder" => match v.as_str() {
                Some("auto") => c.recorder = RecorderPref::Auto,
                Some("parecord") => c.recorder = RecorderPref::Parecord,
                Some("pw-record") => c.recorder = RecorderPref::PwRecord,
                _ => problem("expected auto, parecord or pw-record"),
            },
            _ => bad.push(format!("voice.toml: unknown key {k:?}")),
        }
    }
    (c, bad)
}

/// `[a-z0-9_-]{1,32}`.
pub fn is_voice_name(s: &str) -> bool {
    (1..=32).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

fn base(xdg: Option<&str>, home: &Path, fallback: &str) -> PathBuf {
    match xdg {
        Some(x) if !x.is_empty() => PathBuf::from(x),
        _ => home.join(fallback),
    }
}

/// The config file; `xdg` is `$XDG_CONFIG_HOME`.
pub fn path(xdg: Option<&str>, home: &Path) -> PathBuf {
    base(xdg, home, ".config").join("magic/voice.toml")
}

/// Voices, environment and model; `xdg` is `$XDG_DATA_HOME`.
pub fn data_dir(xdg: Option<&str>, home: &Path) -> PathBuf {
    base(xdg, home, ".local/share").join("magic/voice")
}

/// Chunk cache and takes; `xdg` is `$XDG_CACHE_HOME`.
pub fn cache_dir(xdg: Option<&str>, home: &Path) -> PathBuf {
    base(xdg, home, ".cache").join("magic/voice")
}

pub const TEMPLATE: &str = r##"# magic voice config. Everything is optional; shown values are the defaults.

# Default voice (a name from `magic voice list`).
voice = ""

# Loudness of the finished file in LUFS (-30 to -9).
lufs = -16.0

# How closely to follow the voice sample (1 to 4).
guidance = 3.0

# Silence between sentences and between paragraphs in seconds (0 to 5).
pause = 0.3
paragraph_pause = 0.7

# CPU threads (default: the machine's).
# threads = 4

# Recorder: auto (parecord, else pw-record), parecord or pw-record.
recorder = "auto"
"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_template_agree() {
        let (c, bad) = parse(TEMPLATE);
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(c, Config::default());
        assert_eq!(c.guidance, 3.0);
    }

    #[test]
    fn values() {
        let (c, bad) = parse(
            "voice=\"me_1\"\nlufs=-20\nguidance=2.5\npause=0\nparagraph_pause=1.5\nthreads=4\nrecorder=\"pw-record\"",
        );
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(
            c,
            Config {
                voice: "me_1".into(),
                lufs: -20.0,
                guidance: 2.5,
                pause: 0.0,
                paragraph_pause: 1.5,
                threads: Some(4),
                recorder: RecorderPref::PwRecord,
            }
        );
    }

    #[test]
    fn bad_config_values_keep_defaults() {
        let (c, bad) = parse(
            "voice=\"../x\"\nlufs=-31\nguidance=nan\npause=-1\nparagraph_pause=\"1\"\nthreads=0\nrecorder=\"x\"\nnope=1",
        );
        assert_eq!(c, Config::default());
        assert_eq!(bad.len(), 8, "{bad:?}");
        assert!(bad.iter().all(|b| b.starts_with("voice.toml: ")));
        assert!(bad.iter().any(|b| b == "voice.toml: unknown key \"nope\""));
        let (c, bad) = parse("= broken");
        assert_eq!(c, Config::default());
        assert_eq!(bad.len(), 1);
    }

    #[test]
    fn locations() {
        let h = Path::new("/h");
        assert_eq!(path(None, h), Path::new("/h/.config/magic/voice.toml"));
        assert_eq!(path(Some("/x"), h), Path::new("/x/magic/voice.toml"));
        assert_eq!(data_dir(None, h), Path::new("/h/.local/share/magic/voice"));
        assert_eq!(cache_dir(Some(""), h), Path::new("/h/.cache/magic/voice"));
    }
}
