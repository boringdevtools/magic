//! Runs ffmpeg and ImageMagick. They never see a name from the user: both read meaning into
//! some characters (`%d`, `[0]`, `x:`), so the input is a link and the output a temporary file.

use std::io::{BufRead, BufReader, IsTerminal, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, bail};
use tempfile::{NamedTempFile, TempDir};

use super::args;
use crate::cmd::common::have;
use crate::cmd::voice::record::Session;
use crate::cmd::voice::worker::lock;

/// Placeholders in the arguments of a [`Step`].
pub const IN: &str = "\0in";
pub const OUT: &str = "\0out";
/// Where the first pass of ffmpeg leaves its notes.
pub const LOG: &str = "\0log";

pub enum Done {
    New {
        path: String,
        before: u64,
        after: u64,
    },
    /// No new file, and why.
    Nothing(String),
    Dry,
}

/// One command.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub bin: &'static str,
    pub args: Vec<String>,
}

impl Step {
    pub fn new<S: AsRef<str>>(bin: &'static str, args: impl IntoIterator<Item = S>) -> Step {
        let args = args.into_iter().map(|a| a.as_ref().to_string()).collect();
        Step { bin, args }
    }

    fn fill(&self, input: &str, out: &str, log: &str) -> Vec<String> {
        let with = |a: &String| a.replace(IN, input).replace(OUT, out).replace(LOG, log);
        self.args.iter().map(with).collect()
    }

    /// As a line for the shell.
    pub fn shown(&self, input: &str, out: &str) -> String {
        // A name must not read as an option.
        let safe = |p: &str| {
            if p.starts_with('-') {
                format!("./{p}")
            } else {
                p.to_string()
            }
        };
        let args = self.fill(&safe(input), &safe(out), "/tmp/magic-media");
        let words = args.iter().map(|a| args::quote(a));
        let words: Vec<String> = std::iter::once(self.bin.to_string()).chain(words).collect();
        words.join(" ")
    }
}

pub struct Work {
    pub session: Session,
    dry: bool,
    out: Option<String>,
}

impl Work {
    pub fn start(dry: bool, out: Option<String>) -> Result<Work> {
        let session = Session::start()?;
        Ok(Work { session, dry, out })
    }

    /// Prepares a new file `<name><suffix>.<ext>` from `input`.
    pub fn open(&self, input: &str, suffix: &str, ext: &str) -> Result<Run<'_>> {
        let source = Path::new(input);
        let (dir, named) = match self.out.as_deref() {
            None => (parent(source), None),
            Some(o) if Path::new(o).is_dir() => (PathBuf::from(o), None),
            Some(o) => {
                let p = Path::new(o);
                if args::extension(p) != ext {
                    bail!("the new file is a .{ext}, so -o must end with .{ext}: {o}");
                }
                (parent(p), Some(o.to_string()))
            }
        };
        let scratch = tempfile::tempdir().context("temporary folder")?;
        let link = scratch
            .path()
            .join(format!("in.{}", args::extension(source)));
        std::os::unix::fs::symlink(source.canonicalize()?, &link)?;
        let home = if self.dry { scratch.path() } else { &dir };
        let temp = tempfile::Builder::new()
            .prefix(".magic-media-")
            .suffix(&format!(".{ext}"))
            // As any new file, instead of only for the user.
            .permissions(std::fs::Permissions::from_mode(0o666))
            .tempfile_in(home)
            .with_context(|| format!("cannot write to {}", dir.display()))?;
        let mut run = Run {
            work: self,
            input: input.to_string(),
            suffix: suffix.to_string(),
            ext: ext.to_string(),
            before: std::fs::metadata(source)?.len(),
            out: String::new(),
            n: 1,
            dir,
            named,
            scratch,
            link,
            temp,
        };
        run.free()?;
        Ok(run)
    }

    /// The output of a short question to a tool.
    pub fn ask(&self, bin: &'static str, args: &[&str], file: Option<&str>) -> Result<String> {
        installed(bin)?;
        let mut c = Command::new(bin);
        c.args(args).stdin(Stdio::null());
        if let Some(f) = file {
            c.arg(Path::new(f).canonicalize()?);
        }
        let o = c.output().with_context(|| format!("run {bin}"))?;
        self.session.check()?;
        if !o.status.success() {
            bail!("{bin} cannot read this file");
        }
        Ok(String::from_utf8_lossy(&o.stdout).into_owned())
    }
}

pub fn installed(bin: &str) -> Result<()> {
    if !have(bin) {
        bail!("{bin} is not installed: magic doctor shows how");
    }
    Ok(())
}

