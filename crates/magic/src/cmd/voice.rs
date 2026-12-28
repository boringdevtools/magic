//! `magic voice` (`vo`): speech in your own voice. See `docs/plans/voice-plan.md`.

pub mod audio;
pub mod cache;
pub mod config;
pub mod record;
mod say;
pub mod setup;
pub mod store;
pub mod text;
pub mod worker;

use std::fmt;
use std::fs;
use std::io::{IsTerminal, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};

use crate::cmd::common::have;
use crate::cmd::transcribe::state::choose_recorder;
use audio::{Reject, Warning};
use config::{Config, RecorderPref};
use store::{Paths, code};
use text::Lang;

/// Sample rate of the voice samples.
const RATE: u32 = 44_100;
const MAX_SECONDS: u32 = 60;
const PERMISSION: &str = "Only add your own voice, or a voice you have permission to use.";
const ADVICE: &str = "\
Record about 30 s in the tone you want in the video. Quiet room, microphone 15-20 cm away
(light echo is less harmful than noise). Keep peaks below full scale: clipping is the worst
fault. One voice only, no music. Record one sample in English and one in German.";
/// Read aloud while recording; about 35 s each.
const TEXT_EN: &str = "\
Good morning, and welcome. Today I want to show you something I have been working on for a
while. Have you ever tried to record the same sentence five times, only to like the first take
best? I certainly have. In 2024, our small team spent about 37 hours on narration alone. That
is almost a full working week! So we asked a simple question: could a computer do the boring
part, while the voice still sounds like a real person? Let us find out together, one step at a
time.";
const TEXT_DE: &str = "\
Guten Morgen und herzlich willkommen. Heute möchte ich Ihnen etwas zeigen, an dem ich schon
eine ganze Weile arbeite. Haben Sie schon einmal denselben Satz fünfmal aufgenommen und am
Ende doch die erste Aufnahme gewählt? Mir ist das oft passiert. Im Jahr 2024 hat unser kleines
Team rund 37 Stunden nur für die Vertonung gebraucht. Das ist fast eine ganze Arbeitswoche!
Also haben wir uns gefragt: Kann ein Computer den mühsamen Teil übernehmen, während die Stimme
trotzdem wie ein echter Mensch klingt? Finden wir es gemeinsam heraus, Schritt für Schritt.";

/// An error with its own exit code (others are 1).
#[derive(Debug)]
struct Fail(i32, String);

impl fmt::Display for Fail {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.1)
    }
}

impl std::error::Error for Fail {}

const USAGE: i32 = 2;
const NO_VOICE: i32 = 3;
const REJECTED: i32 = 4;

#[derive(Parser)]
#[command(
    name = "magic voice",
    about = "Speech in your own voice (alias: vo)",
    after_help = "Config: $XDG_CONFIG_HOME/magic/voice.toml (`magic voice config --init`).\nExit: 0 ok, 1 error, 2 usage, 3 not set up or no such voice, 4 sample rejected."
)]
struct Cli {
    #[command(subcommand)]
    cmd: Sub,
}

#[derive(Subcommand)]
enum Sub {
    /// Install the Python environment and the model (needs uv)
    Setup {
        /// Install again even when up to date
        #[arg(long)]
        force: bool,
        /// Do not ask for confirmation
        #[arg(short, long)]
        yes: bool,
    },
    /// Record a voice sample, or import one from an audio file
    Add {
        /// [a-z0-9_-], up to 32
        #[arg(value_parser = parse_name)]
        name: String,
        /// Audio file to import (default: record from the microphone)
        audio: Option<PathBuf>,
        /// Language of the sample: en or de
        #[arg(long, value_parser = parse_lang)]
        lang: Lang,
        /// Replace the sample of this language; keep a rejected first sample
        #[arg(long)]
        force: bool,
        /// Do not ask for confirmation
        #[arg(short, long)]
        yes: bool,
    },
    /// Voices, their languages and the default
    List {
        #[arg(long)]
        json: bool,
    },
    /// Remove a voice, or one language of it
    Rm {
        #[arg(value_parser = parse_name)]
        name: String,
        #[arg(long, value_parser = parse_lang)]
        lang: Option<Lang>,
        /// Do not ask for confirmation
        #[arg(short, long)]
        yes: bool,
    },
    /// Speak a text into a WAV file
    Say(say::Args),
    /// Show the effective config; --init writes a commented one
    Config {
        #[arg(long)]
        init: bool,
    },
}

