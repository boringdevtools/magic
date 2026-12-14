//! Editor window on both shells: `$VISUAL` / `$EDITOR` in a terminal (T0.4 decision, spike
//! section 4), not a Blitz toplevel. The terminal gets the manifest title (e.g.
//! `kaihuman-braindump`, so existing WM float rules match) and edits a host-owned file
//! ([`crate::ui::editor::file_for`]); a watcher thread polls it (200 ms, mtime + size, then the
//! text) and reports debounced `changed` and the final `hidden` through a channel + [`Wake`].
//!
//! [`Shell::open_toplevel`](super::Shell::open_toplevel) has no file or editor in its frozen
//! [`Toplevel`] spec, so on the real shells it only records the spec (this module's
//! [`open`] / [`close`]); the app starts the editor with [`EditorWindow::open`].
//! Owner: T3.3 (docs/plans/palette-3-plan.md).

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result, anyhow};

use super::{Toplevel, Wake};
use crate::ui::editor::{Out, Push, Session};

/// File poll interval.
pub const POLL: Duration = Duration::from_millis(200);

/// Shell hook (no window of our own): accepted, nothing to map.
pub fn open(_spec: &Toplevel) -> Result<()> {
    Ok(())
}

/// Shell hook: the editor process is owned by [`EditorWindow`].
pub fn close() {}

/// `$VISUAL`, else `$EDITOR`, else `vi` (empty values skipped).
pub fn editor_command(visual: Option<&str>, editor: Option<&str>) -> String {
    [visual, editor]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|s| !s.is_empty())
        .unwrap_or("vi")
        .to_string()
}

/// Terminal argv for the editor: `term [title/size flags] [exec flag] sh -c 'exec EDITOR "$1"'
/// magic-palette FILE`. The editor string is shell words (e.g. `code -w`), as in git.
pub fn editor_argv(term: &[String], spec: &Toplevel, editor: &str, file: &Path) -> Vec<String> {
    let Some(first) = term.first() else {
        return Vec::new();
    };
    let base = first.rsplit('/').next().unwrap_or(first).to_string();
    let t = &spec.title;
    let (w, h) = (spec.width, spec.height);
    let mut v = term.to_vec();
    let extra: Vec<String> = match base.as_str() {
        "foot" => vec![
            format!("--title={t}"),
            format!("--app-id={t}"),
            format!("--window-size-pixels={w}x{h}"),
        ],
        "kitty" => vec![
            "--title".into(),
            t.clone(),
            "--class".into(),
            t.clone(),
            "-o".into(),
            format!("initial_window_width={w}"),
            "-o".into(),
            format!("initial_window_height={h}"),
        ],
        // Without this ghostty may hand the window to a running instance and exit at once,
        // which would read as "editor closed".
        "ghostty" => vec![format!("--title={t}"), "--gtk-single-instance=false".into()],
        "alacritty" => vec!["--title".into(), t.clone(), "--class".into(), t.clone()],
        "wezterm" => vec![],
        "gnome-terminal" => vec!["--wait".into(), format!("--title={t}")],
        "konsole" => vec!["--nofork".into()],
        _ => vec!["-T".into(), t.clone()],
    };
    v.extend(extra);
    v.extend(
        match base.as_str() {
            "foot" | "kitty" => &[][..],
            "wezterm" => &["start", "--always-new-process", "--"][..],
            "gnome-terminal" | "tilix" => &["--"][..],
            _ => &["-e"][..],
        }
        .iter()
        .map(|s| s.to_string()),
    );
    v.extend([
        "sh".into(),
        "-c".into(),
        format!("exec {editor} \"$1\""),
        "magic-palette".into(),
        file.display().to_string(),
    ]);
    v
}

fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// The file as text (`None`: missing or unreadable right now, e.g. mid-save). Invalid UTF-8
/// (a latin1 save) is decoded lossily rather than read as empty.
fn read(path: &Path) -> Option<String> {
    std::fs::read(path)
        .ok()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// Write `text` to `path` (0600 on Unix) atomically (temp file + rename, so an autoreading
/// editor never sees a truncated file), creating the parent directory.
pub fn write_file(path: &Path, text: &str) -> Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    use std::io::Write;
    o.open(&tmp)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .and_then(|_| std::fs::rename(&tmp, path))
        .with_context(|| format!("write {}", path.display()))
}

