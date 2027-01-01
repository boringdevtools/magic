//! `magic record`: the screen as a video (wf-recorder), or as a GIF. One command starts and stops, for one key.
//! Folder, file name and sound are in `shot.toml`.

use crate::cmd::media::{Encoder, h264_encoder};
use crate::cmd::shot::capture::{self, Got, Kind, Target};
use crate::cmd::shot::{self, CANCELLED, output};
use crate::cmd::transcribe::{alive, ensure_private, now, runtime_dir};
use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand, ValueEnum};
use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use serde::{Deserialize, Serialize};
use std::fs;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

const TOOL: &str = "wf-recorder";
/// The encoder may have much left to write.
const FINISH: Duration = Duration::from_secs(15);

#[derive(Parser)]
#[command(
    name = "magic record",
    about = "Record the screen as a video. Again: stop and save. Default: drag a region",
    after_help = "Folder, name and sound: $XDG_CONFIG_HOME/magic/shot.toml.\nExit: 0 ok, 1 error, 2 usage, 3 cancelled or nothing to stop."
)]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Sub>,
    #[command(flatten)]
    how: How,
}

#[derive(Subcommand)]
enum Sub {
    /// Drag a region (slurp)
    Region,
    /// The place of the active window (--pick: click a window)
    Window {
        #[arg(long)]
        pick: bool,
    },
    /// The focused screen
    Screen,
    /// Stop and save
    Stop,
    /// Stop and throw the video away
    Cancel,
    /// Whether it records, and since when
    Status {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Args, Clone, Default)]
struct How {
    /// Also record what the computer plays, or the microphone
    #[arg(long, global = true, value_enum)]
    sound: Option<Sound>,
    /// Save a GIF instead of a video, without sound
    #[arg(long, global = true, conflicts_with = "sound")]
    gif: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Sound {
    Off,
    System,
    Mic,
}

impl Sound {
    pub fn parse(s: &str) -> Option<Sound> {
        <Sound as ValueEnum>::from_str(s, false).ok()
    }
    pub fn name(self) -> &'static str {
        match self {
            Sound::Off => "off",
            Sound::System => "system",
            Sound::Mic => "mic",
        }
    }
}

/// A recording that runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Running {
    pid: u32,
    since: u64,
    file: PathBuf,
    gif: bool,
}

fn args(
    target: &Target,
    encoder: Option<Encoder>,
    audio: Option<&str>,
    file: &Path,
) -> Vec<String> {
    let mut a: Vec<String> = match target {
        Target::Geometry(g) => vec!["-g".into(), g.clone()],
        Target::Output(o) => vec!["-o".into(), o.clone()],
        Target::Toplevel(_) | Target::All => vec![],
    };
    let codec: &[&str] = match encoder {
        Some(Encoder::X264) => &["-c", "libx264", "-p", "preset=veryfast", "-p", "crf=20"],
        // It knows no quality, only a size.
        Some(Encoder::OpenH264) => &["-c", "libopenh264", "-p", "b=12000000"],
        None => &[],
    };
    a.extend(codec.iter().map(ToString::to_string));
    // What every browser and phone plays.
    a.extend(["-x".into(), "yuv420p".into()]);
    a.extend(audio.map(|d| format!("--audio={d}")));
    a.extend(["-f".into(), file.display().to_string()]);
    a
}

