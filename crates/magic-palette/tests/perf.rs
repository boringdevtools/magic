//! magic-palette integration tests: perf (plan section 8). Ignored: run in release,
//! `cargo test --release -p magic-palette --test perf -- --ignored --nocapture`.
//! Budgets are multiplied by `MAGIC_PALETTE_PERF_FACTOR` (default 1; CI 3).
//!
//! Owner: T5.2 (docs/plans/palette-3-plan.md). [GUI] parts need headless `sway`; missing = skip.
//! Latency is the daemon's own `--debug` line ("show N ms after the request": socket send stamp
//! → first frame requested after the document was laid out), the same number `magic palette
//! --debug toggle` prints. Key → frame paint is `smoke::layer` (shell stats).

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use palette_core::sock::{self, Cmd};

const BIN: &str = env!("CARGO_BIN_EXE_magic-palette");

fn factor() -> f64 {
    std::env::var("MAGIC_PALETTE_PERF_FACTOR")
        .ok()
        .and_then(|f| f.parse().ok())
        .unwrap_or(1.0)
}

fn have(tool: &str) -> bool {
    Command::new("sh")
        .args(["-c", &format!("command -v {tool}")])
        .stdout(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn wait_for(what: &str, limit: Duration, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < limit, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

struct Kill(Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn sway(runtime: &Path) -> Option<(Kill, String)> {
    if !have("sway") {
        eprintln!("skip: sway not installed");
        return None;
    }
    let cfg = runtime.join("sway.cfg");
    std::fs::write(&cfg, "output HEADLESS-1 resolution 1920x1080 scale 1\n").unwrap();
    let child = Command::new("sway")
        .arg("-c")
        .arg(&cfg)
        .env("XDG_RUNTIME_DIR", runtime)
        .env("WLR_BACKENDS", "headless")
        .env("WLR_LIBINPUT_NO_DEVICES", "1")
        .env("WLR_RENDERER", "pixman")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let k = Kill(child);
    let mut name = None;
    wait_for("sway socket", Duration::from_secs(10), || {
        name = std::fs::read_dir(runtime)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .find(|n| n.starts_with("wayland-") && !n.ends_with(".lock"));
        name.is_some()
    });
    Some((k, name.unwrap()))
}

fn show_lines(log: &Path) -> Vec<u64> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.strip_prefix("magic-palette: show "))
        .filter_map(|l| l.split(' ').next()?.parse().ok())
        .collect()
}

fn rss_kb(pid: u32) -> Option<u64> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    s.lines()
        .find_map(|l| l.strip_prefix("VmRSS:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

fn p95(v: &mut [u64]) -> u64 {
    v.sort_unstable();
    v[((v.len() as f64 * 0.95).ceil() as usize).clamp(1, v.len()) - 1]
}

#[test]
#[ignore = "release perf run"]
fn perf_binary_size() {
    let mb = std::fs::metadata(BIN).unwrap().len() as f64 / 1e6;
    eprintln!("magic-palette binary: {mb:.1} MB (unstripped; budget 30 MB)");
}

#[test]
#[ignore = "release perf run [GUI]"]
fn perf_toggle_and_idle_rss() {
    let rt = tempfile::tempdir().unwrap();
    let Some((_sway, display)) = sway(rt.path()) else {
        return;
    };
    let root = tempfile::tempdir().unwrap();
    let r: PathBuf = root.path().into();
    let log = r.join("daemon.stderr");
    let child = Command::new(BIN)
        .args(["daemon", "--debug"])
        .env("XDG_RUNTIME_DIR", rt.path())
        .env("WAYLAND_DISPLAY", &display)
        .env("HOME", &r)
        .env("XDG_CONFIG_HOME", r.join("config"))
        .env("XDG_DATA_HOME", r.join("data"))
        .env("XDG_STATE_HOME", r.join("state"))
        .env("XDG_CACHE_HOME", r.join("cache"))
        .env("MAGIC_PALETTE_SHELL", "layer")
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&log).unwrap())
        .spawn()
        .unwrap();
    let pid = child.id();
    let _d = Kill(child);
    let sock_path = rt.path().join("magic/palette.sock");
    wait_for("socket", Duration::from_secs(10), || sock_path.exists());
    let send = |c: Cmd| sock::send(&sock_path, &c).expect("socket");

    // cold: the first show of a fresh daemon (document built, first paint)
    send(Cmd::Toggle);
    wait_for("first show", Duration::from_secs(5), || {
        !show_lines(&log).is_empty()
    });
    let cold = show_lines(&log)[0];
    std::thread::sleep(Duration::from_millis(200));
    send(Cmd::Toggle);
    std::thread::sleep(Duration::from_millis(200));
    let rss_hidden_kb = rss_kb(pid).unwrap_or(0);

    // warm: 30 toggles show → hide
    for i in 0..30 {
        send(Cmd::Toggle);
        wait_for("warm show", Duration::from_secs(5), || {
            show_lines(&log).len() > i + 1
        });
        std::thread::sleep(Duration::from_millis(30));
        send(Cmd::Toggle);
        std::thread::sleep(Duration::from_millis(30));
    }
    let mut warm: Vec<u64> = show_lines(&log)[1..].to_vec();
    let warm_p95 = p95(&mut warm);
    std::thread::sleep(Duration::from_millis(300));
    let rss_after_kb = rss_kb(pid).unwrap_or(0);
    send(Cmd::Quit);

    let f = factor();
    eprintln!("| metric | value | budget |");
    eprintln!("| toggle → frame, cold daemon | {cold} ms | 150 ms |");
    eprintln!(
        "| toggle → frame, warm p95 ({} runs) | {warm_p95} ms | 30 ms |",
        warm.len()
    );
    eprintln!(
        "| daemon RSS hidden, no plugin | {:.1} MB (after 30 toggles {:.1} MB) | 60 MB |",
        rss_hidden_kb as f64 / 1024.0,
        rss_after_kb as f64 / 1024.0
    );
    if !cfg!(debug_assertions) {
        assert!(cold as f64 <= 150.0 * f, "cold {cold} ms");
        assert!(warm_p95 as f64 <= 30.0 * f, "warm p95 {warm_p95} ms");
        assert!(
            (rss_after_kb as f64 / 1024.0) <= 60.0 * f,
            "rss {rss_after_kb} kB"
        );
    }
}
