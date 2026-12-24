//! `magic voice say`: text to chunks, each from the cache or the worker, then joined and
//! brought to the configured loudness by ffmpeg.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::io::{ErrorKind, IsTerminal, Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

use anyhow::{Context, Result, bail};

use super::config::Config;
use super::record::Session;
use super::store::{self, Paths, Sample, code};
use super::text::{self, Chunk, Lang};
use super::worker::{self, Reply, Request, Start, Worker};
use super::{Fail, NO_VOICE, RATE, USAGE, audio, cache, parse_lang, parse_name, setup};

/// Characters per second of normal speech at speed 1; 14 to 20 were measured.
const NORMAL: std::ops::RangeInclusive<f64> = 7.0..=30.0;

#[derive(clap::Args)]
pub struct Args {
    /// The text; `-`, or nothing with a pipe, reads stdin
    #[arg(conflicts_with = "file")]
    text: Option<String>,
    /// Read the text from a file; Markdown marks are removed from *.md
    #[arg(short, long)]
    file: Option<PathBuf>,
    /// Output file, overwritten (default: named after the first words, never overwritten)
    #[arg(short, long)]
    out: Option<PathBuf>,
    /// Voice (default: `voice` in voice.toml)
    #[arg(long, value_parser = parse_name)]
    voice: Option<String>,
    /// Language of the text: en or de (default: guessed)
    #[arg(long, value_parser = parse_lang)]
    lang: Option<Lang>,
    /// 0.5 to 2
    #[arg(long, default_value = "1.0", value_parser = parse_speed)]
    speed: f64,
    /// Numbers of chunks to speak again, like 3,5
    #[arg(long, value_delimiter = ',')]
    redo: Vec<usize>,
    /// Print path, length and chunks as JSON
    #[arg(long)]
    json: bool,
}

fn parse_speed(s: &str) -> Result<f64, String> {
    s.parse()
        .ok()
        .filter(|n| (0.5..=2.0).contains(n))
        .ok_or_else(|| "expected a number 0.5 to 2".into())
}

