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
    let (config, data, state, cache, home) = (
        r.join("config"),
        r.join("data"),
        r.join("state"),
        r.join("cache"),
        r.join("home"),
    );
    for d in [&config, &data, &state, &cache, &home] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::create_dir_all(config.join("magic/palette")).unwrap();
    std::fs::write(
        config.join("magic/palette/palette.toml"),
        "terminal = \"foot\"\n[plugins]\nenabled = [\"kaihuman\"]\n",
    )
    .unwrap();
    std::fs::create_dir_all(config.join("kaihuman")).unwrap();
    std::fs::write(
        config.join("kaihuman/palette.json"),
        r#"{"repo":"octo/notes"}"#,
    )
    .unwrap();
    install_kaihuman(&data);
    // The "editor": waits so the window can be seen, appends a line, exits.
    let editor = r.join("editor.sh");
    std::fs::write(
        &editor,
        "#!/bin/sh\nsleep 1.5\nprintf 'hello from the e2e test\\n' >> \"$1\"\nsleep 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&editor, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();

    let log = r.join("daemon.stderr");
    let child = sway
        .cmd(BIN)
        .args(["daemon", "--debug"])
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", &config)
        .env("XDG_DATA_HOME", &data)
        .env("XDG_STATE_HOME", &state)
        .env("XDG_CACHE_HOME", &cache)
        .env("MAGIC_PALETTE_SHELL", "layer")
        .env("EDITOR", &editor)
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
    let send = |c: Cmd| sock::send(&sock_path, &c).expect("socket");
    let clip = || {
        let o = sway.cmd("wl-paste").arg("-n").output().unwrap();
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    let layer_up = || {
        let o = sway
            .cmd("swaymsg")
            .args(["-t", "get_tree", "-r"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&o.stdout).into_owned()
    };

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
    send(Cmd::Quit);
    let mut d = d;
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
}
