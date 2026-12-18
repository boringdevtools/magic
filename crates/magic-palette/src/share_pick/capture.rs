//! Preview capture (plan D2/D3): `hyprctl` lookup and `grim` previews on worker threads, each
//! child with a kill limit, a `Wake` per result. The UI thread never runs a child.

use super::model::{Target, Tile, preview_argv};
use crate::shell::Wake;
use magic_sys::wm::{self, Client, Monitor};
use std::ffi::OsString;
use std::io::Read;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Worker threads (plan D3).
pub const WORKERS: usize = 4;
/// Kill limit per grim / hyprctl child.
pub const LIMIT: Duration = Duration::from_secs(2);

/// Programs to run (tests point these at fakes; no PATH games).
#[derive(Debug, Clone)]
pub struct Tools {
    pub grim: OsString,
    pub hyprctl: OsString,
}

impl Default for Tools {
    fn default() -> Self {
        Tools {
            grim: "grim".into(),
            hyprctl: "hyprctl".into(),
        }
    }
}

/// Temp dir 0700, removed on drop.
#[derive(Debug)]
pub struct TmpDir(PathBuf);

impl TmpDir {
    /// Under `$XDG_RUNTIME_DIR` (else the system temp dir).
    pub fn new() -> std::io::Result<Self> {
        let base = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
            .unwrap_or_else(std::env::temp_dir);
        Self::new_in(&base)
    }

    pub fn new_in(base: &Path) -> std::io::Result<Self> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let mut last = None;
        for n in 0..100u32 {
            let p = base.join(format!(
                "magic-share-pick-{}-{:x}",
                std::process::id(),
                nanos.wrapping_add(n.wrapping_mul(7919))
            ));
            match std::fs::DirBuilder::new().mode(0o700).create(&p) {
                Ok(()) => return Ok(TmpDir(p)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last = Some(e),
                Err(e) => return Err(e),
            }
        }
        Err(last.unwrap_or_else(|| std::io::Error::other("no free temp dir name")))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TmpDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Run a child with a kill limit; `Some(stdout)` when it exited 0 in time.
fn run_limited(prog: &OsString, args: &[&str], limit: Duration) -> Option<String> {
    run_output(prog, args, limit)
        .filter(|(ok, _, _)| *ok)
        .map(|(_, out, _)| out)
}

/// Like `run_limited` but keeps both streams of any exit (`grim -h` may exit 1):
/// `(exited 0, stdout, stderr)`.
fn run_output(prog: &OsString, args: &[&str], limit: Duration) -> Option<(bool, String, String)> {
    let mut child = Command::new(prog)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let out = child.stdout.take().map(drain);
    let err = child.stderr.take().map(drain);
    let ok = wait_limited(&mut child, limit);
    let get = |r: Option<std::thread::JoinHandle<String>>| {
        r.and_then(|r| r.join().ok()).unwrap_or_default()
    };
    Some((ok, get(out), get(err)))
}

fn drain(mut r: impl Read + Send + 'static) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = r.by_ref().take(1 << 22).read_to_end(&mut b);
        String::from_utf8_lossy(&b).into_owned()
    })
}

/// True when the child exited 0 before `limit` (else it is killed and reaped).
fn wait_limited(child: &mut std::process::Child, limit: Duration) -> bool {
    let t0 = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(st)) => return st.success(),
            Ok(None) if t0.elapsed() < limit => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

/// Answer of [`lookup`].
#[derive(Debug, Clone, Default)]
pub struct Lookup {
    pub clients: Vec<Client>,
    pub monitors: Vec<Monitor>,
    /// `grim -h` lists `-T`.
    pub grim_t: bool,
}

/// `hyprctl clients -j`, `monitors -j` and the `grim -T` probe on one thread. A failing tool
/// gives an empty answer, never an error.
pub fn lookup(tools: Tools, wake: Arc<dyn Wake>) -> Receiver<Lookup> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let json = |arg: &str| run_limited(&tools.hyprctl, &[arg, "-j"], LIMIT);
        let clients = json("clients")
            .and_then(|j| wm::parse_hypr_clients(&j).ok())
            .unwrap_or_default();
        let monitors = json("monitors")
            .and_then(|j| wm::parse_hypr_monitors(&j).ok())
            .unwrap_or_default();
        // grim -h prints to stderr or stdout, with exit 0 or 1: check both.
        let grim_t = run_output(&tools.grim, &["-h"], LIMIT)
            .is_some_and(|(_, o, e)| wm::grim_help_has_t(&o) || wm::grim_help_has_t(&e));
        let _ = tx.send(Lookup {
            clients,
            monitors,
            grim_t,
        });
        wake.wake();
    });
    rx
}

/// One preview to take.
#[derive(Debug, Clone)]
pub struct Job {
    pub tile: Tile,
    pub target: Target,
    pub scale: f64,
}

