//! Socket client for `magic palette toggle|show|hide|quit|open|daemon`, with daemon auto-start.
//!
//! Owner: T1.3 (docs/plans/palette-3-plan.md). `magic-palette` is looked up next to the `magic`
//! executable, then on `$PATH`; missing → the install hint (`magic update`, cargo), exit 1.

use std::env;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use palette_core::paths::Paths;
use palette_core::sock::{Cmd, Reply, SendError, send};

use super::Action;

pub const INSTALL_LINE: &str = "magic update   (or: curl -fsSL https://magic.boringdevtools.com/install.sh | sh)\n  from source: cargo install --locked --git https://github.com/boringdevtools/magic magic-palette";

/// How long auto-start waits for the new daemon's socket.
const START_WAIT: Duration = Duration::from_secs(5);

pub fn handles(a: &Action) -> bool {
    to_cmd(a).is_some() || matches!(a, Action::Daemon)
}

fn to_cmd(a: &Action) -> Option<Cmd> {
    Some(match a {
        Action::Toggle => Cmd::Toggle,
        Action::Show => Cmd::Show,
        Action::Hide => Cmd::Hide,
        Action::Quit => Cmd::Quit,
        Action::Open(v) => Cmd::Open(v.clone()),
        // The daemon wants an absolute path; `-` and other odd names fail there.
        Action::Edit { path, title, wait } => Cmd::Edit {
            path: std::path::absolute(path)
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| path.clone()),
            title: title.clone(),
            wait: *wait,
        },
        _ => return None,
    })
}

/// `dir/magic-palette` for `exe_dir` first, then each `$PATH` entry.
pub fn find_binary(exe_dir: Option<&Path>, path_var: Option<&str>) -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "magic-palette.exe"
    } else {
        "magic-palette"
    };
    exe_dir
        .map(Path::to_path_buf)
        .into_iter()
        .chain(
            path_var
                .into_iter()
                .flat_map(|p| env::split_paths(p).collect::<Vec<_>>()),
        )
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

pub fn locate() -> Option<PathBuf> {
    let exe = env::current_exe().ok();
    let dir = exe.as_deref().and_then(Path::parent);
    find_binary(dir, env::var("PATH").ok().as_deref())
}

/// argv after the binary for `magic-palette query` (the text after `--`, so it is never a flag).
pub fn query_argv(
    mode: Option<&str>,
    json: bool,
    plugins: Option<&str>,
    text: &str,
) -> Vec<String> {
    let mut v = vec!["query".to_string()];
    if let Some(m) = mode {
        v.extend(["--mode".to_string(), m.to_string()]);
    }
    if json {
        v.push("--json".into());
    }
    match plugins {
        Some("all") => v.push("--plugins=all".into()),
        Some(_) => v.push("--plugins".into()),
        None => {}
    }
    v.extend(["--".to_string(), text.to_string()]);
    v
}

/// `magic palette demo …`: `magic-palette --mock …` in the foreground (exit code passed on).
pub fn demo(rest: &[String]) -> i32 {
    let Some(bin) = locate() else {
        eprintln!("palette: demo needs magic-palette (beside magic or on PATH): {INSTALL_LINE}");
        return 1;
    };
    match std::process::Command::new(bin)
        .arg("--mock")
        .args(rest)
        .status()
    {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("palette: magic-palette: {e}");
            1
        }
    }
}

/// `magic palette query`: runs `magic-palette query` (the built-in modes live there, not in
/// `magic`); its exit code. No binary = exit 1 with the install line.
pub fn query(mode: Option<&str>, json: bool, plugins: Option<&str>, text: &str) -> i32 {
    let Some(bin) = locate() else {
        eprintln!(
            "palette: query needs magic-palette (beside magic or on PATH); install it with:\n  {INSTALL_LINE}"
        );
        return 1;
    };
    match Command::new(&bin)
        .args(query_argv(mode, json, plugins, text))
        .status()
    {
        Ok(st) => st.code().unwrap_or(1),
        Err(e) => {
            eprintln!("palette: {}: {e}", bin.display());
            1
        }
    }
}

/// Start `magic-palette daemon` detached (own process group, no stdio).
fn spawn_daemon(bin: &Path) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    Command::new(bin)
        .arg("daemon")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map(|_| ())
}