struct Shared {
    session: Session,
    child: Child,
    done: bool,
}

/// A running editor (terminal process + watcher). Dropping it does not kill the editor; call
/// [`EditorWindow::close`] for that.
pub struct EditorWindow {
    shared: Arc<Mutex<Shared>>,
    rx: Receiver<Out>,
    path: PathBuf,
}

impl EditorWindow {
    /// Write `text` to `file`, start `argv` (from [`editor_argv`]) and watch. Events arrive on
    /// [`EditorWindow::events`]; `wake` is called after each one.
    pub fn open(
        view: &str,
        spec: &Toplevel,
        file: &Path,
        text: &str,
        argv: &[String],
        wake: Arc<dyn Wake>,
    ) -> Result<EditorWindow> {
        write_file(file, text)?;
        let (prog, args) = argv.split_first().ok_or_else(|| {
            anyhow!("no terminal found; set `terminal` in palette.toml or $TERMINAL")
        })?;
        let child = Command::new(prog)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("could not start {prog}; is it installed?"))?;
        let shared = Arc::new(Mutex::new(Shared {
            session: Session::new(view, &spec.title, file.to_path_buf(), text),
            child,
            done: false,
        }));
        let (tx, rx) = channel();
        let w = shared.clone();
        let path = file.to_path_buf();
        std::thread::spawn(move || watch(&w, &path, &tx, wake.as_ref()));
        Ok(EditorWindow {
            shared,
            rx,
            path: file.to_path_buf(),
        })
    }

    /// Pending `changed` / `hidden` (non-blocking).
    pub fn events(&self) -> Vec<Out> {
        self.rx.try_iter().collect()
    }

    /// The editor process has exited (after its `hidden`).
    pub fn done(&self) -> bool {
        self.shared.lock().map(|s| s.done).unwrap_or(true)
    }

    /// Plugin `editor.text` while open: written only if the user has not edited since the last
    /// read; else the returned toast should be shown.
    pub fn set_text(&self, text: &str) -> Result<Option<&'static str>> {
        let mut s = self
            .shared
            .lock()
            .map_err(|_| anyhow!("editor state poisoned"))?;
        let before = stamp(&self.path);
        let disk = read(&self.path).unwrap_or_else(|| s.session.seen().to_string());
        match s.session.push(text, &disk) {
            Push::Same => Ok(None),
            // A save between the read and here would be clobbered: check again just before.
            Push::Write if stamp(&self.path) != before => Ok(Some(crate::ui::editor::KEPT_YOURS)),
            Push::Write => write_file(&self.path, text).map(|_| None),
            Push::Dropped(toast) => Ok(Some(toast)),
        }
    }

    /// Stop the editor (terminal killed; the watcher then reports `hidden`).
    pub fn close(&self) {
        if let Ok(mut s) = self.shared.lock() {
            let _ = s.child.kill();
        }
    }
}

