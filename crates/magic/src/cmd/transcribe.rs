//! `magic transcribe` (`tx`): toggle local whisper.cpp dictation. `start` records with
//! parecord/pw-record, `stop` transcribes with whisper-cli, copies (wl-copy) and types (wtype).

pub(crate) mod config;
pub(crate) mod state;

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};
use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use state::{Phase, Recorder, StateFile};
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Exit code for "nothing to stop" and "no speech".
const NOTHING: i32 = 3;
const TAG: &str = "string:x-dunst-stack-tag:whisper-recording";

#[derive(Parser)]
#[command(
    name = "magic transcribe",
    about = "Local dictation with whisper.cpp (alias: tx). Default: toggle",
    after_help = "Config: $XDG_CONFIG_HOME/magic/transcribe.toml (`magic transcribe config --init`).\nExit: 0 ok, 1 error, 2 usage, 3 nothing to stop / no speech."
)]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Sub>,
    #[command(flatten)]
    opts: Opts,
}

#[derive(Subcommand)]
enum Sub {
    /// Start recording, or stop and transcribe if already recording
    Toggle,
    /// Start recording
    Start,
    /// Stop recording, transcribe, copy and type
    Stop,
    /// Stop recording and throw the audio away
    Cancel,
    /// Show idle, recording or transcribing
    Status,
    /// Show the effective config; --init writes a commented one
    Config {
        #[arg(long)]
        init: bool,
    },
}

#[derive(Args, Clone, Default)]
struct Opts {
    /// Do not type the text
    #[arg(long, global = true)]
    no_type: bool,
    /// Do not copy the text
    #[arg(long, global = true)]
    no_copy: bool,
    /// JSON output (status, stop)
    #[arg(long, global = true)]
    json: bool,
    /// Desktop notifications (default: on when stdout or stderr is not a terminal)
    #[arg(long, global = true, overrides_with = "no_notify")]
    notify: bool,
    /// No desktop notifications
    #[arg(long, global = true)]
    no_notify: bool,
}

impl Opts {
    fn notify(&self) -> bool {
        match (self.notify, self.no_notify) {
            (true, _) => true,
            (_, true) => false,
            _ => !(std::io::stdout().is_terminal() && std::io::stderr().is_terminal()),
        }
    }
}

struct Env {
    cfg: config::Config,
    cfg_path: PathBuf,
    paths: config::Paths,
    dir: PathBuf,
}

impl Env {
    fn pid(&self) -> PathBuf {
        self.dir.join("pid")
    }
    fn wav(&self) -> PathBuf {
        self.dir.join("recording.wav")
    }
    fn state(&self) -> PathBuf {
        self.dir.join("state.json")
    }
}

/// `$XDG_RUNTIME_DIR/magic/<tool>`, else `/tmp/magic-<uid>/<tool>` (must be ours, 0700).
pub(crate) fn runtime_dir(xdg: Option<&str>, uid: u32, tool: &str) -> PathBuf {
    match xdg {
        Some(x) if !x.is_empty() => Path::new(x).join("magic").join(tool),
        _ => PathBuf::from(format!("/tmp/magic-{uid}/{tool}")),
    }
}

pub(crate) fn ensure_private(dir: &Path, uid: u32) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .with_context(|| format!("create {}", dir.display()))?;
    let m = std::fs::metadata(dir)?;
    if m.uid() != uid {
        bail!("{} is not owned by you", dir.display());
    }
    if m.permissions().mode() & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn load_env() -> Result<Env> {
    let home = std::env::var("HOME").context("HOME is not set")?;
    let cfg_path = config::path(
        std::env::var("XDG_CONFIG_HOME").ok().as_deref(),
        Path::new(&home),
    );
    let cfg = match std::fs::read_to_string(&cfg_path) {
        Ok(t) => {
            let (c, bad) = config::parse(&t);
            for b in bad {
                eprintln!("transcribe: {b}");
            }
            c
        }
        Err(_) => config::Config::default(),
    };
    let uid = nix::unistd::getuid().as_raw();
    let dir = runtime_dir(
        std::env::var("XDG_RUNTIME_DIR").ok().as_deref(),
        uid,
        "transcribe",
    );
    let paths = config::resolve(&cfg, &home);
    Ok(Env {
        cfg,
        cfg_path,
        paths,
        dir,
    })
}

pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub(crate) fn alive(pid: u32) -> bool {
    if kill(Pid::from_raw(pid as i32), None).is_err() {
        return false;
    }
    // A zombie still answers signal 0.
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(s) => s.rsplit(')').next().and_then(|r| r.trim().chars().next()) != Some('Z'),
        Err(_) => true,
    }
}

fn read_pid(e: &Env) -> Option<u32> {
    std::fs::read_to_string(e.pid()).ok()?.trim().parse().ok()
}

fn read_state(e: &Env) -> Option<StateFile> {
    StateFile::parse(&std::fs::read_to_string(e.state()).ok()?)
}

fn write_state(e: &Env, s: &StateFile) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(&e.dir)?;
    tmp.write_all(s.to_json().as_bytes())?;
    tmp.persist(e.state())?;
    Ok(())
}