/// Send `cmd`; when no daemon answers, call `start` once and retry until `wait` runs out.
pub fn send_with_start(
    socket: &Path,
    cmd: &Cmd,
    start: &mut dyn FnMut() -> anyhow::Result<()>,
    wait: Duration,
) -> anyhow::Result<Reply> {
    match send(socket, cmd) {
        Err(SendError::NoDaemon) => {}
        other => return Ok(other?),
    }
    start()?;
    let deadline = Instant::now() + wait;
    loop {
        match send(socket, cmd) {
            Err(SendError::NoDaemon) if Instant::now() < deadline => {
                sleep(Duration::from_millis(20));
            }
            Err(SendError::NoDaemon) => {
                anyhow::bail!(
                    "the palette daemon did not come up within {}s",
                    wait.as_secs()
                )
            }
            other => return Ok(other?),
        }
    }
}

/// What [`restart`] did.
#[derive(Debug, PartialEq, Eq)]
pub enum Restarted {
    /// No daemon answered; the next start loads the new config.
    NotRunning,
    Restarted,
}

/// Quit a running daemon and start a fresh one (new plugins load only at daemon start). No daemon
/// = nothing to do. `start` spawns the daemon; the new socket is waited for up to `wait`.
pub fn restart(
    socket: &Path,
    start: &mut dyn FnMut() -> anyhow::Result<()>,
    wait: Duration,
) -> anyhow::Result<Restarted> {
    match send(socket, &Cmd::Quit) {
        Err(SendError::NoDaemon) => return Ok(Restarted::NotRunning),
        Err(e) => return Err(e.into()),
        Ok(Reply::Err(t)) => anyhow::bail!("the daemon refused to quit: {t}"),
        Ok(Reply::Ok) => {}
    }
    let alive = || std::os::unix::net::UnixStream::connect(socket).is_ok();
    let deadline = Instant::now() + wait;
    while alive() {
        if Instant::now() >= deadline {
            anyhow::bail!(
                "the old palette daemon did not exit within {}s",
                wait.as_secs()
            );
        }
        sleep(Duration::from_millis(20));
    }
    start()?;
    let deadline = Instant::now() + wait;
    while !alive() {
        if Instant::now() >= deadline {
            anyhow::bail!(
                "the palette daemon did not come up within {}s",
                wait.as_secs()
            );
        }
        sleep(Duration::from_millis(20));
    }
    Ok(Restarted::Restarted)
}

/// [`restart`] with the real binary lookup and `START_WAIT`.
pub fn restart_daemon(socket: &Path) -> anyhow::Result<Restarted> {
    let mut start = || -> anyhow::Result<()> {
        let Some(bin) = locate() else {
            anyhow::bail!("magic-palette not found; install it with:\n  {INSTALL_LINE}");
        };
        spawn_daemon(&bin).map_err(|e| anyhow::anyhow!("cannot start {}: {e}", bin.display()))
    };
    restart(socket, &mut start, START_WAIT)
}

/// `edit`: like [`send_with_start`], but the reply may take as long as the editor window stays
/// open (`--wait`), so the read has no timeout.
pub fn send_untimed(
    socket: &Path,
    cmd: &Cmd,
    start: &mut dyn FnMut() -> anyhow::Result<()>,
    wait: Duration,
) -> anyhow::Result<Reply> {
    use std::io::{BufRead, BufReader, ErrorKind, Write};
    use std::os::unix::net::UnixStream;
    let gone =
        |e: &std::io::Error| matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused);
    let mut s = match UnixStream::connect(socket) {
        Ok(s) => s,
        Err(e) if gone(&e) => {
            start()?;
            let deadline = Instant::now() + wait;
            loop {
                match UnixStream::connect(socket) {
                    Ok(s) => break s,
                    Err(e) if gone(&e) && Instant::now() < deadline => {
                        sleep(Duration::from_millis(20))
                    }
                    Err(e) if gone(&e) => anyhow::bail!(
                        "the palette daemon did not come up within {}s",
                        wait.as_secs()
                    ),
                    Err(e) => return Err(e.into()),
                }
            }
        }
        Err(e) => return Err(e.into()),
    };
    s.write_all(cmd.line(palette_core::sock::now_ms()).as_bytes())?;
    let mut line = String::new();
    BufReader::new(&s).read_line(&mut line)?;
    if line.is_empty() {
        anyhow::bail!("the daemon closed the connection without a reply");
    }
    Ok(Reply::parse(&line))
}