fn parent(p: &Path) -> PathBuf {
    match p.parent() {
        Some(d) if !d.as_os_str().is_empty() => d.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

/// The way from one file to a new one.
pub struct Run<'a> {
    work: &'a Work,
    input: String,
    suffix: String,
    ext: String,
    pub before: u64,
    /// The name of the new file.
    out: String,
    n: u32,
    dir: PathBuf,
    /// Asked for with `-o`.
    named: Option<String>,
    scratch: TempDir,
    link: PathBuf,
    temp: NamedTempFile,
}

impl Run<'_> {
    /// Finds a name that is not taken.
    fn free(&mut self) -> Result<()> {
        if let Some(o) = &self.named {
            if Path::new(o).symlink_metadata().is_ok() {
                bail!("{o} exists already");
            }
            self.out = o.clone();
            return Ok(());
        }
        loop {
            let name = args::new_name(Path::new(&self.input), &self.suffix, &self.ext, self.n);
            let p = if self.dir == Path::new(".") {
                PathBuf::from(name)
            } else {
                self.dir.join(name)
            };
            if p.symlink_metadata().is_err() {
                self.out = p.to_string_lossy().into_owned();
                return Ok(());
            }
            self.n += 1;
        }
    }

    pub fn dry(&self) -> bool {
        self.work.dry
    }

    pub fn show(&self, step: &Step) {
        let line = step.shown(&self.input, &self.out);
        if self.dry() {
            println!("{line}");
        } else {
            eprintln!("$ {line}");
        }
    }

    /// Runs `step`; ffmpeg reports its progress through `seconds` of video.
    pub fn exec(&self, step: &Step, seconds: Option<f64>) -> Result<()> {
        installed(step.bin)?;
        let home = self.temp.path().parent().expect("a file in a folder");
        let name = self.temp.path().file_name().expect("a file");
        let link = self.link.to_string_lossy();
        let log = self.scratch.path().join("pass");
        let args = step.fill(&link, &name.to_string_lossy(), &log.to_string_lossy());
        let mut c = Command::new(step.bin);
        if step.bin == "ffmpeg" {
            c.args(["-y", "-nostdin", "-v", "error", "-progress", "pipe:1"]);
        }
        let mut child = c
            .args(args)
            .current_dir(home)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("run {}", step.bin))?;
        let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
        let child = Arc::new(Mutex::new(child));
        self.work.session.guard(&child);
        let errors = std::thread::spawn(move || {
            let mut b = Vec::new();
            if let Some(mut e) = stderr {
                let _ = e.read_to_end(&mut b);
            }
            String::from_utf8_lossy(&b).into_owned()
        });
        if let Some(o) = stdout {
            progress(BufReader::new(o), seconds);
        }
        let errors = errors.join().unwrap_or_default();
        let status = lock(&child).wait()?;
        self.work.session.check()?;
        if let Some(e) = known_problem(&errors, &self.ext) {
            bail!(e);
        }
        if !status.success() {
            let text = errors.replace(&*link, &self.input);
            let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
            let last = &lines[lines.len().saturating_sub(3)..];
            bail!("{} failed: {}", step.bin, last.join("\n"));
        }
        Ok(())
    }

    /// Bytes written so far.
    pub fn size(&self) -> Result<u64> {
        Ok(std::fs::metadata(self.temp.path())?.len())
    }

    /// Gives the new file its name, never that of another file.
    pub fn publish(mut self) -> Result<Done> {
        let after = self.size()?;
        if after == 0 {
            bail!("the result is empty");
        }
        loop {
            match self.temp.persist_noclobber(&self.out) {
                Ok(_) => {
                    return Ok(Done::New {
                        path: self.out,
                        before: self.before,
                        after,
                    });
                }
                Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {
                    self.temp = e.file;
                    self.free()?;
                }
                Err(e) => return Err(e.error).with_context(|| format!("save {}", self.out)),
            }
        }
    }
}

/// Reads ffmpeg's reports to the end; on a terminal they become a percentage.
fn progress(from: impl BufRead, seconds: Option<f64>) {
    let tty = std::io::stderr().is_terminal();
    let mut last = None;
    for line in from.lines() {
        let Ok(line) = line else { break };
        if let (true, Some(all)) = (tty, seconds)
            && let Some(p) = percent(&line, all)
            && last != Some(p)
        {
            eprint!("\r  {p}%");
            let _ = std::io::stderr().flush();
            last = Some(p);
        }
    }
    if last.is_some() {
        eprint!("\r      \r");
    }
}

fn percent(line: &str, seconds: f64) -> Option<u32> {
    let us: f64 = line.strip_prefix("out_time_us=")?.parse().ok()?;
    (seconds > 0.0).then(|| (us / 1e4 / seconds).clamp(0.0, 100.0) as u32)
}

/// Problems with a known way out. ImageMagick only warns when it cannot write a format, and
/// writes another one.
fn known_problem(errors: &str, ext: &str) -> Option<String> {
    if errors.contains("no encode delegate") {
        return Some(format!(
            "this ImageMagick cannot write {}",
            ext.to_uppercase()
        ));
    }
    if errors.contains("no decode delegate") {
        return Some(
            "this ImageMagick cannot read the file (for HEIC on Fedora: sudo dnf install \
             ImageMagick-heic)"
                .into(),
        );
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shown_commands_can_be_copied() {
        let s = Step::new("convert", [&format!("{IN}[0]"), "-resize", "50x50>", OUT]);
        assert_eq!(
            s.shown("a b.heic", "a b-resized.jpg"),
            "convert 'a b.heic[0]' -resize '50x50>' 'a b-resized.jpg'"
        );
        assert_eq!(
            s.shown("-a.png", "-b.png"),
            "convert './-a.png[0]' -resize '50x50>' ./-b.png"
        );
    }

    #[test]
    fn percentages() {
        assert_eq!(percent("out_time_us=1500000", 6.0), Some(25));
        assert_eq!(percent("out_time_us=N/A", 6.0), None);
        assert_eq!(percent("frame=3", 6.0), None);
        assert_eq!(percent("out_time_us=9000000", 6.0), Some(100));
    }

    #[test]
    fn known_problems() {
        let warn = "convert: no encode delegate for this image format `AVIF' @ warning";
        assert_eq!(
            known_problem(warn, "avif").unwrap(),
            "this ImageMagick cannot write AVIF"
        );
        assert!(
            known_problem("no decode delegate", "jpg")
                .unwrap()
                .contains("heic")
        );
        assert_eq!(known_problem("", "jpg"), None);
    }
}