/// One finished preview: `path` is `None` when grim failed, timed out or wrote nothing (the
/// tile keeps its monogram, no error row).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Done {
    pub tile: Tile,
    pub path: Option<PathBuf>,
}

/// Worker pool: `submit` never blocks; results come back through `try_recv`.
pub struct Pool {
    jobs: Option<Sender<(usize, Job)>>,
    done: Receiver<Done>,
    next: usize,
    threads: Vec<std::thread::JoinHandle<()>>,
}

impl Pool {
    pub fn new(
        tools: Tools,
        dir: PathBuf,
        limit: Duration,
        workers: usize,
        wake: Arc<dyn Wake>,
    ) -> Pool {
        let (jtx, jrx) = mpsc::channel::<(usize, Job)>();
        let (dtx, drx) = mpsc::channel();
        let jrx = Arc::new(Mutex::new(jrx));
        let threads = (0..workers.max(1))
            .map(|_| {
                let (jrx, dtx, wake) = (jrx.clone(), dtx.clone(), wake.clone());
                let (tools, dir) = (tools.clone(), dir.clone());
                std::thread::spawn(move || {
                    loop {
                        let next = jrx.lock().ok().and_then(|r| r.recv().ok());
                        let Some((n, job)) = next else { return };
                        let path = capture(&tools, &dir, n, &job, limit);
                        let _ = dtx.send(Done {
                            tile: job.tile,
                            path,
                        });
                        wake.wake();
                    }
                })
            })
            .collect();
        Pool {
            jobs: Some(jtx),
            done: drx,
            next: 0,
            threads,
        }
    }

    pub fn submit(&mut self, job: Job) {
        self.next += 1;
        if let Some(tx) = &self.jobs {
            let _ = tx.send((self.next, job));
        }
    }

    pub fn try_recv(&self) -> Option<Done> {
        self.done.try_recv().ok()
    }
}

impl Drop for Pool {
    /// Closes the queue; workers finish their current child (killed within the limit) detached.
    fn drop(&mut self) {
        self.jobs = None;
        self.threads.clear();
    }
}