fn watch(shared: &Mutex<Shared>, path: &Path, tx: &Sender<Out>, wake: &dyn Wake) {
    let mut last = stamp(path);
    loop {
        std::thread::sleep(POLL);
        let Ok(mut s) = shared.lock() else { return };
        let now = Instant::now();
        let cur = stamp(path);
        if cur != last
            && let Some(text) = read(path)
        {
            last = cur;
            s.session.on_disk(text, now);
        }
        let mut out = s.session.poll(now).into_iter().collect::<Vec<_>>();
        let exited = !matches!(s.child.try_wait(), Ok(None));
        if exited {
            let text = read(path)
                .or_else(|| {
                    std::thread::sleep(Duration::from_millis(50));
                    read(path)
                })
                .unwrap_or_else(|| s.session.seen().to_string());
            out.push(s.session.exited(text));
        }
        drop(s);
        let any = !out.is_empty();
        for o in out {
            if tx.send(o).is_err() {
                // The window handle is gone: stop the editor and reap it (no zombie).
                if let Ok(mut s) = shared.lock() {
                    let _ = s.child.kill();
                    let _ = s.child.wait();
                    s.done = true;
                }
                return;
            }
        }
        if exited && let Ok(mut s) = shared.lock() {
            s.done = true;
        }
        if any {
            wake.wake();
        }
        if exited {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> Toplevel {
        Toplevel {
            title: "kaihuman-braindump".into(),
            width: 760,
            height: 520,
            min: (0, 0),
        }
    }

    fn s(a: &[&str]) -> Vec<String> {
        a.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn editor_command_choice() {
        assert_eq!(editor_command(Some("nvim"), Some("nano")), "nvim");
        assert_eq!(editor_command(Some(" "), Some("code -w")), "code -w");
        assert_eq!(editor_command(None, None), "vi");
    }

    #[test]
    fn editor_argv_table() {
        let f = Path::new("/s/editor/k.b.md");
        let tail = [
            "sh",
            "-c",
            "exec vi \"$1\"",
            "magic-palette",
            "/s/editor/k.b.md",
        ];
        let cases: Vec<(Vec<String>, Vec<&str>)> = vec![
            (
                s(&["foot"]),
                vec![
                    "foot",
                    "--title=kaihuman-braindump",
                    "--app-id=kaihuman-braindump",
                    "--window-size-pixels=760x520",
                ],
            ),
            (
                s(&["kitty"]),
                vec![
                    "kitty",
                    "--title",
                    "kaihuman-braindump",
                    "--class",
                    "kaihuman-braindump",
                    "-o",
                    "initial_window_width=760",
                    "-o",
                    "initial_window_height=520",
                ],
            ),
            (
                s(&["/usr/bin/ghostty"]),
                vec![
                    "/usr/bin/ghostty",
                    "--title=kaihuman-braindump",
                    "--gtk-single-instance=false",
                    "-e",
                ],
            ),
            (
                s(&["alacritty"]),
                vec![
                    "alacritty",
                    "--title",
                    "kaihuman-braindump",
                    "--class",
                    "kaihuman-braindump",
                    "-e",
                ],
            ),
            (
                s(&["xterm", "-fa", "Mono"]),
                vec!["xterm", "-fa", "Mono", "-T", "kaihuman-braindump", "-e"],
            ),
        ];
        for (term, head) in cases {
            let mut want = s(&head);
            want.extend(s(&tail));
            assert_eq!(editor_argv(&term, &spec(), "vi", f), want, "{term:?}");
        }
        assert!(editor_argv(&[], &spec(), "vi", f).is_empty());
    }

    struct Ping(std::sync::mpsc::Sender<()>);
    impl Wake for Ping {
        fn wake(&self) {
            let _ = self.0.send(());
        }
    }

    /// No terminal: a script stands in for "terminal + editor" (edits twice, exits).
    #[test]
    fn editor_process_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("editor/p.v.md");
        let script = "sleep 0.3; printf 'one' > \"$1\"; sleep 0.1; printf 'two' > \"$1\"; \
                      sleep 0.9; printf 'last' > \"$1\"";
        let argv = s(&["sh", "-c", script, "x", file.to_str().unwrap()]);
        let (tx, rx) = channel();
        let t0 = Instant::now();
        let ed =
            EditorWindow::open("p.v", &spec(), &file, "start", &argv, Arc::new(Ping(tx))).unwrap();
        assert_eq!(read(&file).as_deref(), Some("start"));
        let mut got = Vec::new();
        while !ed.done() || got.last().is_none_or(|o| !matches!(o, Out::Hidden(_))) {
            let _ = rx.recv_timeout(Duration::from_secs(5));
            got.extend(ed.events());
            assert!(t0.elapsed() < Duration::from_secs(10), "{got:?}");
        }
        // "one" is overwritten inside the debounce window: one changed("two"), then hidden.
        assert_eq!(
            got,
            [Out::Changed("two".into()), Out::Hidden("last".into())]
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn editor_plugin_text_and_close() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("x.md");
        let argv = s(&["sleep", "30"]);
        let (tx, rx) = channel();
        let ed = EditorWindow::open("p.v", &spec(), &file, "a", &argv, Arc::new(Ping(tx))).unwrap();
        assert_eq!(ed.set_text("b").unwrap(), None);
        assert_eq!(read(&file).as_deref(), Some("b"));
        std::fs::write(&file, "mine").unwrap();
        assert_eq!(
            ed.set_text("c").unwrap(),
            Some(crate::ui::editor::KEPT_YOURS)
        );
        assert_eq!(read(&file).as_deref(), Some("mine"));
        ed.close();
        let _ = rx.recv_timeout(Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(50));
        let ev = ed.events();
        assert_eq!(ev.last(), Some(&Out::Hidden("mine".into())), "{ev:?}");
        assert!(ed.done());
    }
}
