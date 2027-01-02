//! T5.1 end to end [GUI]: the real `magic-palette daemon` on headless sway, the bundled kaihuman
//! plugin installed the way `magic palette plugin install` leaves it (copy + `lock.toml` sha256),
//! driven through the socket and a virtual keyboard (wtype). Effects are observed through the
//! real clipboard (wl-copy / wl-paste); the braindump view through a scripted `$EDITOR` in foot.
//!
//! wtype: each run creates a new virtual keyboard with its own keymap; the client sees the new
//! keymap only after the first key may already be sent, so every run starts with `-s 500`.
//! Missing tools (sway grim wtype swaymsg foot wl-copy wl-paste) = skip.

use super::*;

use palette_core::host::{hash, registry};
use palette_core::sock::{self, Cmd};

const BIN: &str = env!("CARGO_BIN_EXE_magic-palette");

struct Daemon {
    child: Child,
    log: PathBuf,
}

impl Daemon {
    fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    /// Wait until a `MAGIC_PALETTE_TRACE` line (one per rendered model) satisfies `f`.
    fn wait_trace(&self, what: &str, f: impl Fn(&str) -> bool) {
        let t = Instant::now();
        while !self
            .log()
            .lines()
            .any(|l| l.starts_with("magic-palette: trace ") && f(l))
        {
            assert!(
                t.elapsed() < Duration::from_secs(15),
                "timed out waiting for {what}\n{}",
                self.log()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn plugin_src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/kaihuman")
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            copy_dir(&p, &to.join(e.file_name()));
        } else {
            std::fs::copy(&p, to.join(e.file_name())).unwrap();
        }
    }
}

/// What `magic palette plugin install kaihuman` leaves behind (copy + lock entry).
fn install_kaihuman(data: &Path) {
    let dir = data.join("magic/palette/plugins/default/kaihuman");
    copy_dir(&plugin_src(), &dir);
    let mut lock = registry::Lock::default();
    lock.plugin.insert(
        registry::lock_key("kaihuman", "default"),
        registry::LockEntry {
            url: "https://github.com/boringdevtools/magic".into(),
            commit: "0".repeat(40),
            sha256: hash::dir_sha256(&dir).unwrap(),
        },
    );
    std::fs::write(
        data.join("magic/palette/lock.toml"),
        registry::lock_to_string(&lock),
    )
    .unwrap();
}

fn files_containing(dir: &Path, needle: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(files_containing(&p, needle));
        } else if std::fs::read_to_string(&p).is_ok_and(|t| t.contains(needle)) {
            out.push(p);
        }
    }
    out
}

/// XDG dirs of one daemon run.
struct Dirs {
    config: PathBuf,
    data: PathBuf,
    state: PathBuf,
    cache: PathBuf,
    home: PathBuf,
}

/// `palette.toml`, kaihuman config + install under `r`.
fn setup(r: &Path, palette_toml: &str) -> Dirs {
    let d = Dirs {
        config: r.join("config"),
        data: r.join("data"),
        state: r.join("state"),
        cache: r.join("cache"),
        home: r.join("home"),
    };
    for p in [&d.config, &d.data, &d.state, &d.cache, &d.home] {
        std::fs::create_dir_all(p).unwrap();
    }
    std::fs::create_dir_all(d.config.join("magic/palette")).unwrap();
    std::fs::write(d.config.join("magic/palette/palette.toml"), palette_toml).unwrap();
    std::fs::create_dir_all(d.config.join("kaihuman")).unwrap();
    std::fs::write(
        d.config.join("kaihuman/palette.json"),
        r#"{"repo":"octo/notes"}"#,
    )
    .unwrap();
    install_kaihuman(&d.data);
    d
}