/// Run a daemon-facing action; the return value is the process exit code.
pub fn run(a: &Action, debug: bool) -> anyhow::Result<i32> {
    if matches!(a, Action::Daemon) {
        let Some(bin) = locate() else {
            eprintln!("palette: magic-palette not found; install it with:\n  {INSTALL_LINE}");
            return Ok(1);
        };
        use std::os::unix::process::CommandExt;
        let e = Command::new(bin).arg("daemon").exec();
        anyhow::bail!("cannot start magic-palette: {e}");
    }
    let Some(cmd) = to_cmd(a) else {
        anyhow::bail!("not a daemon command");
    };
    let socket = Paths::from_env().socket();
    let t0 = Instant::now();
    let mut started = false;
    let mut start = || -> anyhow::Result<()> {
        let Some(bin) = locate() else {
            anyhow::bail!("magic-palette not found; install it with:\n  {INSTALL_LINE}");
        };
        started = true;
        spawn_daemon(&bin).map_err(|e| anyhow::anyhow!("cannot start {}: {e}", bin.display()))
    };
    // `quit` with no daemon running has nothing to start.
    if matches!(cmd, Cmd::Quit) && matches!(send(&socket, &cmd), Err(SendError::NoDaemon)) {
        return Ok(0);
    }
    let sent = if matches!(cmd, Cmd::Edit { .. }) {
        send_untimed(&socket, &cmd, &mut start, START_WAIT)
    } else {
        send_with_start(&socket, &cmd, &mut start, START_WAIT)
    };
    let reply = match sent {
        Ok(r) => r,
        Err(e) => {
            eprintln!("palette: {e}");
            return Ok(1);
        }
    };
    if debug {
        eprintln!(
            "palette: {:?} round trip {:.1} ms{}",
            cmd,
            t0.elapsed().as_secs_f64() * 1000.0,
            if started { " (daemon started)" } else { "" }
        );
    }
    match reply {
        Reply::Ok => Ok(0),
        Reply::Err(t) => {
            eprintln!("palette: {t}");
            Ok(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::os::unix::fs::PermissionsExt;
    use std::thread;

    use palette_core::sock::{Bound, bind, handle};

    use super::*;

    fn serve_once(path: &Path, reply: Reply) -> thread::JoinHandle<Cmd> {
        let Bound::Listener(l) = bind(path).unwrap() else {
            panic!("busy")
        };
        thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut got = None;
            handle(s, |r| {
                got = Some(r.cmd);
                reply
            })
            .unwrap();
            got.unwrap()
        })
    }

    #[test]
    fn query_argv_puts_the_text_after_dashes() {
        assert_eq!(
            query_argv(Some("k"), true, None, "--x 5"),
            ["query", "--mode", "k", "--json", "--", "--x 5"]
        );
        assert_eq!(query_argv(None, false, None, "hi"), ["query", "--", "hi"]);
        assert_eq!(
            query_argv(None, false, Some(""), "hi"),
            ["query", "--plugins", "--", "hi"]
        );
        assert_eq!(
            query_argv(None, false, Some("all"), "hi"),
            ["query", "--plugins=all", "--", "hi"]
        );
    }

    #[test]
    fn find_binary_prefers_exe_dir_then_path() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let c = tempfile::tempdir().unwrap();
        assert_eq!(
            find_binary(Some(a.path()), Some(b.path().to_str().unwrap())),
            None
        );
        for d in [&b, &c] {
            std::fs::write(d.path().join("magic-palette"), "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(
                d.path().join("magic-palette"),
                std::fs::Permissions::from_mode(0o755),
            )
            .unwrap();
        }
        let path = env::join_paths([b.path(), c.path()]).unwrap();
        assert_eq!(
            find_binary(Some(a.path()), path.to_str()),
            Some(b.path().join("magic-palette"))
        );
        std::fs::write(a.path().join("magic-palette"), "").unwrap();
        assert_eq!(
            find_binary(Some(a.path()), path.to_str()),
            Some(a.path().join("magic-palette"))
        );
    }

    #[test]
    fn restart_quits_then_starts_a_new_daemon() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("p.sock");
        let old = serve_once(&p, Reply::Ok);
        let new = std::sync::Mutex::new(None);
        let r = restart(
            &p,
            &mut || {
                *new.lock().unwrap() = Some(serve_once(&p, Reply::Ok));
                Ok(())
            },
            Duration::from_secs(2),
        )
        .unwrap();
        assert_eq!(r, Restarted::Restarted);
        assert_eq!(old.join().unwrap(), Cmd::Quit);
        // the new daemon accepts one connection: the liveness probe, then a command
        assert!(new.lock().unwrap().is_some());
    }

    #[test]
    fn restart_without_a_daemon_does_nothing() {
        let t = tempfile::tempdir().unwrap();
        let r = restart(
            &t.path().join("none.sock"),
            &mut || panic!("must not start"),
            Duration::from_millis(100),
        )
        .unwrap();
        assert_eq!(r, Restarted::NotRunning);
    }

    #[test]
    fn running_daemon_is_not_started() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("p.sock");
        let h = serve_once(&p, Reply::Ok);
        let started = Cell::new(false);
        let r = send_with_start(
            &p,
            &Cmd::Toggle,
            &mut || {
                started.set(true);
                Ok(())
            },
            Duration::from_secs(1),
        )
        .unwrap();
        assert_eq!(r, Reply::Ok);
        assert!(!started.get());
        assert_eq!(h.join().unwrap(), Cmd::Toggle);
    }

    #[test]
    fn edit_wait_reply_outlives_the_socket_timeout() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("p.sock");
        let Bound::Listener(l) = bind(&p).unwrap() else {
            panic!("bind");
        };
        let srv = thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut got = None;
            handle(s, |r| {
                got = Some(r.cmd);
                thread::sleep(Duration::from_millis(2500));
                Reply::Ok
            })
            .unwrap();
            got.unwrap()
        });
        let a = Action::Edit {
            path: "rel/notes.md".into(),
            title: None,
            wait: true,
        };
        let cmd = to_cmd(&a).unwrap();
        let want = env::current_dir().unwrap().join("rel/notes.md");
        assert_eq!(
            cmd,
            Cmd::Edit {
                path: want.display().to_string(),
                title: None,
                wait: true
            }
        );
        let r = send_untimed(&p, &cmd, &mut || panic!("running"), Duration::from_secs(1));
        assert_eq!(r.unwrap(), Reply::Ok);
        assert_eq!(srv.join().unwrap(), cmd);
    }

    #[test]
    fn missing_daemon_is_started_once_then_retried() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("p.sock");
        let p2 = p.clone();
        let handle_slot = std::cell::RefCell::new(None);
        let r = send_with_start(
            &p,
            &Cmd::Open("kaihuman.braindump".into()),
            &mut || {
                // The "daemon" comes up a little later than the spawn returns.
                let p3 = p2.clone();
                *handle_slot.borrow_mut() = Some(thread::spawn(move || {
                    thread::sleep(Duration::from_millis(150));
                    serve_once(&p3, Reply::Ok).join().unwrap()
                }));
                Ok(())
            },
            Duration::from_secs(3),
        )
        .unwrap();
        assert_eq!(r, Reply::Ok);
        let got = handle_slot.borrow_mut().take().unwrap().join().unwrap();
        assert_eq!(got, Cmd::Open("kaihuman.braindump".into()));
    }

    #[test]
    fn daemon_that_never_comes_up_errors() {
        let t = tempfile::tempdir().unwrap();
        let e = send_with_start(
            &t.path().join("p.sock"),
            &Cmd::Show,
            &mut || Ok(()),
            Duration::from_millis(100),
        )
        .unwrap_err();
        assert!(e.to_string().contains("did not come up"), "{e}");
    }

    #[test]
    fn start_failure_is_reported() {
        let t = tempfile::tempdir().unwrap();
        let e = send_with_start(
            &t.path().join("p.sock"),
            &Cmd::Show,
            &mut || anyhow::bail!("magic-palette not found; install it with:\n  {INSTALL_LINE}"),
            Duration::from_secs(1),
        )
        .unwrap_err();
        assert!(
            e.to_string().contains("cargo install --locked --git"),
            "{e}"
        );
    }

    #[test]
    fn daemon_error_reply_comes_back() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("p.sock");
        let h = serve_once(&p, Reply::Err("no such view".into()));
        let r = send_with_start(
            &p,
            &Cmd::Open("a.b".into()),
            &mut || Ok(()),
            Duration::from_secs(1),
        )
        .unwrap();
        assert_eq!(r, Reply::Err("no such view".into()));
        h.join().unwrap();
    }

    #[test]
    fn action_mapping() {
        assert!(
            handles(&Action::Toggle)
                && handles(&Action::Daemon)
                && handles(&Action::Open("a.b".into()))
        );
        assert!(!handles(&Action::PluginList) && !handles(&Action::Help));
    }
}