pub fn run(paths: &Paths, args: Args) -> Result<()> {
    let script = script(&args)?;
    let chunks = text::chunks(&script);
    if chunks.is_empty() {
        bail!(Fail(USAGE, "nothing to say: the text has no words".into()));
    }
    if chunks[0].text.chars().count() < text::MIN {
        eprintln!(
            "warning: a text of less than {} characters often comes out garbled: say more at once",
            text::MIN
        );
    }
    let redo: BTreeSet<usize> = args.redo.iter().copied().collect();
    if let Some(n) = redo.iter().find(|n| !(1..=chunks.len()).contains(*n)) {
        bail!(Fail(
            USAGE,
            format!("--redo {n}: the text has chunks 1 to {}", chunks.len())
        ));
    }
    match &args.out {
        Some(out) => {
            if out
                .extension()
                .is_some_and(|e| !e.eq_ignore_ascii_case("wav"))
            {
                bail!(Fail(
                    USAGE,
                    format!("{}: the output is a .wav file", out.display())
                ));
            }
            check_out(out)?;
            if args.file.as_deref().is_some_and(|f| same_file(f, out)) {
                bail!(Fail(
                    USAGE,
                    format!("{}: this is the input file", out.display())
                ));
            }
        }
        // Where `save` will put the file.
        None => writable(Path::new("."))?,
    }
    if !crate::cmd::common::have("ffmpeg") {
        bail!("ffmpeg is not installed (see magic doctor)");
    }

    let config = store::load_config(paths);
    let name = args.voice.as_ref().unwrap_or(&config.voice);
    let voice = store::find(paths, name).ok_or_else(|| {
        let why = match name.as_str() {
            "" => "no default voice".to_string(),
            n => format!("no voice {n:?}"),
        };
        Fail(
            NO_VOICE,
            format!(
                "{why}: run magic voice add <name> --lang en, or pick one from magic voice list \
                 with --voice"
            ),
        )
    })?;
    // Never empty.
    let first = &voice.samples[0];
    let lang = args
        .lang
        .or_else(|| text::guess_lang(&script))
        .unwrap_or_else(|| {
            let other = match first.lang {
                Lang::En => Lang::De,
                Lang::De => Lang::En,
            };
            eprintln!(
                "note: the language is not clear, using {} (--lang {} for the other)",
                code(first.lang),
                code(other)
            );
            first.lang
        });
    let sample = voice.sample(lang).unwrap_or_else(|| {
        let language = match lang {
            Lang::En => "English",
            Lang::De => "German",
        };
        eprintln!(
            "warning: no {language} sample for \"{name}\": likeness will be lower, \
             run magic voice add {name} --lang {}",
            code(lang)
        );
        first
    });
    let wav = sample.dir.join("sample.wav");
    let sample_hash = cache::file_hash(&fs::read(&wav).with_context(|| wav.display().to_string())?);

    // Before any other thread or child starts.
    let session = Session::start()?;
    let mut speaker = Speaker {
        paths,
        config: &config,
        session: &session,
        sample,
        sample_hash,
        code_hash: setup::code_hash(),
        lang: match lang {
            Lang::En => "en_us",
            Lang::De => "de",
        },
        speed: args.speed,
        dir: cache::chunks_dir(&paths.cache).context("chunk cache")?,
        takes: cache::takes(&paths.cache)?,
        redo: BTreeSet::new(),
        worker: None,
    };
    // The same sentence twice is one chunk in the cache: one new take for both.
    speaker.redo = redo
        .iter()
        .map(|n| cache::take_key(&speaker.input(&chunks[n - 1].text)))
        .collect();

    let spoken = speak(&mut speaker, &chunks);
    // Stops the worker.
    drop(speaker);
    if session.interrupted() {
        let hint = if redo.is_empty() {
            ""
        } else {
            " (with --redo only for chunks not yet spoken again)"
        };
        bail!("interrupted: finished chunks are kept, run it again to go on{hint}");
    }
    let dir = paths.cache.join("chunks");
    if let Err(e) = cache::prune(&dir, cache::LIMIT, SystemTime::now()) {
        eprintln!("warning: chunk cache: {e}");
    }
    if let Err(e) = cache::sweep(&paths.cache, SystemTime::now()) {
        eprintln!("warning: voice cache: {e}");
    }
    let spoken = spoken?;

    let parts: Vec<_> = spoken
        .iter()
        .zip(&chunks)
        .map(|(s, c)| (&s.samples[..], c.end))
        .collect();
    let joined = audio::join(&parts, RATE, config.pause, config.paragraph_pause);
    if joined.is_empty() {
        bail!("the voice said nothing: try again with --redo");
    }
    let bytes = master(&session, &paths.cache, &joined, config.lufs)?;
    session.check()?;
    let path = save(args.out.as_deref(), &chunks[0].text, &bytes)?;

    if args.json {
        let chunks: Vec<_> = spoken
            .iter()
            .zip(&chunks)
            .enumerate()
            .map(|(i, (s, c))| {
                serde_json::json!({
                    "n": i + 1,
                    "text": c.text,
                    "seconds": round(seconds(&s.samples)),
                    "cached": s.cached,
                    "warning": s.warning,
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::json!({
                "path": path.to_string_lossy(),
                "seconds": round(seconds(&joined)),
                "voice": name,
                "lang": code(lang),
                "chunks": chunks,
            })
        );
    } else {
        println!("{}", path.display());
    }
    Ok(())
}

fn seconds(samples: &[i16]) -> f64 {
    samples.len() as f64 / f64::from(RATE)
}

fn round(seconds: f64) -> f64 {
    (seconds * 100.0).round() / 100.0
}

/// The text to speak, without Markdown marks when it comes from a Markdown file.
fn script(args: &Args) -> Result<String> {
    let mut markdown = false;
    let raw = match (&args.text, &args.file) {
        (Some(t), _) if t != "-" => {
            if Path::new(t).is_file() {
                bail!(Fail(
                    USAGE,
                    format!("{t} is a file: use -f to read the text from it")
                ));
            }
            t.clone()
        }
        (_, Some(f)) if f.as_os_str() != "-" => {
            let ext = f.extension().and_then(|e| e.to_str()).unwrap_or("");
            markdown = ["md", "markdown"].contains(&ext.to_ascii_lowercase().as_str());
            fs::read_to_string(f).with_context(|| f.display().to_string())?
        }
        (None, None) if std::io::stdin().is_terminal() => {
            bail!(Fail(USAGE, "no text: pass it, -f <file> or a pipe".into()))
        }
        _ => {
            let mut s = String::new();
            std::io::stdin().read_to_string(&mut s).context("stdin")?;
            s
        }
    };
    let clean = text::clean(&raw);
    Ok(if markdown {
        text::strip_markdown(&clean)
    } else {
        clean
    })
}

/// The directory of `path`; `.` for a bare file name.
fn parent(path: &Path) -> &Path {
    match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    }
}

/// Fail before the slow part when `out` cannot be written.
fn check_out(out: &Path) -> Result<()> {
    if out.file_name().is_none() || (out.exists() && !out.is_file()) {
        bail!("{}: not a regular file", out.display());
    }
    let dir = parent(out);
    if !dir.is_dir() {
        bail!("{}: no such directory", dir.display());
    }
    writable(dir)
}

/// Creating a file tells more than the mode bits (read-only mounts).
fn writable(dir: &Path) -> Result<()> {
    tempfile::Builder::new()
        .prefix(".magic-voice-")
        .tempfile_in(dir)
        .map(drop)
        .with_context(|| dir.display().to_string())
}

/// Whether both exist and are one file, also through links.
fn same_file(a: &Path, b: &Path) -> bool {
    let id = |p: &Path| fs::metadata(p).map(|m| (m.dev(), m.ino())).ok();
    a.as_os_str() != "-" && id(a).is_some() && id(a) == id(b)
}

/// `MAGIC_VOICE_WORKER`: a program that replaces the Python worker (tests).
fn replacement() -> Option<OsString> {
    std::env::var_os("MAGIC_VOICE_WORKER")
}

fn model(paths: &Paths) -> Result<PathBuf> {
    match setup::installed(paths) {
        Some(m) => Ok(m),
        None if replacement().is_some() => Ok(paths.data.join("hf")),
        None => bail!(Fail(
            NO_VOICE,
            "not set up for this version: run magic voice setup".into()
        )),
    }
}

/// A chunk that is ready to be joined.
struct Spoken {
    samples: Vec<i16>,
    cached: bool,
    warning: Option<String>,
}

/// The characters per second at speed 1, when they are not those of normal speech.
fn odd_rate(text: &str, samples: &[i16], speed: f64) -> Option<f64> {
    let rate = text.chars().count() as f64 / seconds(samples) / speed;
    (!NORMAL.contains(&rate)).then_some(rate)
}

/// How far the pace is from normal speech; infinite for silence.
fn oddity(text: &str, samples: &[i16], speed: f64) -> f64 {
    odd_rate(text, samples, speed).map_or(0.0, |rate| (rate / 15.0).ln().abs())
}

/// All chunks in order. A failed one is reported at the end, after the others are cached.
fn speak(speaker: &mut Speaker, chunks: &[Chunk]) -> Result<Vec<Spoken>> {
    let mut all = Vec::new();
    let mut failed = Vec::new();
    for (i, chunk) in chunks.iter().enumerate() {
        let n = i + 1;
        let head = format!("[{n}/{}]", chunks.len());
        let start = snippet(&chunk.text);
        match speaker.chunk(n, &chunk.text)? {
            Ok(s) => {
                if s.cached {
                    eprintln!("{head} cached  {start}");
                } else {
                    eprintln!("{head} {:.1}s  {start}", seconds(&s.samples));
                }
                if let Some(w) = &s.warning {
                    eprintln!("warning: {w}");
                }
                all.push(s);
            }
            Err(e) => {
                eprintln!("{head} failed  {start}\n  {e}");
                failed.push(n.to_string());
            }
        }
    }
    if !failed.is_empty() {
        bail!(
            "chunk {} failed, nothing written; the others are kept for the next run",
            failed.join(", ")
        );
    }
    Ok(all)
}

/// The start of a chunk for the progress line.
fn snippet(text: &str) -> String {
    let mut s: String = text.chars().take(40).collect();
    if s.len() < text.len() {
        s.truncate(s.trim_end().len());
        s.push('…');
    }
    s
}

struct Speaker<'a> {
    paths: &'a Paths,
    config: &'a Config,
    session: &'a Session,
    sample: &'a Sample,
    sample_hash: String,
    code_hash: String,
    /// As the worker knows it.
    lang: &'static str,
    speed: f64,
    /// Of the cached chunks.
    dir: PathBuf,
    takes: BTreeMap<String, u32>,
    /// Take keys that still need a new take (`--redo`).
    redo: BTreeSet<String>,
    /// Started by the first chunk that is not cached.
    worker: Option<Worker>,
}

impl Speaker<'_> {
    fn input<'b>(&'b self, text: &'b str) -> cache::Input<'b> {
        cache::Input {
            model_rev: setup::MODEL_REVISION,
            worker_hash: &self.code_hash,
            sample_hash: &self.sample_hash,
            guidance: self.config.guidance,
            lang: self.lang,
            speed: self.speed,
            text,
        }
    }

    fn path(&self, text: &str, take: u32) -> PathBuf {
        cache::chunk_path(&self.dir, &cache::key(&self.input(text), 1 + take))
    }

    /// The inner error fails this chunk only.
    fn chunk(&mut self, n: usize, text: &str) -> Result<Result<Spoken, String>> {
        let take_key = cache::take_key(&self.input(text));
        let again = self.redo.contains(&take_key);
        // Remembered only once it is rendered, so that a failure keeps the previous take.
        let mut take = self.takes.get(&take_key).copied().unwrap_or(0) + u32::from(again);
        let mut new_take = again;
        let hit = cached(&self.path(text, take));
        let cached = hit.is_some();
        let mut samples = match hit {
            Some(s) => s,
            None => match self.render(n, text, take)? {
                Ok(s) => s,
                Err(e) => return Ok(Err(e)),
            },
        };
        if !cached
            && odd_rate(text, &samples, self.speed).is_some()
            // If this one fails, the first is still better than nothing.
            && let Ok(second) = self.render(n, text, take + 1)?
            && oddity(text, &second, self.speed) < oddity(text, &samples, self.speed)
        {
            take += 1;
            new_take = true;
            samples = second;
        }
        if new_take {
            // So that the next run finds this one.
            cache::remember(&self.paths.cache, &take_key, take)?;
            self.redo.remove(&take_key);
            self.takes.insert(take_key, take);
        }
        let warning = odd_rate(text, &samples, self.speed).map(|rate| {
            let what = if samples.is_empty() {
                "is silent".to_string()
            } else {
                format!("has an unusual pace ({rate:.0} characters per second)")
            };
            format!("chunk {n} {what}: listen to it, --redo {n} speaks it again")
        });
        Ok(Ok(Spoken {
            samples,
            cached,
            warning,
        }))
    }

    /// Render one take into the cache.
    fn render(&mut self, n: usize, text: &str, take: u32) -> Result<Result<Vec<i16>, String>> {
        let path = self.path(text, take);
        let part = cache::part_path(&path);
        let (lang, speed) = (self.lang, self.speed);
        let reply = self.worker()?.render(&Request {
            n,
            text,
            lang,
            seed: 1 + take,
            speed,
            out: &part,
        });
        let done = match reply {
            Ok(Reply::Seconds(_)) => load(&part).and_then(|samples| {
                cache::publish(&part, &path).map_err(|e| format!("chunk cache: {e}"))?;
                Ok(samples)
            }),
            Ok(Reply::Failed(e)) => Err(e),
            Err(e) => {
                // Stopped first, so that nothing writes the file again.
                self.worker = None;
                let _ = fs::remove_file(&part);
                return Err(e);
            }
        };
        if done.is_err() {
            let _ = fs::remove_file(&part);
        }
        Ok(done)
    }

    fn worker(&mut self) -> Result<&mut Worker> {
        if self.worker.is_none() {
            let model = model(self.paths)?;
            eprintln!("voice: loading the model ...");
            let threads = self.config.threads.unwrap_or_else(|| {
                std::thread::available_parallelism().map_or(1, |n| n.get() as u32)
            });
            let start = Start {
                model: &model,
                sample: &self.sample.dir.join("sample.wav"),
                embedding: &self.sample.dir.join("embedding.json"),
                threads,
                guidance: self.config.guidance,
            };
            let command = worker::command(self.paths, replacement());
            let worker = Worker::spawn(command, &start, |child| self.session.guard(child))?;
            self.worker = Some(worker);
        }
        self.worker.as_mut().context("no voice worker")
    }
}