fn parse_name(s: &str) -> Result<String, String> {
    if config::is_voice_name(s) {
        Ok(s.into())
    } else {
        Err("a voice name is 1 to 32 of [a-z0-9_-]".into())
    }
}

fn parse_lang(s: &str) -> Result<Lang, String> {
    store::LANGS
        .into_iter()
        .find(|&l| code(l) == s)
        .ok_or_else(|| "expected en or de".into())
}

pub fn run(args: Vec<String>) -> Result<()> {
    let cli = match Cli::try_parse_from(std::iter::once("voice".to_string()).chain(args)) {
        Ok(c) => c,
        Err(err) => {
            use clap::error::ErrorKind::{DisplayHelp, DisplayVersion};
            let ok = matches!(err.kind(), DisplayHelp | DisplayVersion);
            err.print()?;
            if ok {
                return Ok(());
            }
            std::process::exit(USAGE);
        }
    };
    let paths = Paths::from_env()?;
    let done = match cli.cmd {
        Sub::Setup { force, yes } => setup::run(&paths, force, yes),
        Sub::Add {
            name,
            audio,
            lang,
            force,
            yes,
        } => add(&paths, &name, audio.as_deref(), lang, force, yes),
        Sub::List { json } => list(&paths, json),
        Sub::Rm { name, lang, yes } => rm(&paths, &name, lang, yes),
        Sub::Say(args) => say::run(&paths, args),
        Sub::Config { init } => show_config(&paths, init),
    };
    if let Err(e) = &done
        && let Some(Fail(status, msg)) = e.downcast_ref()
    {
        eprintln!("voice: {msg}");
        std::process::exit(*status);
    }
    done
}

fn confirm(question: &str, yes: bool) -> Result<()> {
    if yes {
        return Ok(());
    }
    if !std::io::stdin().is_terminal() {
        bail!(Fail(USAGE, "no terminal to ask on: pass --yes".into()));
    }
    eprint!("{question} [y/N] ");
    std::io::stderr().flush()?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
        bail!("not confirmed");
    }
    Ok(())
}