/// `magic-palette daemon --debug` on `sway` with `d`; stderr in `r/daemon.stderr`.
fn spawn_daemon(sway: &Sway, d: &Dirs, r: &Path, editor: &Path) -> Daemon {
    let log = r.join("daemon.stderr");
    let child = sway
        .cmd(BIN)
        .args(["daemon", "--debug"])
        .env("HOME", &d.home)
        .env("XDG_CONFIG_HOME", &d.config)
        .env("XDG_DATA_HOME", &d.data)
        .env("XDG_STATE_HOME", &d.state)
        .env("XDG_CACHE_HOME", &d.cache)
        .env("MAGIC_PALETTE_SHELL", "layer")
        .env("MAGIC_PALETTE_TRACE", "1")
        .env("EDITOR", editor)
        .env_remove("VISUAL")
        .env("TERMINAL", "foot")
        .env("KAIHUMAN_GITHUB_TOKEN", "e2e-token")
        // Nothing listens: GitHub calls fail fast, local work must still happen.
        .env("KAIHUMAN_GITHUB_API", "http://127.0.0.1:9")
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&log).unwrap())
        .spawn()
        .expect("spawn magic-palette daemon");
    let d = Daemon { child, log };
    let sock_path = sway.runtime.path().join("magic/palette.sock");
    wait_for("daemon socket", Duration::from_secs(10), || {
        sock_path.exists()
    });
    d
}

/// Headless sway has no keyboard until a virtual one appears; under load the first keys of a
/// fresh `wtype` can arrive before the palette has keyboard focus and are dropped. Keep one
/// virtual keyboard on the seat for the test (a sleeping `wtype`), then wait for the daemon's
/// `trace-kb enter` before typing.
struct Keyboard(Child);