fn stdout_of(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// The device of the sound: a default one by its name, which wf-recorder does not look up itself.
fn device(sound: Sound) -> Result<Option<String>> {
    let ask = |what: &str| {
        stdout_of("pactl", &[what])
            .filter(|n| !n.is_empty())
            .context("no sound device (is pactl installed?)")
    };
    Ok(match sound {
        Sound::Off => None,
        Sound::System => Some(ask("get-default-sink")? + ".monitor"),
        Sound::Mic => Some(ask("get-default-source")?),
    })
}

struct Files {
    state: PathBuf,
    log: PathBuf,
}

fn files() -> Result<Files> {
    let uid = nix::unistd::getuid().as_raw();
    let dir = runtime_dir(
        std::env::var("XDG_RUNTIME_DIR").ok().as_deref(),
        uid,
        "record",
    );
    ensure_private(&dir, uid)?;
    Ok(Files {
        state: dir.join("state.json"),
        log: dir.join("log"),
    })
}

fn running(f: &Files) -> Option<Running> {
    let r: Running = serde_json::from_str(&fs::read_to_string(&f.state).ok()?).ok()?;
    // The number may belong to another program by now.
    let name = fs::read_to_string(format!("/proc/{}/comm", r.pid)).ok()?;
    (alive(r.pid) && name.trim() == TOOL).then_some(r)
}

/// `stamp.mp4` in `dir`, and neither that nor the GIF of the name is there.
fn free(dir: &Path, stamp: &str) -> PathBuf {
    let named = |n: u32| match n {
        1 => dir.join(format!("{stamp}.mp4")),
        n => dir.join(format!("{stamp}-{n}.mp4")),
    };
    (1..)
        .map(named)
        .find(|p| !p.exists() && !p.with_extension("gif").exists())
        .unwrap_or_else(|| named(1))
}

fn start(f: &Files, kind: Kind, how: &How) -> Result<i32> {
    if !crate::cmd::common::have(TOOL) {
        bail!("{TOOL} is missing (sudo dnf install {TOOL})");
    }
    let env = shot::load_env()?;
    let sound = match how.gif {
        true => Sound::Off,
        false => how.sound.unwrap_or(env.cfg.record_sound),
    };
    let audio = device(sound)?;
    let target = match capture::region(kind)? {
        Got::Cancelled => return Ok(CANCELLED),
        Got::Target(t) => t,
    };
    if running(f).is_some() {
        bail!("another recording started meanwhile");
    }
    let dir = env.folder(&env.cfg.record_dir);
    fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    let file = free(&dir, &output::stamp(&env.cfg.name));
    let encoder = stdout_of("ffmpeg", &["-hide_banner", "-encoders"]);
    let encoder = encoder.and_then(|list| h264_encoder(&list));
    let log = fs::File::create(&f.log)?;
    let mut child = Command::new(TOOL)
        .args(args(&target, encoder, audio.as_deref(), &file))
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .process_group(0)
        .spawn()
        .with_context(|| format!("run {TOOL}"))?;
    let state = Running {
        pid: child.id(),
        since: now(),
        file,
        gif: how.gif,
    };
    fs::write(&f.state, serde_json::to_string(&state)?)?;
    std::thread::sleep(Duration::from_millis(400));
    if let Some(status) = child.try_wait()? {
        let _ = fs::remove_file(&f.state);
        let log = fs::read_to_string(&f.log).unwrap_or_default();
        let said = log.lines().rev().find(|l| !l.trim().is_empty());
        bail!("{TOOL} ended at once ({status}): {}", said.unwrap_or(""));
    }
    eprintln!("record: recording to {}", state.file.display());
    Ok(0)
}

/// SIGINT, so that the file gets its end.
fn end(r: &Running) -> bool {
    let pid = Pid::from_raw(r.pid.cast_signed());
    let _ = kill(pid, Signal::SIGINT);
    let step = Duration::from_millis(50);
    for _ in 0..FINISH.as_millis() / step.as_millis() {
        if !alive(r.pid) {
            return true;
        }
        std::thread::sleep(step);
    }
    let _ = kill(pid, Signal::SIGKILL);
    false
}

/// A GIF with its own colors, small enough to paste into a chat.
fn gif(video: &Path) -> Result<PathBuf> {
    let to = video.with_extension("gif");
    let filter = "fps=12,scale='min(1000,iw)':-1:flags=lanczos,split[a][b];[a]palettegen=stats_mode=diff[p];\
                  [b][p]paletteuse=dither=bayer:bayer_scale=4:diff_mode=rectangle";
    let out = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-n", "-i"])
        .arg(video)
        .args(["-vf", filter])
        .arg(&to)
        .output()
        .context("run ffmpeg (install ffmpeg)")?;
    if !out.status.success() {
        let _ = fs::remove_file(&to);
        bail!(
            "ffmpeg made no GIF, the video is {}: {}",
            video.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    fs::remove_file(video)?;
    Ok(to)
}

/// `file://…` as a file manager copies it: Ctrl+V in a chat attaches the file.
fn uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out + "\r\n"
}

fn stop(f: &Files, r: &Running) -> Result<()> {
    let whole = end(r);
    let _ = fs::remove_file(&f.state);
    if fs::metadata(&r.file).map_or(0, |m| m.len()) == 0 {
        bail!("{TOOL} saved nothing, see {}", f.log.display());
    }
    if !whole {
        bail!(
            "{TOOL} did not end by itself; {} may be damaged",
            r.file.display()
        );
    }
    let file = if r.gif { gif(&r.file)? } else { r.file.clone() };
    println!("{}", file.display());
    let copied = output::copy_as("text/uri-list", uri(&file).as_bytes());
    if shot::load_env()?.cfg.notify {
        let what = if copied.is_ok() {
            "copied, saved"
        } else {
            "saved"
        };
        crate::cmd::common::notify("record", &format!("{what} {}", file.display()));
    }
    Ok(())
}

fn status(r: Option<&Running>, json: bool) {
    match (r, json) {
        (r, true) => println!(
            "{}",
            serde_json::json!({
                "state": if r.is_some() { "recording" } else { "idle" },
                "since": r.map(|r| r.since),
                "file": r.map(|r| &r.file),
            })
        ),
        (Some(r), false) => println!("recording to {}", r.file.display()),
        (None, false) => println!("idle"),
    }
}

fn go(cli: Cli) -> Result<i32> {
    let f = files()?;
    let r = running(&f);
    let kind = match cli.cmd {
        None | Some(Sub::Region) => Kind::Region,
        Some(Sub::Window { pick }) => Kind::Window { pick },
        Some(Sub::Screen) => Kind::Screen,
        Some(Sub::Status { json }) => {
            status(r.as_ref(), json);
            return Ok(0);
        }
        Some(Sub::Stop | Sub::Cancel) if r.is_none() => {
            eprintln!("record: nothing records");
            return Ok(CANCELLED);
        }
        // Handled below: `r` is there.
        Some(Sub::Stop | Sub::Cancel) => Kind::Region,
    };
    match r {
        Some(r) if matches!(cli.cmd, Some(Sub::Cancel)) => {
            end(&r);
            let _ = fs::remove_file(&f.state);
            fs::remove_file(&r.file)
                .with_context(|| format!("remove {}", r.file.display()))
                .map(|()| 0)
        }
        // The same key again, whatever it started.
        Some(r) => stop(&f, &r).map(|()| 0),
        None => start(&f, kind, &cli.how),
    }
}

pub fn run(args: Vec<String>) -> Result<()> {
    let cli = match Cli::try_parse_from(std::iter::once("record".to_string()).chain(args)) {
        Ok(c) => c,
        Err(err) => {
            err.print()?;
            std::process::exit(if err.use_stderr() { 2 } else { 0 });
        }
    };
    match go(cli) {
        Ok(0) => Ok(()),
        Ok(code) => std::process::exit(code),
        Err(e) => {
            // From a key nobody sees stderr.
            if !std::io::IsTerminal::is_terminal(&std::io::stderr()) {
                crate::cmd::common::notify("record", &format!("{e:#}"));
            }
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_recorder_gets() {
        let f = Path::new("/v/a.mp4");
        let region = Target::Geometry("1,2 3x4".into());
        assert_eq!(
            args(&region, None, None, f).join(" "),
            "-g 1,2 3x4 -x yuv420p -f /v/a.mp4"
        );
        let screen = Target::Output("DP-1".into());
        assert_eq!(
            args(&screen, Some(Encoder::X264), Some("x.monitor"), f).join(" "),
            "-o DP-1 -c libx264 -p preset=veryfast -p crf=20 -x yuv420p --audio=x.monitor -f /v/a.mp4"
        );
        assert!(args(&screen, Some(Encoder::OpenH264), None, f).contains(&"b=12000000".into()));
    }

    #[test]
    fn a_name_is_free_if_the_gif_is_too() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(free(d.path(), "s"), d.path().join("s.mp4"));
        fs::write(d.path().join("s.gif"), "").unwrap();
        fs::write(d.path().join("s-2.mp4"), "").unwrap();
        assert_eq!(free(d.path(), "s"), d.path().join("s-3.mp4"));
    }

    #[test]
    fn a_file_as_an_address() {
        assert_eq!(uri(Path::new("/a b/ü.mp4")), "file:///a%20b/%C3%BC.mp4\r\n");
    }

    #[test]
    fn usage() {
        let parse =
            |a: &[&str]| Cli::try_parse_from(std::iter::once("record").chain(a.iter().copied()));
        assert!(parse(&["window", "--pick", "--sound", "mic"]).is_ok());
        assert!(parse(&["--gif", "screen"]).is_ok());
        assert!(parse(&["--gif", "--sound", "mic"]).is_err());
        for s in [Sound::Off, Sound::System, Sound::Mic] {
            assert_eq!(Sound::parse(s.name()), Some(s));
        }
    }
}