fn add(
    paths: &Paths,
    name: &str,
    audio: Option<&Path>,
    lang: Lang,
    force: bool,
    yes: bool,
) -> Result<()> {
    eprintln!("{PERMISSION}");
    // An absolute path, so that ffmpeg never reads a name like `concat:…` as a protocol.
    let input = audio
        .map(|a| fs::canonicalize(a).with_context(|| a.display().to_string()))
        .transpose()?;
    if !force && store::find(paths, name).is_some_and(|v| v.sample(lang).is_some()) {
        bail!(
            "{name} already has a {} sample: pass --force to replace it",
            code(lang)
        );
    }
    // Everything that can fail does so before the owner reads for half a minute.
    if !have("ffmpeg") {
        bail!("ffmpeg is not installed (see magic doctor)");
    }
    let config = store::load_config(paths);
    let microphone = input.is_none();
    if microphone {
        recorder(&config, Path::new("")).map_err(|e| {
            anyhow::anyhow!(
                "{e}: install one, or import a recording with \
                 `magic voice add {name} <file> --lang {}`",
                code(lang)
            )
        })?;
        let text = match lang {
            Lang::En => TEXT_EN,
            Lang::De => TEXT_DE,
        };
        eprintln!("\n{ADVICE}\n\nRead this aloud:\n\n{text}\n");
        confirm("Start the recording?", yes)?;
    } else {
        confirm("Continue?", yes)?;
    }

    let session = record::Session::start()?;
    store::private_dir(&paths.data)?;
    // Everything is built here and removed with it, unless moved into place.
    let work = tempfile::Builder::new()
        .prefix(".add-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(&paths.data)?;
    let input = match input {
        Some(i) => i,
        None => record_sample(&session, &config, work.path())?,
    };
    let converted = work.path().join("converted.wav");
    convert(&session, &input, &converted)?;
    let wav = audio::read(&fs::read(&converted).context("ffmpeg wrote no audio")?)
        .map_err(anyhow::Error::msg)?;
    let max = (wav.rate * MAX_SECONDS) as usize;
    if wav.samples.len() > max {
        eprintln!("note: longer than {MAX_SECONDS} s, keeping the first {MAX_SECONDS} s");
    }
    let samples = &wav.samples[..wav.samples.len().min(max)];
    let existing = store::find(paths, name).is_some_and(|v| v.sample(lang).is_some());
    let seconds = judge(
        &audio::check(samples, wav.rate),
        force,
        existing.then_some((name, lang)),
        microphone,
    )?;

    let new = work.path().join("new");
    store::private_dir(&new)?;
    let created = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let meta = serde_json::json!({
        "v": 1,
        "lang": code(lang),
        "seconds": (seconds * 10.0).round() / 10.0,
        "created": created,
    });
    write_private(&new.join("sample.wav"), &audio::write(samples, wav.rate))?;
    write_private(&new.join("voice.json"), meta.to_string().as_bytes())?;
    session.check()?;
    store::commit(paths, name, lang, &new, work, force)?;

    eprintln!("added {name} ({}, {seconds:.0} s)", code(lang));
    // The first voice, or the first after the default was removed by hand.
    if config.voice != name && store::find(paths, &config.voice).is_none() {
        match store::set_default(paths, name) {
            Ok(()) => eprintln!("{name} is now the default voice"),
            Err(e) => eprintln!("warning: {e:#}"),
        }
    }
    let voice = store::find(paths, name);
    for other in store::LANGS {
        if voice.as_ref().is_some_and(|v| v.sample(other).is_none()) {
            eprintln!(
                "next: add the other language with `magic voice add {name} --lang {}`",
                code(other)
            );
        }
    }
    Ok(())
}

/// The command that records into `wav`.
fn recorder(config: &Config, wav: &Path) -> Result<Vec<String>, String> {
    recorder_on(std::env::consts::OS, config.recorder, &have, wav)
}

fn recorder_on(
    os: &str,
    pref: RecorderPref,
    have: &dyn Fn(&str) -> bool,
    wav: &Path,
) -> Result<Vec<String>, String> {
    let (bin, args) = match choose_recorder(pref, have) {
        Ok(r) => (r.bin(), r.args_at(RATE, wav)),
        // A Mac has neither recorder, but `add` needs ffmpeg anyway.
        Err(_) if os == "macos" && pref == RecorderPref::Auto && have("ffmpeg") => {
            let args = "-nostdin -loglevel error -f avfoundation -i :default -ac 1 -ar";
            let mut args: Vec<String> = args.split(' ').map(String::from).collect();
            args.extend([RATE.to_string(), wav.display().to_string()]);
            ("ffmpeg", args)
        }
        Err(e) => return Err(e),
    };
    Ok(std::iter::once(bin.to_string()).chain(args).collect())
}

/// What `magic doctor` needs.
pub(crate) struct Facts {
    /// Environment and model are there and match this version.
    pub installed: bool,
    pub recorder: Result<String, String>,
    pub voices: usize,
    /// From the config; empty = none.
    pub default: String,
    pub default_ok: bool,
}

/// `None` when `magic voice` was never used.
pub(crate) fn facts() -> Option<Facts> {
    let paths = Paths::from_env().ok()?;
    if !paths.data.exists() && !paths.config.exists() {
        return None;
    }
    let config = store::load_config(&paths);
    Some(Facts {
        installed: setup::installed(&paths).is_some(),
        recorder: recorder(&config, Path::new("")).map(|mut argv| argv.swap_remove(0)),
        voices: store::list(&paths).map_or(0, |v| v.len()),
        default_ok: store::find(&paths, &config.voice).is_some(),
        default: config.voice,
    })
}

fn record_sample(session: &record::Session, config: &Config, work: &Path) -> Result<PathBuf> {
    let raw = work.join("raw.wav");
    let argv = recorder(config, &raw).map_err(anyhow::Error::msg)?;
    eprintln!("Recording... press Enter when you are done.");
    session.record(&argv)?;
    if !raw.is_file() {
        bail!("{} wrote no audio file", argv[0]);
    }
    Ok(raw)
}

/// To 44.1 kHz mono s16; one second over the maximum is enough to know it was longer.
fn convert(session: &record::Session, input: &Path, out: &Path) -> Result<()> {
    let text = |p: &Path| {
        p.to_str()
            .map(String::from)
            .with_context(|| format!("{}: not a UTF-8 path", p.display()))
    };
    let (input, out, rate) = (text(input)?, text(out)?, RATE.to_string());
    let limit = (MAX_SECONDS + 1).to_string();
    let argv = [
        "ffmpeg",
        "-nostdin",
        "-loglevel",
        "error",
        "-y",
        "-i",
        &input,
        "-t",
        &limit,
        "-ac",
        "1",
        "-ar",
        &rate,
        "-c:a",
        "pcm_s16le",
        &out,
    ];
    session.run(&argv.map(String::from))
}

/// Print the findings; the length in seconds when the sample is kept. A rejected sample never
/// replaces an `existing` one, forced or not. A rejected `recording` is gone, unlike a file.
fn judge(
    report: &audio::Report,
    force: bool,
    existing: Option<(&str, Lang)>,
    recording: bool,
) -> Result<f64> {
    for w in &report.warnings {
        eprintln!(
            "warning: {}",
            match w {
                Warning::Short => "shorter than 25 s: 30 s gives a better likeness",
                Warning::Noisy => "background noise: record in a quieter room",
            }
        );
    }
    let rejects: Vec<&str> = report
        .rejects
        .iter()
        .map(|r| match r {
            Reject::TooShort => "shorter than 10 s",
            Reject::TooQuiet => "too quiet (below -45 dBFS): check the microphone and its level",
            Reject::Clipped => "clipped: lower the input level",
        })
        .collect();
    if !rejects.is_empty() {
        let why = rejects.join("; ");
        let advice = match existing {
            Some(_) if recording => "; the old sample is kept, record again".into(),
            Some((name, lang)) => format!(
                "; the old sample is kept. To force-keep a rejected one, run \
                 `magic voice rm {name} --lang {}` first",
                code(lang)
            ),
            None if force => String::new(),
            None if recording => "; record again (--force keeps any recording)".into(),
            None => " (--force keeps it)".into(),
        };
        if !advice.is_empty() {
            bail!(Fail(REJECTED, format!("sample rejected: {why}{advice}")));
        }
        eprintln!("warning: {why} (kept: --force)");
    }
    Ok(report.seconds)
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all()))
        .with_context(|| path.display().to_string())
}