impl Drop for Keyboard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn hold_keyboard(sway: &Sway) -> Keyboard {
    Keyboard(
        sway.cmd("wtype")
            .args(["-s", "60000"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn wtype"),
    )
}

fn wait_kb_focus(d: &Daemon) {
    wait_for("palette keyboard focus", Duration::from_secs(15), || {
        d.log().contains("magic-palette: trace-kb enter")
    });
}

fn tree(sway: &Sway) -> String {
    let o = sway
        .cmd("swaymsg")
        .args(["-t", "get_tree", "-r"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// `quit`, then the daemon exits 0 and removes its socket; its stderr.
fn quit(mut d: Daemon, sock_path: &Path) -> String {
    sock::send(sock_path, &Cmd::Quit).expect("socket");
    let t = Instant::now();
    loop {
        if let Some(st) = d.child.try_wait().unwrap() {
            assert!(st.success(), "daemon exit {st:?}\n{}", d.log());
            break;
        }
        assert!(
            t.elapsed() < Duration::from_secs(8),
            "daemon did not quit\n{}",
            d.log()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!sock_path.exists());
    d.log()
}

#[test]
fn e2e_daemon_builtins_and_kaihuman_braindump() {
    for tool in ["foot", "wl-copy", "wl-paste"] {
        if !have(tool) {
            eprintln!("skip: {tool} not installed");
            return;
        }
    }
    let Some(sway) = Sway::start() else { return };
    let root = tempfile::tempdir().unwrap();
    let r = root.path();
    // The external editor path (`$EDITOR` in foot); the built-in one has its own test.
    let dirs = setup(
        r,
        "terminal = \"foot\"\neditor = \"external\"\n[plugins]\nenabled = [\"kaihuman\"]\n",
    );
    let (data, state) = (dirs.data.clone(), dirs.state.clone());
    // The "editor": waits so the window can be seen, appends a line, exits.
    let editor = r.join("editor.sh");
    std::fs::write(
        &editor,
        "#!/bin/sh\nsleep 1.5\nprintf 'hello from the e2e test\\n' >> \"$1\"\nsleep 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&editor, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let d = spawn_daemon(&sway, &dirs, r, &editor);
    let sock_path = sway.runtime.path().join("magic/palette.sock");
    let send = |c: Cmd| sock::send(&sock_path, &c).expect("socket");
    let clip = || {
        let o = sway.cmd("wl-paste").arg("-n").output().unwrap();
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    let layer_up = || tree(&sway);

    // toggle → shown (the daemon logs the request → frame latency in --debug)
    let t = Instant::now();
    send(Cmd::Toggle);
    wait_for("show", Duration::from_secs(5), || d.log().contains("show "));
    eprintln!(
        "toggle → shown: {:.1} ms (cold daemon) | {}",
        t.elapsed().as_secs_f64() * 1e3,
        d.log().lines().find(|l| l.contains("show ")).unwrap_or("")
    );
    let shot = sway.runtime.path().join("e2e.ppm");
    wait_for("panel painted", Duration::from_secs(5), || {
        let img = sway.grab(&shot);
        ppm_pixel(&img, 960, 540) != ppm_pixel(&img, 5, 5)
    });

    // `>k 5 km` + Enter → convert row copied (copy effect through wl-copy), palette hides.
    sway.run("wl-copy", &["sentinel"]);
    sway.run("wtype", &["-s", "500", ">k 5 km"]);
    std::thread::sleep(Duration::from_millis(400));
    sway.run("wtype", &["-s", "500", "-k", "Return"]);
    wait_for("convert copy", Duration::from_secs(5), || {
        clip() != "sentinel"
    });
    let converted = clip();
    eprintln!("convert copied: {converted:?}");
    assert!(
        converted.chars().any(|c| c.is_ascii_digit()),
        "{converted:?}"
    );

    // toggle again → `>s arrow` + Enter → a symbol copied.
    sway.run("wl-copy", &["sentinel"]);
    send(Cmd::Toggle);
    std::thread::sleep(Duration::from_millis(300));
    sway.run("wtype", &["-s", "500", ">s arrow"]);
    std::thread::sleep(Duration::from_millis(400));
    sway.run("wtype", &["-s", "500", "-k", "Return"]);
    wait_for("symbol copy", Duration::from_secs(5), || {
        clip() != "sentinel"
    });
    let sym = clip();
    eprintln!("symbol copied: {sym:?}");
    assert!(!sym.is_empty() && !sym.is_ascii(), "{sym:?}");

    // kaihuman braindump view: the bundled plugin starts, asks for the editor window
    // (`kaihuman-braindump` in foot); the scripted editor's line lands in the local store.
    send(Cmd::Open("kaihuman.braindump".into()));
    let t = Instant::now();
    while !layer_up().contains("kaihuman-braindump") {
        assert!(
            t.elapsed() < Duration::from_secs(15),
            "no braindump window\n{}\n--- daemon.log\n{}",
            d.log(),
            std::fs::read_to_string(state.join("magic/palette/daemon.log")).unwrap_or_default()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    wait_for("braindump saved", Duration::from_secs(20), || {
        !files_containing(&data.join("kaihuman"), "hello from the e2e test").is_empty()
    });
    let saved = files_containing(&data.join("kaihuman"), "hello from the e2e test");
    eprintln!("braindump saved: {saved:?}");

    // quit → the daemon exits and removes its socket
    quit(d, &sock_path);
}

/// One request line, reply read without a timeout (what `magic palette edit --wait` does).
fn send_untimed(sock_path: &Path, cmd: &Cmd) -> sock::Reply {
    use std::io::{BufRead, BufReader, Write};
    let mut s = std::os::unix::net::UnixStream::connect(sock_path).unwrap();
    s.write_all(cmd.line(sock::now_ms()).as_bytes()).unwrap();
    let mut line = String::new();
    BufReader::new(&s).read_line(&mut line).unwrap();
    sock::Reply::parse(&line)
}

/// p95 of `key→paint` from the daemon's `--debug` exit line.
fn key_paint_p95(log: &str) -> Option<f64> {
    let l = log.lines().find(|l| l.contains("editor timings"))?;
    let k = l.split("key→paint ").nth(1)?;
    k.split_whitespace()
        .find_map(|w| w.strip_prefix("p95="))
        .and_then(|v| v.parse().ok())
}

/// `magic-palette edit`: a file in a window of its own; typing, replace all, save, close.
#[test]
fn e2e_text_editor_opens_edits_and_saves() {
    let Some(sway) = Sway::start() else { return };
    let root = tempfile::tempdir().unwrap();
    let dirs = setup(root.path(), "");
    let file = root.path().join("notes.md");
    std::fs::write(&file, "one two one\n").unwrap();
    let mut editor = sway
        .cmd(env!("CARGO_BIN_EXE_magic-palette"))
        .args(["edit".as_ref(), file.as_os_str()])
        .env("XDG_STATE_HOME", &dirs.state)
        .env("XDG_CONFIG_HOME", &dirs.config)
        .spawn()
        .unwrap();
    wait_for("window", Duration::from_secs(15), || {
        tree(&sway).contains("\"magic-edit\"")
    });
    let wt = |args: &[&str]| sway.run("wtype", &[&["-s", "500"], args].concat());
    let ctrl = |k: &str| wt(&["-M", "ctrl", "-k", k, "-m", "ctrl"]);
    wt(&["zero "]);
    ctrl("h");
    wt(&["one"]);
    wt(&["-k", "Tab"]);
    wt(&["1"]);
    ctrl("Return");
    wt(&["-k", "Escape"]);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "one two one\n");
    ctrl("s");
    wait_for("saved", Duration::from_secs(5), || {
        std::fs::read_to_string(&file).is_ok_and(|t| t == "zero 1 two 1\n")
    });
    ctrl("w");
    assert!(editor.wait().unwrap().success());
}

/// E5.1 (palette-editor-plan) [GUI]: the built-in editor on headless sway. The kaihuman
/// braindump view opens as an `xdg_toplevel`; wtype text lands in the braindump store; Ctrl+Z,
/// Ctrl+O switcher + Enter, Esc closes; `edit --wait` on a file; key → paint from the daemon.
#[test]
fn e2e_builtin_editor_braindump_and_edit_file() {
    let Some(sway) = Sway::start() else { return };
    let root = tempfile::tempdir().unwrap();
    let r = root.path();
    let dirs = setup(r, "[plugins]\nenabled = [\"kaihuman\"]\n");
    let data = dirs.data.clone();
    // `$EDITOR` must not be used: the built-in editor is the default.
    let d = spawn_daemon(&sway, &dirs, r, Path::new("/bin/false"));
    let sock_path = sway.runtime.path().join("magic/palette.sock");
    let send = |c: Cmd| sock::send(&sock_path, &c).expect("socket");
    let wt = |args: &[&str]| {
        let mut a = vec!["-s", "500"];
        a.extend_from_slice(args);
        sway.run("wtype", &a);
    };
    let ctrl = |k: &str| wt(&["-M", "ctrl", "-k", k, "-m", "ctrl"]);
    let dumps = || files_containing(&data.join("kaihuman"), "hello builtin editor");

    // Open: the toplevel shows up in the sway tree with the manifest title and our app id.
    let t = Instant::now();
    send(Cmd::Open("kaihuman.braindump".into()));
    loop {
        let tr = tree(&sway);
        if tr.contains("\"kaihuman-braindump\"") && tr.contains("\"magic-palette\"") {
            break;
        }
        assert!(
            t.elapsed() < Duration::from_secs(15),
            "no braindump toplevel\n{tr}\n--- stderr\n{}\n--- daemon.log\n{}",
            d.log(),
            std::fs::read_to_string(dirs.state.join("magic/palette/daemon.log"))
                .unwrap_or_default()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    eprintln!(
        "open → toplevel in tree: {:.0} ms (cold: plugin start included)",
        t.elapsed().as_secs_f64() * 1e3
    );
    assert!(!d.log().contains("using $EDITOR"), "{}", d.log());

    // Type: the plugin's autosave writes the braindump (400 ms debounce + plugin write).
    wt(&["hello builtin editor"]);
    let t = Instant::now();
    wait_for("braindump written", Duration::from_secs(5), || {
        !dumps().is_empty()
    });
    let lag = t.elapsed();
    eprintln!("typed → braindump file: {:.0} ms", lag.as_secs_f64() * 1e3);
    assert!(lag <= Duration::from_millis(1500), "{lag:?}");
    let file = dumps().remove(0);

    // Ctrl+Z: the typing is undone and saved again.
    ctrl("z");
    wait_for("undo saved", Duration::from_secs(5), || {
        std::fs::read_to_string(&file).is_ok_and(|t| !t.contains("hello builtin editor"))
    });
    // Ctrl+O: switcher overlay from the plugin's list; Enter picks the first entry.
    ctrl("o");
    std::thread::sleep(Duration::from_millis(500));
    wt(&["-k", "Return"]);
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        tree(&sway).contains("\"magic-palette\""),
        "still open after pick"
    );
    // Esc closes the window (`hidden` to the plugin).
    wt(&["-k", "Escape"]);
    wait_for("editor closed", Duration::from_secs(5), || {
        !tree(&sway).contains("\"magic-palette\"")
    });

    // `edit --wait`: blocks until the window closes; autosaved text on disk.
    let notes = r.join("notes.txt");
    std::fs::write(&notes, "first\n").unwrap();
    let (sp, np) = (sock_path.clone(), notes.clone());
    let waiter = std::thread::spawn(move || {
        send_untimed(
            &sp,
            &Cmd::Edit {
                path: np.display().to_string(),
                title: None,
                wait: true,
            },
        )
    });
    wait_for("file editor toplevel", Duration::from_secs(5), || {
        tree(&sway).contains("\"notes.txt\"")
    });
    ctrl("End");
    wt(&["second"]);
    wait_for("file autosaved", Duration::from_secs(3), || {
        std::fs::read_to_string(&notes).is_ok_and(|t| t == "first\nsecond")
    });
    assert!(
        !waiter.is_finished(),
        "--wait returned while the window is open"
    );
    wt(&["-k", "Escape"]);
    assert_eq!(waiter.join().unwrap(), sock::Reply::Ok);
    wait_for("file editor closed", Duration::from_secs(5), || {
        !tree(&sway).contains("\"notes.txt\"")
    });

    let log = quit(d, &sock_path);
    let line = log
        .lines()
        .find(|l| l.contains("editor timings"))
        .unwrap_or("")
        .to_string();
    eprintln!("{line}");
    let p95 = key_paint_p95(&log).expect("key→paint samples");
    // Budget 16 ms (plan section 6) x MAGIC_PALETTE_PERF_FACTOR; debug builds only report.
    let factor: f64 = std::env::var("MAGIC_PALETTE_PERF_FACTOR")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3.0);
    if !cfg!(debug_assertions) {
        assert!(p95 <= 16.0 * factor, "key→paint p95 {p95} ms\n{line}");
    }
}

/// Plan palette-7 F3 [GUI]: the layer shell's clipboard watcher (ext/wlr data-control on its
/// own connection) records three `wl-copy` calls; mode `v` lists three rows.
#[test]
fn e2e_clipboard_wl_copy_3() {
    use palette_base::clipboard::{rows, store::Store};
    if !have("wl-copy") {
        eprintln!("skip: wl-copy not installed");
        return;
    }
    let Some(sway) = Sway::start() else { return };
    let root = tempfile::tempdir().unwrap();
    let r = root.path();
    let dirs = setup(r, "[clipboard]\nmax = 50\n");
    let file = dirs.state.join("magic/palette/clipboard.json");
    let d = spawn_daemon(&sway, &dirs, r, Path::new("/bin/true"));
    let sock_path = sway.runtime.path().join("magic/palette.sock");
    // The watcher binds right after the layer shell connects; give it a moment.
    std::thread::sleep(Duration::from_millis(500));
    for (i, text) in ["first copy", "second copy", "third copy"]
        .iter()
        .enumerate()
    {
        sway.run("wl-copy", &[text]);
        wait_for("clipboard recorded", Duration::from_secs(5), || {
            Store::load(&file).entries.len() == i + 1
        });
    }
    let entries = Store::load(&file).entries;
    let texts: Vec<&str> = entries.iter().map(|e| e.text.as_str()).collect();
    assert_eq!(texts, ["third copy", "second copy", "first copy"]);
    assert_eq!(rows(&entries, "", 0, &[]).len(), 3);
    let log = quit(d, &sock_path);
    assert!(!log.contains("clipboard history off"), "{log}");
}

/// An old entry comes back with all its formats, and the copy that this makes is not recorded as
/// a new one; while paused nothing is kept.
#[test]
fn e2e_clipboard_formats_come_back() {
    use palette_base::clipboard::store::{Store, set_paused};
    if !have("wl-copy") {
        eprintln!("skip: wl-copy not installed");
        return;
    }
    let Some(sway) = Sway::start() else { return };
    let root = tempfile::tempdir().unwrap();
    let r = root.path();
    let dirs = setup(r, "");
    let file = dirs.state.join("magic/palette/clipboard.json");
    let d = spawn_daemon(&sway, &dirs, r, Path::new("/bin/true"));
    let sock_path = sway.runtime.path().join("magic/palette.sock");
    std::thread::sleep(Duration::from_millis(500));
    let doc = r.join("a b.txt");
    std::fs::write(&doc, "x").unwrap();
    let uri = format!("file://{}", doc.display().to_string().replace(' ', "%20"));
    sway.run("wl-copy", &["--type", "text/uri-list", &uri]);
    wait_for("the file", Duration::from_secs(5), || {
        Store::load(&file).entries.first().is_some_and(|e| e.files)
    });
    sway.run("wl-copy", &["newer"]);
    wait_for("the text", Duration::from_secs(5), || {
        Store::load(&file).entries.len() == 2
    });
    let paste = |mime: &str| {
        let o = sway.cmd("wl-paste").args(["-n", "-t", mime]).output();
        String::from_utf8_lossy(&o.unwrap().stdout).into_owned()
    };
    // The palette: the file, then Enter.
    sock::send(&sock_path, &Cmd::Toggle).expect("socket");
    wait_for("show", Duration::from_secs(5), || d.log().contains("show "));
    sway.run("wtype", &["-s", "500", ">v a b.txt"]);
    std::thread::sleep(Duration::from_millis(400));
    sway.run("wtype", &["-s", "500", "-k", "Return"]);
    let gnome = "x-special/gnome-copied-files";
    wait_for("the file again", Duration::from_secs(5), || {
        paste(gnome) == format!("copy\n{uri}")
    });
    assert_eq!(paste("text/uri-list").trim_end(), uri);
    assert_eq!(paste("text/plain"), doc.display().to_string());
    std::thread::sleep(Duration::from_millis(300));
    let first = &Store::load(&file).entries[0];
    assert_eq!(first.text, "newer", "the own copy is no new one");

    set_paused(&file, true).unwrap();
    sway.run("wl-copy", &["private"]);
    std::thread::sleep(Duration::from_millis(400));
    set_paused(&file, false).unwrap();
    sway.run("wl-copy", &["after"]);
    wait_for("kept again", Duration::from_secs(5), || {
        Store::load(&file).entries[0].text == "after"
    });
    let all = Store::load(&file).entries;
    assert!(all.iter().all(|e| e.text != "private"));
    let log = quit(d, &sock_path);
    assert!(!log.contains("clipboard history off"), "{log}");
}

/// The sway IPC socket (`SWAYSOCK`) of `sway`.
fn sway_ipc(sway: &Sway) -> PathBuf {
    std::fs::read_dir(sway.runtime.path())
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("sway-ipc"))
        })
        .expect("sway ipc socket")
}

/// A foot window titled `title` running `sh -c script`; waits until sway maps it.
fn foot(sway: &Sway, title: &str, script: &str) -> Child {
    let c = sway
        .cmd("foot")
        .args(["--title", title, "--app-id", title, "sh", "-c", script])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn foot");
    wait_for("foot window", Duration::from_secs(10), || {
        tree(sway).contains(&format!("\"app_id\": \"{title}\""))
    });
    c
}

/// The focused node's `app_id` (sway tree).
fn focused_app_id(sway: &Sway) -> Option<String> {
    let o = sway
        .cmd("swaymsg")
        .args(["-t", "get_tree", "-r"])
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).ok()?;
    fn walk(n: &serde_json::Value) -> Option<String> {
        if n["focused"].as_bool() == Some(true) {
            return n["app_id"].as_str().map(str::to_string);
        }
        for k in ["nodes", "floating_nodes"] {
            for c in n[k].as_array().into_iter().flatten() {
                if let Some(f) = walk(c) {
                    return Some(f);
                }
            }
        }
        None
    }
    walk(&v)
}

/// Plan palette-7 U9 [GUI]: emoji row + Enter → `type_text` (wtype) types into the window that
/// had focus before the palette: a raw-mode foot writes the bytes it reads into a file.
#[test]
fn e2e_type_text_into_foot() {
    if !have("foot") {
        eprintln!("skip: foot not installed");
        return;
    }
    let Some(sway) = Sway::start() else { return };
    let root = tempfile::tempdir().unwrap();
    let r = root.path();
    let dirs = setup(r, "");
    let out = r.join("typed.txt");
    let script = format!("stty raw -echo; head -c 4 > '{}'", out.display());
    let mut term = foot(&sway, "e2e-typed", &script);
    std::thread::sleep(Duration::from_millis(300));
    let d = spawn_daemon(&sway, &dirs, r, Path::new("/bin/true"));
    let sock_path = sway.runtime.path().join("magic/palette.sock");
    sock::send(&sock_path, &Cmd::Toggle).expect("socket");
    wait_for("show", Duration::from_secs(5), || d.log().contains("show "));
    sway.run("wtype", &["-s", "500", ">s grinning face"]);
    std::thread::sleep(Duration::from_millis(400));
    sway.run("wtype", &["-s", "500", "-k", "Return"]);
    let t = Instant::now();
    while !std::fs::metadata(&out).is_ok_and(|m| m.len() >= 4) {
        assert!(
            t.elapsed() < Duration::from_secs(10),
            "nothing typed into foot\n{}\n--- tree\n{}",
            d.log(),
            tree(&sway)
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let typed = std::fs::read_to_string(&out).unwrap();
    eprintln!("typed into foot: {typed:?}");
    assert_eq!(typed, "😀", "{}", d.log());
    let _ = term.kill();
    let _ = term.wait();
    quit(d, &sock_path);
}

/// Plan palette-7 F2 [GUI]: two foot windows; `>h` lists both, Enter on the unfocused one
/// focuses it (`swaymsg [con_id=…] focus`).
#[test]
fn e2e_windows_focus() {
    if !have("foot") {
        eprintln!("skip: foot not installed");
        return;
    }
    let Some(sway) = Sway::start() else { return };
    let root = tempfile::tempdir().unwrap();
    let r = root.path();
    let dirs = setup(r, "");
    let mut one = foot(&sway, "e2e-one", "sleep 60");
    let mut two = foot(&sway, "e2e-two", "sleep 60");
    wait_for("two focused", Duration::from_secs(5), || {
        focused_app_id(&sway).as_deref() == Some("e2e-two")
    });
    let log = r.join("daemon.stderr");
    let child = sway
        .cmd(BIN)
        .args(["daemon", "--debug"])
        .env("HOME", &dirs.home)
        .env("XDG_CONFIG_HOME", &dirs.config)
        .env("XDG_DATA_HOME", &dirs.data)
        .env("XDG_STATE_HOME", &dirs.state)
        .env("XDG_CACHE_HOME", &dirs.cache)
        .env("MAGIC_PALETTE_SHELL", "layer")
        .env("MAGIC_PALETTE_TRACE", "1")
        .env("SWAYSOCK", sway_ipc(&sway))
        .env_remove("HYPRLAND_INSTANCE_SIGNATURE")
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&log).unwrap())
        .spawn()
        .expect("spawn daemon");
    let d = Daemon { child, log };
    let sock_path = sway.runtime.path().join("magic/palette.sock");
    wait_for("daemon socket", Duration::from_secs(10), || {
        sock_path.exists()
    });
    let _kb = hold_keyboard(&sway);
    sock::send(&sock_path, &Cmd::Toggle).expect("socket");
    wait_for("show", Duration::from_secs(5), || d.log().contains("show "));
    wait_kb_focus(&d);
    sway.run("wtype", &["-s", "500", ">h e2e-one"]);
    // windows rows load from swaymsg: Enter only once the row is listed first
    d.wait_trace("the e2e-one row", |l| {
        l.contains(r#"input="e2e-one""#) && l.contains(r#"first="e2e-one""#)
    });
    sway.run("wtype", &["-s", "500", "-k", "Return"]);
    wait_for("one focused", Duration::from_secs(5), || {
        focused_app_id(&sway).as_deref() == Some("e2e-one")
    });
    for c in [&mut one, &mut two] {
        let _ = c.kill();
        let _ = c.wait();
    }
    quit(d, &sock_path);
}

/// Plan palette-7 B2 [GUI]: Ctrl+K opens the actions panel on a symbol row, typed text filters
/// it (`cop` → Copy), Enter runs the host Copy: the symbol lands on the real clipboard.
#[test]
fn e2e_actions_panel() {
    for tool in ["wl-copy", "wl-paste"] {
        if !have(tool) {
            eprintln!("skip: {tool} not installed");
            return;
        }
    }
    let Some(sway) = Sway::start() else { return };
    let root = tempfile::tempdir().unwrap();
    let r = root.path();
    let dirs = setup(r, "");
    let d = spawn_daemon(&sway, &dirs, r, Path::new("/bin/true"));
    let sock_path = sway.runtime.path().join("magic/palette.sock");
    let clip = || {
        let o = sway.cmd("wl-paste").arg("-n").output().unwrap();
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    sway.run("wl-copy", &["sentinel"]);
    let _kb = hold_keyboard(&sway);
    sock::send(&sock_path, &Cmd::Toggle).expect("socket");
    wait_for("show", Duration::from_secs(5), || d.log().contains("show "));
    wait_kb_focus(&d);
    sway.run("wtype", &["-s", "500", ">s arrow"]);
    // each step waits for the rendered model, not a sleep (loaded CI machines)
    d.wait_trace("arrow rows", |l| {
        // inside a mode `input` is the text after the prefix
        l.contains(r#"input="arrow""#) && l.contains(r#"arrow" panel="#)
    });
    sway.run(
        "wtype",
        &["-s", "500", "-M", "ctrl", "-k", "k", "-m", "ctrl"],
    );
    d.wait_trace("the actions panel", |l| l.contains(r#"panel="""#));
    assert_eq!(clip(), "sentinel", "opening the panel runs nothing");
    sway.run("wtype", &["-s", "500", "cop"]);
    d.wait_trace("the panel filter", |l| l.contains(r#"panel="cop""#));
    sway.run("wtype", &["-s", "500", "-k", "Return"]);
    let t = Instant::now();
    while clip() == "sentinel" {
        assert!(
            t.elapsed() < Duration::from_secs(10),
            "nothing copied through the panel\n{}",
            d.log()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let sym = clip();
    eprintln!("panel copied: {sym:?}");
    assert!(!sym.is_empty() && !sym.is_ascii(), "{sym:?}");
    quit(d, &sock_path);
}