/// A chunk from the cache; one that cannot be read is rendered again.
fn cached(path: &Path) -> Option<Vec<i16>> {
    // Marked first, so that another run does not prune it while we read.
    if !cache::hit(path).unwrap_or(false) {
        return None;
    }
    load(path).ok()
}

/// Read, trim and level one chunk.
fn load(path: &Path) -> Result<Vec<i16>, String> {
    let bytes = fs::read(path).map_err(|e| format!("no audio: {e}"))?;
    let wav = audio::read(&bytes)?;
    if wav.rate != RATE {
        return Err(format!("expected {RATE} Hz, got {}", wav.rate));
    }
    Ok(audio::prepare(&wav.samples, wav.rate))
}

/// What the first loudnorm pass measured.
#[derive(Debug, PartialEq)]
struct Loudness {
    i: f64,
    tp: f64,
    lra: f64,
    thresh: f64,
    offset: f64,
}

/// `None` when the audio is too short to be measured (less than 0.4 s).
fn parse_loudness(log: &str) -> Result<Option<Loudness>> {
    let json = log
        .rfind('{')
        .and_then(|a| Some(&log[a..=a + log[a..].find('}')?]))
        .context("ffmpeg loudnorm printed no measurement")?;
    let v: serde_json::Value = serde_json::from_str(json).context("ffmpeg loudnorm")?;
    let field = |k: &str| -> Result<f64> {
        v[k].as_str()
            .and_then(|s| s.parse().ok())
            .with_context(|| format!("ffmpeg loudnorm: no {k}"))
    };
    let l = Loudness {
        i: field("input_i")?,
        tp: field("input_tp")?,
        lra: field("input_lra")?,
        thresh: field("input_thresh")?,
        offset: field("target_offset")?,
    };
    let all = [l.i, l.tp, l.lra, l.thresh, l.offset];
    Ok(all.iter().all(|n| n.is_finite()).then_some(l))
}