fn phase(e: &Env) -> (Phase, Option<u64>) {
    let st = read_state(e);
    let rec = read_pid(e).is_some_and(alive);
    state::derive(rec, st.as_ref(), &alive)
}

fn notify(on: bool, msg: &str) {
    if on && crate::cmd::common::have("notify-send") {
        let _ = Command::new("notify-send")
            .args(["-h", TAG, "-t", "3000", "magic transcribe", msg])
            .stdin(Stdio::null())
            .status();
    }
}

fn recorder(e: &Env) -> Result<Recorder, String> {
    state::choose_recorder(e.cfg.recorder, &crate::cmd::common::have)
}

fn problem(e: &Env) -> Option<String> {
    state::problem(
        &recorder(e),
        e.paths.whisper_cli.is_file(),
        &e.paths.whisper_cli,
        e.paths.model.is_file(),
        &e.paths.model,
    )
}

fn start(e: &Env, o: &Opts) -> Result<()> {
    if let (Phase::Recording | Phase::Transcribing, _) = phase(e) {
        bail!("already recording or transcribing");
    }
    if let Some(p) = problem(e) {
        bail!("{p}");
    }
    let rec = recorder(e).map_err(anyhow::Error::msg)?;
    ensure_private(&e.dir, nix::unistd::getuid().as_raw())?;
    let wav = e.wav();
    let _ = std::fs::remove_file(&wav);
    let mut child = {
        use std::os::unix::process::CommandExt;
        Command::new(rec.bin())
            .args(rec.args(&wav))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .with_context(|| format!("run {}", rec.bin()))?
    };
    std::thread::sleep(Duration::from_millis(150));
    if let Some(st) = child.try_wait()? {
        bail!("{} exited at once ({st})", rec.bin());
    }
    std::fs::write(e.pid(), child.id().to_string())?;
    write_state(
        e,
        &StateFile {
            state: "recording".into(),
            since: Some(now()),
            pid: None,
        },
    )?;
    notify(o.notify(), "Recording…");
    Ok(())
}

