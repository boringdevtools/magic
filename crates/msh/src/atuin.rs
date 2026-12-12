//! atuin: recorder thread (`history start`/`end`, Enter never waits on it) and Ctrl-R `search -i`.
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Ctrl-R result: `__atuin_accept__:` prefix = run now, else edit.
#[derive(Debug, PartialEq)]
pub enum Pick {
    Run(String),
    Edit(String),
}

/// atuin's result text (its stderr); `None` when nothing was picked.
pub fn parse_pick(out: &str) -> Option<Pick> {
    let t = out.trim_end_matches('\n');
    match t.strip_prefix("__atuin_accept__:") {
        Some(c) => Some(Pick::Run(c.to_string())),
        None if t.trim().is_empty() => None,
        None => Some(Pick::Edit(t.to_string())),
    }
}

/// `atuin` on `path` (`:`-separated) unless `setting` is `off` or `no_atuin`.
pub fn find(setting: &str, no_atuin: bool, path: &str) -> Option<PathBuf> {
    if no_atuin || setting == "off" {
        return None;
    }
    std::env::split_paths(path)
        .map(|d| d.join("atuin"))
        .find(|p| p.is_file())
}

enum Ev {
    Start(String),
    End(i32, Duration),
}

pub struct Atuin {
    prog: PathBuf,
    tx: Sender<Ev>,
    session: Arc<Mutex<Option<String>>>,
    thread: std::thread::JoinHandle<()>,
}

fn run(prog: &Path, env: &[(String, String)], args: &[&str]) -> Result<String, String> {
    let o = Command::new(prog)
        .args(args)
        .env_clear()
        .envs(env.iter().cloned())
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if !o.status.success() {
        return Err(format!("exit {}", o.status.code().unwrap_or(-1)));
    }
    Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
}

impl Atuin {
    /// Start the recorder thread: `atuin uuid` (session), then one `start`/`end` pair per line. A failing
    /// call prints one warning and disables atuin for the session.
    pub fn start(prog: PathBuf, mut env: Vec<(String, String)>) -> Atuin {
        let (tx, rx) = channel::<Ev>();
        let session = Arc::new(Mutex::new(None));
        let (p, sess) = (prog.clone(), session.clone());
        let thread = std::thread::spawn(move || {
            let fail = |what: &str, e: String| {
                eprintln!("\r\nmsh: atuin {what}: {e}; atuin disabled for this session\r");
            };
            let id = match run(&p, &env, &["uuid"]) {
                Ok(id) => id,
                Err(e) => return fail("uuid", e),
            };
            env.retain(|(k, _)| k != "ATUIN_SESSION");
            env.push(("ATUIN_SESSION".into(), id.clone()));
            *sess.lock().unwrap_or_else(|e| e.into_inner()) = Some(id);
            let mut hist = None;
            while let Ok(ev) = rx.recv() {
                match ev {
                    Ev::Start(cmd) => match run(&p, &env, &["history", "start", "--", &cmd]) {
                        Ok(h) => hist = Some(h),
                        Err(e) => return fail("history start", e),
                    },
                    Ev::End(st, d) => {
                        let Some(h) = hist.take().filter(|h| !h.is_empty()) else {
                            continue;
                        };
                        let (st, d) = (st.to_string(), format!("--duration={}", d.as_nanos()));
                        let args = ["history", "end", "--exit", &st, &d, "--", &h];
                        if let Err(e) = run(&p, &env, &args) {
                            return fail("history end", e);
                        }
                    }
                }
            }
        });
        Atuin {
            prog,
            tx,
            session,
            thread,
        }
    }

    /// Queue `history start` (never blocks).
    pub fn begin(&self, cmd: &str) {
        let _ = self.tx.send(Ev::Start(cmd.to_string()));
    }

    pub fn end(&self, status: i32, d: Duration) {
        let _ = self.tx.send(Ev::End(status, d));
    }

    /// At exit: let the queued `history end` run, waiting at most `max`.
    pub fn finish(self, max: Duration) {
        drop(self.tx);
        let t0 = std::time::Instant::now();
        while !self.thread.is_finished() && t0.elapsed() < max {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The `ATUIN_SESSION` id once `atuin uuid` answered.
    pub fn session(&self) -> Option<String> {
        self.session.lock().ok()?.clone()
    }

    /// Ctrl-R: `atuin search -i -- <query>` on the tty; the pick comes on its stderr (bash convention).
    pub fn search<'a>(
        &self,
        query: &str,
        env: impl Iterator<Item = (&'a String, &'a String)>,
    ) -> Option<Pick> {
        let mut c = Command::new(&self.prog);
        c.args(["search", "-i", "--", query])
            .env_clear()
            .envs(env)
            .env("ATUIN_SHELL_BASH", "t")
            .env("ATUIN_LOG", "error")
            .stderr(Stdio::piped());
        if let Some(s) = self.session() {
            c.env("ATUIN_SESSION", s);
        }
        let mut ch = c.spawn().ok()?;
        let mut out = String::new();
        let read = ch.stderr.take().map(|mut e| e.read_to_string(&mut out));
        let _ = ch.wait();
        read?.ok()?;
        parse_pick(&out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks() {
        assert_eq!(
            parse_pick("__atuin_accept__:echo hi\n"),
            Some(Pick::Run("echo hi".into()))
        );
        assert_eq!(parse_pick("ls -l\n"), Some(Pick::Edit("ls -l".into())));
        assert_eq!(parse_pick("\n"), None);
    }

    #[test]
    fn find_respects_switches() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("atuin"), "").unwrap();
        let p = d.path().to_str().unwrap();
        assert_eq!(find("auto", false, p), Some(d.path().join("atuin")));
        assert_eq!(find("off", false, p), None);
        assert_eq!(find("auto", true, p), None);
        assert_eq!(find("auto", false, "/nonexistent"), None);
    }
}