/// The filter of the second pass. It applies one constant gain when the peaks leave room for it,
/// else ffmpeg adjusts the gain over time and limits the peaks.
fn second_pass(target: &str, l: &Loudness) -> String {
    format!(
        "{target}:measured_I={}:measured_TP={}:measured_LRA={}:measured_thresh={}:offset={}\
         :linear=true",
        l.i,
        l.tp,
        // ffmpeg takes 0 (a short text) for "not measured" and would not use a constant gain.
        l.lra.max(0.01),
        l.thresh,
        l.offset
    )
}

/// The finished file: `lufs` loud, 48 kHz mono s16.
fn master(session: &Session, cache: &Path, samples: &[i16], lufs: f64) -> Result<Vec<u8>> {
    let work = tempfile::Builder::new()
        .prefix(".say-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(cache)?;
    let (joined, done) = (work.path().join("joined.wav"), work.path().join("done.wav"));
    fs::write(&joined, audio::write(samples, RATE))?;
    let ffmpeg = || {
        let mut c = Command::new("ffmpeg");
        c.args(["-nostdin", "-hide_banner", "-nostats", "-y", "-i"])
            .arg(&joined);
        c
    };
    let target = format!("loudnorm=I={lufs}:TP=-1.5:LRA=11");
    let log = session.stderr_of(
        ffmpeg()
            .args(["-af", &format!("{target}:print_format=json")])
            .args(["-f", "null", "-"]),
    )?;
    // loudnorm works at 192 kHz.
    let filter = match parse_loudness(&log)? {
        Some(l) => format!("{},aresample=48000", second_pass(&target, &l)),
        None => {
            eprintln!("warning: too short to set the loudness");
            "aresample=48000".into()
        }
    };
    session.stderr_of(
        ffmpeg()
            .args(["-af", &filter, "-ar", "48000", "-ac", "1"])
            .args(["-c:a", "pcm_s16le"])
            .arg(&done),
    )?;
    fs::read(&done).context("ffmpeg wrote no audio")
}

/// `hello-and-welcome` from the first words.
fn slug(text: &str) -> String {
    let words: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .take(5)
        .map(str::to_lowercase)
        .collect();
    let short: String = words.join("-").chars().take(40).collect();
    short.trim_end_matches('-').into()
}

/// Write beside the target and move into place, so that no half file is ever seen.
fn save(out: Option<&Path>, text: &str, bytes: &[u8]) -> Result<PathBuf> {
    // Through a symlink instead of replacing it.
    let target = out.map(|o| fs::canonicalize(o).unwrap_or_else(|_| o.into()));
    let dir = target.as_deref().map_or(Path::new("."), parent);
    let mut tmp = tempfile::Builder::new()
        .prefix(".magic-voice-")
        // As usual for a new file: the umask applies.
        .permissions(fs::Permissions::from_mode(0o666))
        .tempfile_in(dir)
        .with_context(|| dir.display().to_string())?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    if let (Some(target), Some(out)) = (&target, out) {
        tmp.persist(target)
            .map_err(|e| e.error)
            .with_context(|| out.display().to_string())?;
        return Ok(out.into());
    }
    let name = slug(text);
    let mut n = 1;
    loop {
        let path = dir.join(match n {
            1 => format!("{name}.wav"),
            _ => format!("{name}-{n}.wav"),
        });
        match tmp.persist_noclobber(&path) {
            Ok(_) => return Ok(path),
            Err(e) if e.error.kind() == ErrorKind::AlreadyExists => tmp = e.file,
            Err(e) => return Err(e.error).with_context(|| path.display().to_string()),
        }
        n += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pace_outside_7_to_30_is_odd() {
        let second = vec![0i16; RATE as usize];
        for (chars, speed, odd) in [
            (6, 1.0, true),
            (7, 1.0, false),
            (30, 1.0, false),
            (31, 1.0, true),
            // Asked to be faster.
            (40, 2.0, false),
            (13, 2.0, true),
        ] {
            let got = odd_rate(&"ä".repeat(chars), &second, speed);
            assert_eq!(got.is_some(), odd, "{chars} {speed}");
        }
        assert!(odd_rate("Hello.", &[], 1.0).is_some());
    }

    #[test]
    fn file_name_from_first_words() {
        assert_eq!(slug("Hello, World! It's 3.5 now."), "hello-world-it-s-3");
        assert_eq!(slug("../Grüße / you"), "grüße-you");
        assert_eq!(slug(&"a".repeat(220)).len(), 40);
    }

    #[test]
    fn snippet_is_short() {
        assert_eq!(snippet("Hello."), "Hello.");
        assert_eq!(snippet(&"ä".repeat(41)), format!("{}…", "ä".repeat(40)));
    }

    #[test]
    fn speed_range() {
        assert_eq!(parse_speed("0.5"), Ok(0.5));
        assert_eq!(parse_speed("2"), Ok(2.0));
        for bad in ["0.49", "2.1", "nan", "inf", "-1", "x"] {
            assert!(parse_speed(bad).is_err(), "{bad}");
        }
    }

    /// Tones at the level of [`audio::prepare`] with short gaps, and a click of height `peak`
    /// every second.
    fn speech(seconds: usize, peak: Option<i16>) -> Vec<i16> {
        let rate = RATE as usize;
        let mut s: Vec<i16> = (0..seconds * rate)
            .map(|i| {
                let t = i as f64 / f64::from(RATE);
                let wave = |hz: f64| (t * hz * std::f64::consts::TAU).sin();
                let on = if t % 0.5 < 0.4 { 3200.0 } else { 0.0 };
                ((wave(440.0) + wave(1130.0)) * on) as i16
            })
            .collect();
        if let Some(p) = peak {
            for at in (rate..s.len()).step_by(rate) {
                s[at..at + 40].fill(p);
            }
        }
        s
    }

    /// Against the real ffmpeg, when there is one.
    #[test]
    fn loudness_is_set_without_clipping() {
        if !crate::cmd::common::have("ffmpeg") {
            eprintln!("skipped: no ffmpeg");
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let session = Session::start().unwrap();
        let measure = |bytes: &[u8]| {
            let f = tmp.path().join("m.wav");
            fs::write(&f, bytes).unwrap();
            let mut c = Command::new("ffmpeg");
            c.args(["-nostdin", "-hide_banner", "-i"]).arg(&f).args([
                "-af",
                "loudnorm=print_format=json",
                "-f",
                "null",
                "-",
            ]);
            let log = session.stderr_of(&mut c).unwrap();
            parse_loudness(&log).unwrap().unwrap()
        };
        let rms = |s: &[i16]| {
            let sum: f64 = s.iter().map(|&x| f64::from(x).powi(2)).sum();
            (sum / s.len() as f64).sqrt()
        };
        for (what, samples, linear) in [
            ("room for the gain", speech(12, None), true),
            // The loudness range of a short text is 0.
            ("short", speech(4, None), true),
            (
                "no room: peaks are limited",
                speech(12, Some(30_000)),
                false,
            ),
        ] {
            let bytes = master(&session, tmp.path(), &samples, -16.0).unwrap();
            let wav = audio::read(&bytes).unwrap();
            assert_eq!(wav.rate, 48_000);
            let l = measure(&bytes);
            assert!((l.i + 16.0).abs() < 1.0, "{what}: {l:?}");
            assert!(l.tp <= -1.0, "{what}: {l:?}");
            let expected = samples.len() as f64 * 48_000.0 / f64::from(RATE);
            assert!((wav.samples.len() as f64 - expected).abs() < 480.0);
            if linear {
                // One gain for the whole file.
                let gains: Vec<f64> = samples
                    .as_chunks::<{ RATE as usize }>()
                    .0
                    .iter()
                    .zip(wav.samples.as_chunks::<48_000>().0)
                    .map(|(a, b)| rms(b) / rms(a))
                    .collect();
                let same = |g: &f64| (g / gains[0] - 1.0).abs() < 0.01;
                assert!(gains.iter().all(same), "{what}: {gains:?}");
            }
        }
        // Too short to be measured.
        let bytes = master(&session, tmp.path(), &speech(1, None)[..8000], -16.0).unwrap();
        assert!(!audio::read(&bytes).unwrap().samples.is_empty());
        // Only the measured file is left.
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }
}