fn list(paths: &Paths, json: bool) -> Result<()> {
    let default = store::load_config(paths).voice;
    let voices = store::list(paths)?;
    if json {
        let all: Vec<_> = voices
            .iter()
            .map(|v| {
                let languages: Vec<_> = v
                    .samples
                    .iter()
                    .map(|s| serde_json::json!({"lang": code(s.lang), "seconds": s.seconds}))
                    .collect();
                serde_json::json!({
                    "name": v.name,
                    "default": v.name == default,
                    "languages": languages,
                })
            })
            .collect();
        println!("{}", serde_json::Value::from(all));
        return Ok(());
    }
    if voices.is_empty() {
        eprintln!("no voices: run magic voice add <name> --lang en");
    }
    for v in &voices {
        let languages: Vec<String> = v
            .samples
            .iter()
            .map(|s| match s.seconds {
                Some(n) => format!("{} {n:.0}s", code(s.lang)),
                None => code(s.lang).to_string(),
            })
            .collect();
        let mark = if v.name == default { "  (default)" } else { "" };
        println!("{}  {}{mark}", v.name, languages.join(", "));
    }
    Ok(())
}

fn rm(paths: &Paths, name: &str, lang: Option<Lang>, yes: bool) -> Result<()> {
    let missing = |what: String| Fail(NO_VOICE, format!("{what}: see magic voice list"));
    let voice = store::find(paths, name).ok_or_else(|| missing(format!("no voice {name:?}")))?;
    let dir = paths.voices().join(name);
    // The last language takes the voice with it.
    let (target, what, all) = match lang {
        Some(l) => {
            let sample = voice
                .sample(l)
                .ok_or_else(|| missing(format!("no {} sample for {name:?}", code(l))))?;
            let what = format!("the {} sample of {name}", code(l));
            if voice.samples.len() == 1 {
                (dir, what, true)
            } else {
                (sample.dir.clone(), what, false)
            }
        }
        None => (dir, format!("voice {name}"), true),
    };
    confirm(&format!("Remove {what}?"), yes)?;
    fs::remove_dir_all(&target).with_context(|| target.display().to_string())?;
    eprintln!("removed {what}");
    if all
        && store::load_config(paths).voice == name
        && let Err(e) = store::set_default(paths, "")
    {
        eprintln!("warning: {e:#}");
    }
    Ok(())
}

