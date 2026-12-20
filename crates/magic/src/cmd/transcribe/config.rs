//! `$XDG_CONFIG_HOME/magic/transcribe.toml`: every key optional; an unknown key or a bad value is
//! one problem line and the default is used for it.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecorderPref {
    Auto,
    Parecord,
    PwRecord,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub whisper_dir: String,
    /// Relative to `whisper_dir` unless absolute or `~/`.
    pub model: String,
    pub recorder: RecorderPref,
    pub language: Option<String>,
    pub threads: Option<u32>,
    pub type_text: bool,
    pub copy: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            whisper_dir: "~/hyprwhspr/whisper.cpp".into(),
            model: "models/ggml-base.en.bin".into(),
            recorder: RecorderPref::Auto,
            language: None,
            threads: None,
            type_text: true,
            copy: true,
        }
    }
}

/// Parse `text`; returns the config and one line per problem (`transcribe.toml: <key>: …`).
pub fn parse(text: &str) -> (Config, Vec<String>) {
    let mut c = Config::default();
    let mut bad = Vec::new();
    let table: toml::Table = match text.parse() {
        Ok(t) => t,
        Err(e) => {
            let first = e.to_string().lines().next().unwrap_or("").to_string();
            return (c, vec![format!("transcribe.toml: {first}")]);
        }
    };
    for (k, v) in &table {
        let mut problem =
            |what: &str| bad.push(format!("transcribe.toml: {k}: {what}, using the default"));
        match k.as_str() {
            "whisper_dir" => match v.as_str().filter(|s| !s.trim().is_empty()) {
                Some(s) => c.whisper_dir = s.into(),
                None => problem("expected a non-empty string"),
            },
            "model" => match v.as_str().filter(|s| !s.trim().is_empty()) {
                Some(s) => c.model = s.into(),
                None => problem("expected a non-empty string"),
            },
            "recorder" => match v.as_str() {
                Some("auto") => c.recorder = RecorderPref::Auto,
                Some("parecord") => c.recorder = RecorderPref::Parecord,
                Some("pw-record") => c.recorder = RecorderPref::PwRecord,
                _ => problem("expected auto, parecord or pw-record"),
            },
            "language" => match v.as_str() {
                Some(s)
                    if !s.is_empty()
                        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') =>
                {
                    c.language = Some(s.into())
                }
                _ => problem("expected a language code like \"en\" or \"auto\""),
            },
            "threads" => match v.as_integer().filter(|n| (1..=256).contains(n)) {
                Some(n) => c.threads = Some(n as u32),
                None => problem("expected a number 1-256"),
            },
            "type" => match v.as_bool() {
                Some(b) => c.type_text = b,
                None => problem("expected true or false"),
            },
            "copy" => match v.as_bool() {
                Some(b) => c.copy = b,
                None => problem("expected true or false"),
            },
            _ => bad.push(format!("transcribe.toml: unknown key {k:?}")),
        }
    }
    (c, bad)
}

pub fn path(xdg: Option<&str>, home: &Path) -> PathBuf {
    match xdg {
        Some(x) if !x.is_empty() => PathBuf::from(x),
        _ => home.join(".config"),
    }
    .join("magic/transcribe.toml")
}

/// Resolved file locations.
#[derive(Debug, Clone, PartialEq)]
pub struct Paths {
    pub whisper_cli: PathBuf,
    pub model: PathBuf,
}

pub fn resolve(c: &Config, home: &str) -> Paths {
    let dir = PathBuf::from(crate::cmd::common::expand_home(&c.whisper_dir, home));
    let expanded = crate::cmd::common::expand_home(&c.model, home);
    let model = if Path::new(&expanded).is_absolute() {
        PathBuf::from(expanded)
    } else {
        dir.join(expanded)
    };
    Paths {
        whisper_cli: dir.join("build/bin/whisper-cli"),
        model,
    }
}

pub const TEMPLATE: &str = r##"# magic transcribe config. Everything is optional; shown values are the defaults.

# The whisper.cpp checkout (whisper-cli is expected in build/bin/).
whisper_dir = "~/hyprwhspr/whisper.cpp"

# Model file; relative paths are inside whisper_dir.
model = "models/ggml-base.en.bin"

# Recorder: auto (parecord, else pw-record), parecord or pw-record.
recorder = "auto"

# Spoken language passed as `-l` (default: whisper's own, "en" for .en models).
# language = "en"

# CPU threads passed as `-t` (default: whisper's own).
# threads = 4

# Type the text into the focused window (wtype) and copy it (wl-copy).
type = true
copy = true
"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_template_agree() {
        let (c, bad) = parse(TEMPLATE);
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(c, Config::default());
    }

    #[test]
    fn values() {
        let (c, bad) = parse(
            "whisper_dir=\"/w\"\nmodel=\"/m.bin\"\nrecorder=\"pw-record\"\nlanguage=\"de\"\nthreads=4\ntype=false\ncopy=false",
        );
        assert!(bad.is_empty());
        assert_eq!(c.recorder, RecorderPref::PwRecord);
        assert_eq!(c.language.as_deref(), Some("de"));
        assert_eq!(c.threads, Some(4));
        assert!(!c.type_text && !c.copy);
    }

    #[test]
    fn bad_values_keep_defaults_one_line_each() {
        let (c, bad) = parse("recorder=\"x\"\nthreads=0\ntype=\"yes\"\nnope=1\nlanguage=\"a b\"");
        assert_eq!(c, Config::default());
        assert_eq!(bad.len(), 5, "{bad:?}");
        assert!(bad.iter().any(|b| b.contains("unknown key")));
        let (c, bad) = parse("= broken");
        assert_eq!(c, Config::default());
        assert_eq!(bad.len(), 1);
    }

    #[test]
    fn resolve_paths() {
        let p = resolve(&Config::default(), "/h");
        assert_eq!(
            p.whisper_cli,
            Path::new("/h/hyprwhspr/whisper.cpp/build/bin/whisper-cli")
        );
        assert_eq!(
            p.model,
            Path::new("/h/hyprwhspr/whisper.cpp/models/ggml-base.en.bin")
        );
        let c = Config {
            model: "~/m.bin".into(),
            ..Config::default()
        };
        assert_eq!(resolve(&c, "/h").model, Path::new("/h/m.bin"));
        let c = Config {
            model: "/x/m.bin".into(),
            ..Config::default()
        };
        assert_eq!(resolve(&c, "/h").model, Path::new("/x/m.bin"));
    }

    #[test]
    fn config_path() {
        assert_eq!(
            path(Some("/x"), Path::new("/h")),
            Path::new("/x/magic/transcribe.toml")
        );
        assert_eq!(
            path(None, Path::new("/h")),
            Path::new("/h/.config/magic/transcribe.toml")
        );
    }
}