/// Stop the recorder (SIGINT so it finalizes the file), wait, then SIGKILL if it hangs.
fn stop_recorder(pid: u32) {
    let p = Pid::from_raw(pid as i32);
    let _ = kill(p, Signal::SIGINT);
    for _ in 0..40 {
        if !alive(pid) {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = kill(p, Signal::SIGKILL);
    std::thread::sleep(Duration::from_millis(50));
}

fn cleanup(e: &Env) {
    for f in [e.pid(), e.state(), e.wav()] {
        let _ = std::fs::remove_file(f);
    }
}

fn recording_pid(e: &Env) -> Option<u32> {
    read_pid(e).filter(|p| alive(*p))
}

fn cancel(e: &Env, o: &Opts) -> Result<i32> {
    let Some(pid) = recording_pid(e) else {
        cleanup(e);
        eprintln!("transcribe: nothing to cancel");
        return Ok(NOTHING);
    };
    stop_recorder(pid);
    cleanup(e);
    notify(o.notify(), "Recording cancelled");
    Ok(0)
}

fn whisper(e: &Env) -> Result<String> {
    let mut cmd = Command::new(&e.paths.whisper_cli);
    cmd.arg("-m")
        .arg(&e.paths.model)
        .arg("-f")
        .arg(e.wav())
        .arg("-nt");
    if let Some(l) = &e.cfg.language {
        cmd.args(["-l", l]);
    }
    if let Some(t) = e.cfg.threads {
        cmd.args(["-t", &t.to_string()]);
    }
    let out = cmd
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .with_context(|| format!("run {}", e.paths.whisper_cli.display()))?;
    if !out.status.success() {
        bail!("whisper-cli failed ({})", out.status);
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn copy_text(text: &str) -> bool {
    let Ok(mut c) = Command::new("wl-copy")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    if let Some(mut i) = c.stdin.take() {
        let _ = i.write_all(text.as_bytes());
    }
    c.wait().is_ok_and(|s| s.success())
}

fn type_text(text: &str) -> bool {
    Command::new("wtype")
        .args(["-d", "5", "-s", "50", "--", text])
        .stdin(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn stop(e: &Env, o: &Opts) -> Result<i32> {
    let Some(pid) = recording_pid(e) else {
        cleanup(e);
        eprintln!("transcribe: not recording");
        return Ok(NOTHING);
    };
    stop_recorder(pid);
    let _ = std::fs::remove_file(e.pid());
    let _ = write_state(
        e,
        &StateFile {
            state: "transcribing".into(),
            since: Some(now()),
            pid: Some(std::process::id()),
        },
    );
    notify(o.notify(), "Transcribing…");
    let raw = if e.wav().is_file() {
        whisper(e)
    } else {
        Err(anyhow::anyhow!("recorder wrote no audio file"))
    };
    cleanup(e);
    let text = state::clean_transcript(&raw?);
    if text.is_empty() {
        notify(o.notify(), "No speech detected");
        eprintln!("transcribe: no speech detected");
        if o.json {
            println!("{}", state::stop_json("", false, false));
        }
        return Ok(NOTHING);
    }
    let copied = e.cfg.copy && !o.no_copy && {
        let ok = copy_text(&text);
        if !ok {
            eprintln!("transcribe: wl-copy failed");
        }
        ok
    };
    let typed = e.cfg.type_text && !o.no_type && {
        let ok = type_text(&text);
        if !ok {
            eprintln!("transcribe: wtype failed");
        }
        ok
    };
    if o.json {
        println!("{}", state::stop_json(&text, typed, copied));
    } else {
        println!("{text}");
    }
    Ok(0)
}

fn status(e: &Env, o: &Opts) -> Result<()> {
    let (ph, since) = phase(e);
    if ph == Phase::Idle {
        // Stale files from a crashed run.
        let _ = std::fs::remove_file(e.pid());
    }
    let prob = problem(e);
    if o.json {
        println!(
            "{}",
            state::status_json(ph, since, &e.paths.model, prob.as_deref())
        );
    } else {
        println!("{}", ph.name());
        if let Some(p) = prob {
            eprintln!("transcribe: {p}");
        }
    }
    Ok(())
}

fn do_config(e: &Env, init: bool) -> Result<()> {
    if init {
        if e.cfg_path.exists() {
            bail!("{} exists, not overwriting", e.cfg_path.display());
        }
        if let Some(d) = e.cfg_path.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(&e.cfg_path, config::TEMPLATE)?;
        eprintln!("transcribe: wrote {}", e.cfg_path.display());
        return Ok(());
    }
    let c = &e.cfg;
    println!("# {}", e.cfg_path.display());
    println!("whisper_dir = {:?}\nmodel = {:?}", c.whisper_dir, c.model);
    println!(
        "recorder = {:?}",
        match c.recorder {
            config::RecorderPref::Auto => "auto",
            config::RecorderPref::Parecord => "parecord",
            config::RecorderPref::PwRecord => "pw-record",
        }
    );
    if let Some(l) = &c.language {
        println!("language = {l:?}");
    }
    if let Some(t) = c.threads {
        println!("threads = {t}");
    }
    println!("type = {}\ncopy = {}", c.type_text, c.copy);
    Ok(())
}

/// What `magic doctor` needs.
pub(crate) struct Facts {
    pub whisper_cli: PathBuf,
    pub cli_ok: bool,
    pub model: PathBuf,
    pub model_ok: bool,
    pub recorder: Result<&'static str, String>,
}

pub(crate) fn facts() -> Option<Facts> {
    let e = load_env().ok()?;
    Some(Facts {
        cli_ok: e.paths.whisper_cli.is_file(),
        model_ok: e.paths.model.is_file(),
        recorder: recorder(&e).map(Recorder::bin),
        whisper_cli: e.paths.whisper_cli,
        model: e.paths.model,
    })
}

pub fn run(args: Vec<String>) -> Result<()> {
    let cli = match Cli::try_parse_from(std::iter::once("transcribe".to_string()).chain(args)) {
        Ok(c) => c,
        Err(err) => {
            use clap::error::ErrorKind::{DisplayHelp, DisplayVersion};
            let ok = matches!(err.kind(), DisplayHelp | DisplayVersion);
            err.print()?;
            if ok {
                return Ok(());
            }
            std::process::exit(2);
        }
    };
    let e = load_env()?;
    let o = &cli.opts;
    let code = match cli.cmd.unwrap_or(Sub::Toggle) {
        Sub::Config { init } => return do_config(&e, init),
        Sub::Status => return status(&e, o),
        Sub::Start => return start(&e, o),
        Sub::Stop => stop(&e, o)?,
        Sub::Cancel => cancel(&e, o)?,
        Sub::Toggle => match phase(&e).0 {
            Phase::Recording => stop(&e, o)?,
            _ => return start(&e, o),
        },
    };
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(a: &[&str]) -> Cli {
        Cli::try_parse_from(std::iter::once("transcribe").chain(a.iter().copied())).unwrap()
    }

    #[test]
    fn cli_shapes() {
        assert!(parse(&[]).cmd.is_none());
        assert!(matches!(parse(&["stop", "--json"]).cmd, Some(Sub::Stop)));
        let c = parse(&["--no-type", "--no-copy", "toggle", "--no-notify"]);
        assert!(c.opts.no_type && c.opts.no_copy && !c.opts.notify());
        assert!(parse(&["start", "--notify"]).opts.notify());
        assert!(matches!(
            parse(&["config", "--init"]).cmd,
            Some(Sub::Config { init: true })
        ));
        assert!(Cli::try_parse_from(["transcribe", "nope"]).is_err());
    }

    #[test]
    fn runtime_dirs() {
        assert_eq!(
            runtime_dir(Some("/run/user/1"), 1, "transcribe"),
            Path::new("/run/user/1/magic/transcribe")
        );
        assert_eq!(
            runtime_dir(None, 7, "transcribe"),
            Path::new("/tmp/magic-7/transcribe")
        );
        assert_eq!(
            runtime_dir(Some(""), 7, "transcribe"),
            Path::new("/tmp/magic-7/transcribe")
        );
    }
}