fn show_config(paths: &Paths, init: bool) -> Result<()> {
    if init {
        if paths.config.exists() {
            bail!("{} exists, not overwriting", paths.config.display());
        }
        crate::cmd::teach::store::write_atomic(
            &paths.config,
            config::TEMPLATE.as_bytes(),
            Some(0o600),
        )?;
        eprintln!("voice: wrote {}", paths.config.display());
        return Ok(());
    }
    let c = store::load_config(paths);
    println!("# {}", paths.config.display());
    println!("voice = {:?}\nlufs = {:?}", c.voice, c.lufs);
    println!("guidance = {:?}\npause = {:?}", c.guidance, c.pause);
    println!("paragraph_pause = {:?}", c.paragraph_pause);
    if let Some(t) = c.threads {
        println!("threads = {t}");
    }
    println!(
        "recorder = {:?}",
        match c.recorder {
            RecorderPref::Auto => "auto",
            RecorderPref::Parecord => "parecord",
            RecorderPref::PwRecord => "pw-record",
        }
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mac_records_with_ffmpeg() {
        let pick = |os: &str, pref, bins: &[&str]| {
            recorder_on(os, pref, &|b| bins.contains(&b), Path::new("/x/raw.wav"))
        };
        let argv = pick("macos", RecorderPref::Auto, &["ffmpeg"]).unwrap();
        assert_eq!(
            argv.join(" "),
            "ffmpeg -nostdin -loglevel error -f avfoundation -i :default -ac 1 -ar 44100 /x/raw.wav"
        );
        let argv = pick("macos", RecorderPref::Auto, &["ffmpeg", "parecord"]).unwrap();
        assert_eq!(argv[0], "parecord");
        assert!(pick("macos", RecorderPref::PwRecord, &["ffmpeg"]).is_err());
        assert!(pick("linux", RecorderPref::Auto, &["ffmpeg"]).is_err());
    }

    #[test]
    fn reading_texts_take_about_35_s() {
        for text in [TEXT_EN, TEXT_DE] {
            let words = text.split_whitespace().count();
            assert!((80..=100).contains(&words), "{words}");
            assert!(text.contains('?') && text.contains("2024"));
        }
    }
}