fn capture(tools: &Tools, dir: &Path, n: usize, job: &Job, limit: Duration) -> Option<PathBuf> {
    let out = dir.join(format!("{n}.png"));
    let argv = preview_argv(&job.target, job.scale, &out);
    let mut child = Command::new(&tools.grim)
        .args(&argv)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let ok = wait_limited(&mut child, limit);
    let size = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
    if ok && size > 0 {
        Some(out)
    } else {
        let _ = std::fs::remove_file(&out);
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(&self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn script(dir: &Path, name: &str, body: &str) -> OsString {
        let p = dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p.into_os_string()
    }

    fn job(id: u32) -> Job {
        Job {
            tile: Tile::Win(id),
            target: Target::Toplevel(format!("s{id}")),
            scale: 0.25,
        }
    }

    fn wait_done(p: &Pool, n: usize, max: Duration) -> Vec<Done> {
        let t0 = Instant::now();
        let mut v = Vec::new();
        while v.len() < n && t0.elapsed() < max {
            match p.try_recv() {
                Some(d) => v.push(d),
                None => std::thread::sleep(Duration::from_millis(5)),
            }
        }
        v
    }

    const WRITE_LAST: &str = r#"for a; do last=$a; done; printf PNG > "$last""#;

    #[test]
    fn pool_writes_previews_and_wakes() {
        let d = tempfile::tempdir().unwrap();
        let wake = Arc::new(Count(AtomicUsize::new(0)));
        let tools = Tools {
            grim: script(d.path(), "grim", WRITE_LAST),
            hyprctl: "hyprctl".into(),
        };
        let mut p = Pool::new(tools, d.path().into(), LIMIT, 2, wake.clone());
        for i in 1..=3 {
            p.submit(job(i));
        }
        let got = wait_done(&p, 3, Duration::from_secs(5));
        assert_eq!(got.len(), 3);
        for g in &got {
            let f = g.path.as_ref().unwrap();
            assert_eq!(std::fs::read(f).unwrap(), b"PNG");
        }
        assert_eq!(wake.0.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn failing_grim_gives_no_image() {
        let d = tempfile::tempdir().unwrap();
        let tools = Tools {
            grim: script(d.path(), "grim", "echo boom >&2; exit 1"),
            hyprctl: "hyprctl".into(),
        };
        let mut p = Pool::new(tools, d.path().into(), LIMIT, 1, Arc::new(Count(0.into())));
        p.submit(job(1));
        let got = wait_done(&p, 1, Duration::from_secs(5));
        assert_eq!(
            got,
            vec![Done {
                tile: Tile::Win(1),
                path: None
            }]
        );
        // exit 0 but nothing written is also "no image"
        let tools = Tools {
            grim: script(d.path(), "grim0", "exit 0"),
            hyprctl: "hyprctl".into(),
        };
        let mut p = Pool::new(tools, d.path().into(), LIMIT, 1, Arc::new(Count(0.into())));
        p.submit(job(2));
        assert_eq!(wait_done(&p, 1, Duration::from_secs(5))[0].path, None);
        // missing program
        let tools = Tools {
            grim: d.path().join("nope").into_os_string(),
            hyprctl: "hyprctl".into(),
        };
        let mut p = Pool::new(tools, d.path().into(), LIMIT, 1, Arc::new(Count(0.into())));
        p.submit(job(3));
        assert_eq!(wait_done(&p, 1, Duration::from_secs(5))[0].path, None);
    }

    #[test]
    fn slow_grim_is_killed_and_submit_never_blocks() {
        let d = tempfile::tempdir().unwrap();
        let tools = Tools {
            grim: script(d.path(), "grim", "exec sleep 5"),
            hyprctl: "hyprctl".into(),
        };
        let mut p = Pool::new(
            tools,
            d.path().into(),
            Duration::from_millis(200),
            1,
            Arc::new(Count(0.into())),
        );
        let t0 = Instant::now();
        p.submit(job(1));
        p.submit(job(2));
        assert!(t0.elapsed() < Duration::from_millis(100));
        assert_eq!(p.try_recv(), None); // nothing yet: the UI model keeps answering
        let got = wait_done(&p, 2, Duration::from_secs(4));
        assert_eq!(got.len(), 2);
        assert!(got.iter().all(|g| g.path.is_none()));
        assert!(t0.elapsed() < Duration::from_secs(4));
    }

    #[test]
    fn lookup_reads_hyprctl_and_probes_grim() {
        let d = tempfile::tempdir().unwrap();
        let hyprctl = script(
            d.path(),
            "hyprctl",
            r#"case "$1" in
clients) echo '[{"address":"0x10","title":"a","class":"kitty","at":[0,0],"size":[10,10],"stableId":"abc"}]';;
monitors) echo '[{"name":"DP-1","x":0,"y":0,"width":1920,"height":1080,"scale":1.0,"focused":true,"transform":0}]';;
esac"#,
        );
        let grim = script(
            d.path(),
            "grim",
            "echo '  -T <toplevel>  capture a toplevel'",
        );
        let wake = Arc::new(Count(AtomicUsize::new(0)));
        let rx = lookup(Tools { grim, hyprctl }, wake.clone());
        let l = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(l.clients.len(), 1);
        assert_eq!(l.clients[0].toplevel.as_deref(), Some("abc"));
        assert_eq!(l.monitors.len(), 1);
        assert!(l.grim_t);
        // The wake follows the send: wait for it (race fixed).
        let t0 = Instant::now();
        while wake.0.load(Ordering::SeqCst) == 0 && t0.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(wake.0.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn lookup_with_failing_tools_is_empty() {
        let d = tempfile::tempdir().unwrap();
        let tools = Tools {
            grim: script(d.path(), "grim", "exit 1"),
            hyprctl: script(d.path(), "hyprctl", "echo not json; exit 1"),
        };
        let rx = lookup(tools, Arc::new(Count(0.into())));
        let l = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(l.clients.is_empty() && l.monitors.is_empty() && !l.grim_t);
    }

    #[test]
    fn lookup_ignores_hyprctl_stderr_and_reads_grim_stderr() {
        let d = tempfile::tempdir().unwrap();
        let tools = Tools {
            grim: script(d.path(), "grim", "echo '  -T <toplevel>  x' >&2; exit 1"),
            hyprctl: script(
                d.path(),
                "hyprctl",
                r#"echo 'warn: noise' >&2; case "$1" in clients) echo '[]';; monitors) echo '[]';; esac"#,
            ),
        };
        let rx = lookup(tools, Arc::new(Count(0.into())));
        let l = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(l.grim_t);
        // stderr noise must not corrupt the JSON (an empty array parses; noise + [] would not)
        let (ok, out, err) = run_output(
            &script(d.path(), "h2", "echo err >&2; echo '[]'"),
            &[],
            LIMIT,
        )
        .unwrap();
        assert!(ok);
        assert_eq!((out.trim(), err.trim()), ("[]", "err"));
    }

    #[test]
    fn tmpdir_survives_a_leftover_dir() {
        let d = tempfile::tempdir().unwrap();
        let a = TmpDir::new_in(d.path()).unwrap();
        let b = TmpDir::new_in(d.path()).unwrap();
        assert_ne!(a.path(), b.path());
        let leftover = d
            .path()
            .join(format!("magic-share-pick-{}", std::process::id()));
        std::fs::create_dir(&leftover).unwrap();
        assert!(TmpDir::new_in(d.path()).is_ok());
    }

    #[test]
    fn tmpdir_is_private_and_removed() {
        let d = tempfile::tempdir().unwrap();
        let t = TmpDir::new_in(d.path()).unwrap();
        let p = t.path().to_path_buf();
        let mode = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        drop(t);
        assert!(!p.exists());
    }
}
