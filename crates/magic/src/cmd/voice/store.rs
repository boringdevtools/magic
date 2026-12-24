//! The voices on disk, `<data>/voices/<name>/<en|de>/{sample.wav,voice.json,embedding.json}`,
//! and the default voice in `voice.toml`.

use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use tempfile::TempDir;

use super::config::{self, Config};
use super::text::Lang;
use crate::cmd::teach::store::write_atomic;

pub const LANGS: [Lang; 2] = [Lang::En, Lang::De];

/// `en` or `de`: the directory name and the `--lang` value.
pub fn code(lang: Lang) -> &'static str {
    match lang {
        Lang::En => "en",
        Lang::De => "de",
    }
}

#[derive(Debug, Clone)]
pub struct Paths {
    /// `voice.toml`.
    pub config: PathBuf,
    /// Voices, environment and model.
    pub data: PathBuf,
    /// Chunk cache and takes.
    pub cache: PathBuf,
}

impl Paths {
    pub fn from_env() -> Result<Paths> {
        let home = PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?);
        let var = |k: &str| std::env::var(k).ok();
        Ok(Paths {
            config: config::path(var("XDG_CONFIG_HOME").as_deref(), &home),
            data: config::data_dir(var("XDG_DATA_HOME").as_deref(), &home),
            cache: config::cache_dir(var("XDG_CACHE_HOME").as_deref(), &home),
        })
    }

    pub fn voices(&self) -> PathBuf {
        self.data.join("voices")
    }
}

/// The config, with one stderr line per problem.
pub fn load_config(paths: &Paths) -> Config {
    let Ok(text) = fs::read_to_string(&paths.config) else {
        return Config::default();
    };
    let (config, bad) = config::parse(&text);
    for line in bad {
        eprintln!("voice: {line}");
    }
    config
}

#[derive(Debug, Clone)]
pub struct Sample {
    pub lang: Lang,
    /// Holds `sample.wav`, `voice.json` and, once the worker ran, `embedding.json`.
    pub dir: PathBuf,
    pub seconds: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct Voice {
    pub name: String,
    /// Never empty; English first.
    pub samples: Vec<Sample>,
}

impl Voice {
    pub fn sample(&self, lang: Lang) -> Option<&Sample> {
        self.samples.iter().find(|s| s.lang == lang)
    }
}

/// `None` for an invalid name or a voice without any sample.
pub fn find(paths: &Paths, name: &str) -> Option<Voice> {
    if !config::is_voice_name(name) {
        return None;
    }
    let samples: Vec<Sample> = LANGS
        .into_iter()
        .filter_map(|lang| {
            let dir = paths.voices().join(name).join(code(lang));
            dir.join("sample.wav").is_file().then(|| {
                let meta = fs::read(dir.join("voice.json")).ok();
                let seconds = meta
                    .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
                    .and_then(|v| v["seconds"].as_f64());
                Sample { lang, dir, seconds }
            })
        })
        .collect();
    (!samples.is_empty()).then(|| Voice {
        name: name.into(),
        samples,
    })
}

/// All voices by name.
pub fn list(paths: &Paths) -> Result<Vec<Voice>> {
    let dir = paths.voices();
    let entries = match fs::read_dir(&dir) {
        Ok(e) => e,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).context(dir.display().to_string()),
    };
    let mut voices = Vec::new();
    for entry in entries {
        if let Some(v) = entry?.file_name().to_str().and_then(|n| find(paths, n)) {
            voices.push(v);
        }
    }
    voices.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(voices)
}

/// Create `dir` (and missing parents) 0700.
pub fn private_dir(dir: &Path) -> Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .and_then(|()| fs::set_permissions(dir, fs::Permissions::from_mode(0o700)))
        .with_context(|| dir.display().to_string())
}

/// Move the finished sample directory `new` into place. Without `force` an existing sample makes
/// the rename fail; with it the old directory (and its embedding) goes away with `work`, which
/// is only kept when the old sample could not be put back.
pub fn commit(
    paths: &Paths,
    name: &str,
    lang: Lang,
    new: &Path,
    work: TempDir,
    force: bool,
) -> Result<()> {
    let voice = paths.voices().join(name);
    let target = voice.join(code(lang));
    private_dir(&paths.voices())?;
    private_dir(&voice)?;
    let trash = work.path().join("old");
    let replaced = force && target.exists();
    if replaced {
        fs::rename(&target, &trash).context("move the old sample away")?;
    }
    if let Err(e) = fs::rename(new, &target) {
        if replaced && let Err(back) = fs::rename(&trash, &target) {
            let kept = work.keep().join("old");
            return Err(e).with_context(|| {
                format!(
                    "{}: not replaced, and the old sample could not be put back ({back}); \
                     it is in {}",
                    target.display(),
                    kept.display()
                )
            });
        }
        // Only removes an empty directory.
        let _ = fs::remove_dir(&voice);
        return Err(e).with_context(|| target.display().to_string());
    }
    Ok(())
}

/// `text` with the top-level `voice` set to `name` and every other line kept. `None` when that
/// cannot be done without damaging what the user wrote.
fn with_voice(text: &str, name: &str) -> Option<String> {
    let mut want: toml::Table = text.parse().ok()?;
    let old = want.insert("voice".into(), name.into());
    if old.is_some_and(|v| {
        !v.as_str()
            .is_some_and(|s| s.is_empty() || config::is_voice_name(s))
    }) {
        return None;
    }
    let mut lines: Vec<String> = text.split_inclusive('\n').map(String::from).collect();
    let at = lines
        .iter()
        .take_while(|l| !l.trim_start().starts_with('['))
        .position(|l| {
            l.trim_start()
                .strip_prefix("voice")
                .is_some_and(|r| r.trim_start().starts_with('='))
        });
    match at {
        Some(i) => lines[i] = replace_string(&lines[i], name)?,
        None => {
            let end = if text.contains("\r\n") { "\r\n" } else { "\n" };
            lines.insert(0, format!("voice = \"{name}\"{end}"));
        }
    }
    let new = lines.concat();
    (new.parse::<toml::Table>().ok()? == want).then_some(new)
}

/// `line` (`key = "old" # comment`) with only the string replaced.
fn replace_string(line: &str, new: &str) -> Option<String> {
    let start = line.find(['"', '\''])?;
    let quote = line[start..].chars().next()?;
    let end = start + 1 + line[start + 1..].find(quote)? + 1;
    Some(format!("{}\"{new}\"{}", &line[..start], &line[end..]))
}

/// Write the default voice (empty = none) into `voice.toml`.
pub fn set_default(paths: &Paths, name: &str) -> Result<()> {
    // Write through a symlink (dotfiles) instead of replacing it.
    let path = fs::canonicalize(&paths.config).unwrap_or_else(|_| paths.config.clone());
    let text = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).context(path.display().to_string()),
    };
    let new = with_voice(&text, name)
        .with_context(|| format!("{}: set voice = \"{name}\" by hand", path.display()))?;
    write_atomic(&path, new.as_bytes(), Some(0o600))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_voice_keeps_other_lines() {
        assert_eq!(with_voice("", "me").unwrap(), "voice = \"me\"\n");
        assert_eq!(
            with_voice("# c\nlufs = -18\n", "me").unwrap(),
            "voice = \"me\"\n# c\nlufs = -18\n"
        );
        assert_eq!(
            with_voice("a = 1\n  voice=\"old\"\n[t]\nvoice = 1\n", "me").unwrap(),
            "a = 1\n  voice=\"me\"\n[t]\nvoice = 1\n"
        );
    }

    #[test]
    fn default_voice_keeps_the_rest_of_the_line() {
        assert_eq!(
            with_voice("voice = '' # pick #1\r\nlufs = -18\r\n", "me").unwrap(),
            "voice = \"me\" # pick #1\r\nlufs = -18\r\n"
        );
        assert_eq!(
            with_voice("lufs = -18\r\n", "me").unwrap(),
            "voice = \"me\"\r\nlufs = -18\r\n"
        );
    }

    #[test]
    fn failed_commit_keeps_the_old_sample() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Paths {
            config: tmp.path().join("voice.toml"),
            data: tmp.path().join("data"),
            cache: tmp.path().join("cache"),
        };
        let old = paths.voices().join("me/en");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("sample.wav"), "good").unwrap();
        let work = tempfile::tempdir_in(tmp.path()).unwrap();
        let new = work.path().join("new");
        assert!(commit(&paths, "me", Lang::En, &new, work, true).is_err());
        assert_eq!(fs::read_to_string(old.join("sample.wav")).unwrap(), "good");
    }

    #[test]
    fn default_voice_never_clobbers() {
        for text in [
            "= broken",
            "voice = 5",
            "voice = \"../x\"",
            "\"voice\" = \"\"",
            "a = \"\"\"\nvoice = 1\n\"\"\"\n",
        ] {
            assert_eq!(with_voice(text, "me"), None, "{text:?}");
        }
    }
}
