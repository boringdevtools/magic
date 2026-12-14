//! magic-palette integration tests: perf (plan section 8). Ignored: run with the shipped profile,
//! `cargo test --profile palette -p magic-palette --test perf -- --ignored --nocapture`
//! (`--release` works too; the 30 MB size budget is only asserted for `palette`).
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

/// Context switches of every thread of `pid` (a blocked thread that wakes adds at least one).
fn switches(pid: u32) -> u64 {
    let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) else {
        return 0;
    };
    tasks
        .flatten()
        .filter_map(|t| std::fs::read_to_string(t.path().join("status")).ok())
        .flat_map(|s| {
            s.lines()
                .filter(|l| l.contains("ctxt_switches:"))
                .filter_map(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok())
                .collect::<Vec<_>>()
        })
        .sum()
}

fn p95(v: &mut [u64]) -> u64 {
    v.sort_unstable();
    v[((v.len() as f64 * 0.95).ceil() as usize).clamp(1, v.len()) - 1]
}

#[test]
#[ignore = "release perf run"]
fn perf_binary_size() {
    // Stripped size (MB = 1e6 bytes) of a copy; `None` without `strip`.
    fn stripped(bin: &Path) -> Option<f64> {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("bin");
        let ok = Command::new("strip")
            .arg("-o")
            .arg(&out)
            .arg(bin)
            .status()
            .is_ok_and(|s| s.success());
        ok.then(|| std::fs::metadata(&out).unwrap().len() as f64 / 1e6)
    }
    let bin = Path::new(BIN);
    let raw = std::fs::metadata(bin).unwrap().len() as f64 / 1e6;
    // Budgets hold for `--profile palette` (.cargo/config.toml; scripts/palette-build.sh);
    // `--release` only reports (~38 MB stripped).
    let palette = bin.parent().is_some_and(|d| d.ends_with("palette"));
    let Some(mb) = stripped(bin) else {
        eprintln!("magic-palette binary: {raw:.1} MB (strip missing: not checked)");
        return;
    };
    eprintln!("magic-palette binary: {mb:.2} MB stripped ({raw:.1} MB as built; budget 30 MB)");
    // `magic` beside it (built in the same target dir): 14.36 MB before the palette + 1 MB.
    let magic = bin.with_file_name("magic");
    let magic_mb = magic.exists().then(|| stripped(&magic)).flatten();
    if let Some(m) = magic_mb {
        eprintln!("magic binary: {m:.2} MB stripped (budget 15.36 MB)");
    }
    if palette {
        assert!(mb <= 30.0, "magic-palette {mb:.2} MB > 30 MB");
    }
    if let Some(m) = magic_mb {
        assert!(m <= 15.36, "magic {m:.2} MB > 15.36 MB");
    }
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
    // the daemon prewarms (layout + offscreen paint) before it says "ready"
    let t_ready = Instant::now();
    wait_for("ready", Duration::from_secs(10), || {
        std::fs::read_to_string(&log).is_ok_and(|l| l.contains("magic-palette: ready"))
    });
    let ready_ms = t_ready.elapsed().as_millis();
    std::thread::sleep(Duration::from_millis(200));

    // cold: the first show of a fresh, idle daemon (surface created, first paint)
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
    // hidden: no thread of the daemon may wake (no timers, no polling)
    let before = switches(pid);
    std::thread::sleep(Duration::from_secs(3));
    let wakeups = switches(pid).saturating_sub(before);
    send(Cmd::Quit);

    let f = factor();
    eprintln!("| metric | value | budget |");
    eprintln!("| daemon socket → ready (prewarmed) | {ready_ms} ms | — |");
    eprintln!("| toggle → frame, first show of a fresh daemon | {cold} ms | 16 ms |");
    eprintln!(
        "| toggle → frame, warm p95 ({} runs) | {warm_p95} ms | 4 ms |",
        warm.len()
    );
    eprintln!(
        "| daemon RSS hidden, no plugin | {:.1} MB (after 30 toggles {:.1} MB) | 60 MB |",
        rss_hidden_kb as f64 / 1024.0,
        rss_after_kb as f64 / 1024.0
    );
    eprintln!("| wakeups while hidden (3 s, all threads, clipboard watcher on) | {wakeups} | 0 |");
    assert_eq!(wakeups, 0, "the hidden daemon woke up");
    let l = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(
        !l.contains("clipboard history off"),
        "watcher not bound\n{l}"
    );
    if !cfg!(debug_assertions) {
        assert!(cold as f64 <= 16.0 * f, "cold {cold} ms");
        assert!(warm_p95 as f64 <= 4.0 * f, "warm p95 {warm_p95} ms");
        assert!(
            (rss_after_kb as f64 / 1024.0) <= 60.0 * f,
            "rss {rss_after_kb} kB"
        );
    }
}

// ---- clipboard history (plan palette-7 F3, lane D) ----

/// `magic-palette daemon --debug` (layer shell, clipboard watcher on) with XDG dirs under `r`.
fn spawn_daemon(rt: &Path, display: &str, r: &Path) -> (Kill, u32, PathBuf) {
    let log = r.join("daemon.stderr");
    let child = Command::new(BIN)
        .args(["daemon", "--debug"])
        .env("XDG_RUNTIME_DIR", rt)
        .env("WAYLAND_DISPLAY", display)
        .env("HOME", r)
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
    let k = Kill(child);
    wait_for("ready", Duration::from_secs(10), || {
        std::fs::read_to_string(&log).is_ok_and(|l| l.contains("magic-palette: ready"))
    });
    (k, pid, log)
}

/// User + system CPU time of `pid` (all threads) in ms (clock ticks of 10 ms).
fn cpu_ms(pid: u32) -> f64 {
    let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    let f: Vec<&str> = s.rsplit_once(')').unwrap().1.split_whitespace().collect();
    // utime, stime = fields 14, 15 = indexes 11, 12 after the `)`
    let ticks: u64 = f[11].parse::<u64>().unwrap() + f[12].parse::<u64>().unwrap();
    ticks as f64 * 10.0
}

fn history_len(file: &Path) -> usize {
    palette_base::clipboard::store::Store::load(file)
        .entries
        .len()
}

/// CPU the daemon spends per `wl-copy` (offer → read → dedupe → atomic 0600 write) < 2 ms.
#[test]
#[ignore = "release perf run [GUI]"]
fn perf_clip_event_cpu() {
    if !have("wl-copy") {
        eprintln!("skip: wl-copy not installed");
        return;
    }
    let rt = tempfile::tempdir().unwrap();
    let Some((_sway, display)) = sway(rt.path()) else {
        return;
    };
    let root = tempfile::tempdir().unwrap();
    let (_d, pid, log) = spawn_daemon(rt.path(), &display, root.path());
    let file = root.path().join("state/magic/palette/clipboard.json");
    std::thread::sleep(Duration::from_millis(500));
    let n = 60;
    let before = cpu_ms(pid);
    for i in 0..n {
        let st = Command::new("wl-copy")
            .arg(format!("perf clipboard entry {i} {}", "x".repeat(i * 50)))
            .env("XDG_RUNTIME_DIR", rt.path())
            .env("WAYLAND_DISPLAY", &display)
            .status()
            .unwrap();
        assert!(st.success());
        wait_for("recorded", Duration::from_secs(5), || {
            history_len(&file) == i + 1
        });
    }
    let per = (cpu_ms(pid) - before) / n as f64;
    eprintln!("| clipboard event → recorded, daemon CPU ({n} copies) | {per:.2} ms | 2 ms |");
    let l = std::fs::read_to_string(&log).unwrap();
    assert!(!l.contains("clipboard history off"), "{l}");
    if !cfg!(debug_assertions) {
        assert!(per <= 2.0 * factor(), "{per} ms per clipboard event");
    }
}

/// Idle RSS with a full history (200 × 4 KiB) after one copy event ≤ +1 MB over an empty one
/// (the watcher keeps nothing between events); listing `>v` once is reported. The hidden daemon
/// with the watcher bound never wakes.
#[test]
#[ignore = "release perf run [GUI]"]
fn perf_idle_rss_full_history() {
    let rt = tempfile::tempdir().unwrap();
    let Some((_sway, display)) = sway(rt.path()) else {
        return;
    };
    let measure = |full: bool| {
        let root = tempfile::tempdir().unwrap();
        let r = root.path();
        if full {
            // A v2 (JSON lines) file: a v1 file is parsed whole once, on its first rewrite.
            use palette_base::clipboard::store::{Entry, Store};
            let entries = (0..200i64)
                .map(|i| Entry {
                    text: format!("{i:04} {}", "y".repeat(4096)),
                    ts: 4_000_000_000 - i,
                    pinned: false,
                })
                .collect();
            Store { entries }
                .save(&r.join("state/magic/palette/clipboard.json"))
                .unwrap();
        }
        let (_d, pid, log) = spawn_daemon(rt.path(), &display, r);
        let sock_path = rt.path().join("magic/palette.sock");
        let send = |c: Cmd| sock::send(&sock_path, &c).expect("socket");
        send(Cmd::Show);
        wait_for("show", Duration::from_secs(5), || {
            !show_lines(&log).is_empty()
        });
        send(Cmd::Hide);
        // One copy event: the watcher loads, dedupes and rewrites the (full) store.
        let file = r.join("state/magic/palette/clipboard.json");
        let want = if full { 200 } else { 1 };
        let st = Command::new("wl-copy")
            .arg("perf idle rss copy")
            .env("XDG_RUNTIME_DIR", rt.path())
            .env("WAYLAND_DISPLAY", &display)
            .status()
            .unwrap();
        assert!(st.success());
        wait_for("recorded", Duration::from_secs(5), || {
            std::fs::read_to_string(&file).is_ok_and(|t| t.contains("perf idle rss copy"))
                && history_len(&file) == want
        });
        std::thread::sleep(Duration::from_millis(500));
        let rss = rss_kb(pid).unwrap_or(0);
        // Listing `>v` once (200 rows laid out) is reported, not budgeted.
        send(Cmd::Show);
        send(Cmd::Key("text:>v".into()));
        std::thread::sleep(Duration::from_millis(400));
        send(Cmd::Hide);
        std::thread::sleep(Duration::from_millis(500));
        let listed = rss_kb(pid).unwrap_or(0);
        let before = switches(pid);
        std::thread::sleep(Duration::from_secs(3));
        let wakeups = switches(pid).saturating_sub(before);
        let l = std::fs::read_to_string(&log).unwrap();
        assert!(!l.contains("clipboard history off"), "{l}");
        send(Cmd::Quit);
        std::thread::sleep(Duration::from_millis(300));
        (rss, listed, wakeups)
    };
    if !have("wl-copy") {
        eprintln!("skip: wl-copy not installed");
        return;
    }
    let (empty, empty_listed, w0) = measure(false);
    let (full, full_listed, w1) = measure(true);
    let mb = |kb: u64| kb as f64 / 1024.0;
    let delta = mb(full) - mb(empty);
    eprintln!(
        "| idle RSS after a copy, full history vs empty | {:.1} vs {:.1} MB (+{delta:.2}) | +1 MB |",
        mb(full),
        mb(empty)
    );
    eprintln!(
        "| idle RSS after listing `>v` once, full vs empty | {:.1} vs {:.1} MB (+{:.2}) | — |",
        mb(full_listed),
        mb(empty_listed),
        mb(full_listed) - mb(empty_listed)
    );
    eprintln!("| wakeups while hidden, watcher bound (3 s) | {w0} / {w1} | 0 |");
    assert_eq!((w0, w1), (0, 0), "the hidden daemon woke up");
    if !cfg!(debug_assertions) {
        assert!(delta <= factor(), "+{delta} MB with a full history");
    }
}

// ---- built-in editor (docs/plans/palette-editor-plan.md, tasks E2.2) ----
//
// The spike's cases on the real stack: a 5k-line text, `Frame`s of its visible rows, patched
// into `EditDoc` and painted through `Painter` (+ the layer shell's B/R swap). Run:
// `cargo test --release -p magic-palette --test perf -- --ignored editor`.

mod editor {
    use std::time::Instant;

    use magic_palette::shell::buffers::Painter;
    use magic_palette::ui::edit_doc::{Chrome, EditDoc};
    use magic_palette::ui::theme::Theme;
    use palette_edit::{Frame, FrameRow, LineKind, SpanKind};

    use super::{factor, p95};

    const LINES: usize = 5_000;

    fn line(i: usize) -> String {
        // 75 bytes, a heading and a list marker now and then.
        let body =
            format!("line {i:05} the quick brown fox jumps over the lazy dog again and again");
        let mut s = match i % 50 {
            0 => format!("# {body}"),
            1..=3 => format!("- {body}"),
            _ => body,
        };
        s.truncate(75);
        s
    }

    fn kind(i: usize) -> LineKind {
        match i % 50 {
            0 => LineKind::H1,
            1..=3 => LineKind::List,
            _ => LineKind::Plain,
        }
    }

    /// `rows` rows starting at line `top`; `caret` = (row, byte), `select` = whole rows.
    fn frame(
        text: &[String],
        top: usize,
        rows: usize,
        caret: Option<(usize, usize)>,
        select: bool,
    ) -> Frame {
        let rows_v = (0..rows)
            .map(|r| {
                let i = top + r;
                let t = text[i].clone();
                let spans = vec![(
                    if select {
                        SpanKind::Selection
                    } else {
                        SpanKind::Text
                    },
                    t,
                )];
                FrameRow {
                    spans,
                    kind: kind(i),
                    caret: caret.filter(|c| c.0 == r).map(|c| c.1),
                    caret_cell: caret.filter(|c| c.0 == r).map(|c| c.1),
                    line: i,
                    continued: false,
                }
            })
            .collect();
        Frame {
            rows: rows_v,
            scroll: (top, LINES),
            ..Frame::default()
        }
    }

    struct Stat {
        patch_ms: Vec<f64>,
        total_ms: Vec<f64>,
    }

    fn avg(v: &[f64]) -> f64 {
        v.iter().sum::<f64>() / v.len() as f64
    }

    fn p95f(v: &[f64]) -> f64 {
        let mut u: Vec<u64> = v.iter().map(|x| (x * 1000.0) as u64).collect();
        p95(&mut u) as f64 / 1000.0
    }

    /// 60 frames of `make(i)`: apply (patch + resolve), then paint + B/R swap.
    fn run(w: u32, h: u32, scale: f32, make: &mut dyn FnMut(usize) -> Frame) -> Stat {
        let mut d = EditDoc::new(&Theme::dark(), w, h, scale).expect("document");
        let (pw, ph) = ((w as f32 * scale) as u32, (h as f32 * scale) as u32);
        let mut painter = Painter::default();
        let chrome = Chrome {
            status: "saved here".into(),
            ..Chrome::default()
        };
        // warm up: first frame, first paint (font cache, renderer alloc)
        d.apply(&make(0), &chrome);
        painter.paint(d.document(), pw, ph, scale as f64);
        let mut st = Stat {
            patch_ms: Vec::new(),
            total_ms: Vec::new(),
        };
        for i in 1..=60 {
            let f = make(i);
            let t = Instant::now();
            d.apply(&f, &chrome);
            let patch = t.elapsed();
            let rgba = painter.paint(d.document(), pw, ph, scale as f64);
            // The shm B/R swap of the layer shell, as a pass over the buffer.
            let mut sink = 0u8;
            let mut out = vec![0u8; rgba.len()];
            for (o, s) in out
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(rgba.as_chunks::<4>().0)
            {
                o.copy_from_slice(&[s[2], s[1], s[0], s[3]]);
            }
            sink ^= out[out.len() / 2];
            std::hint::black_box(sink);
            st.patch_ms.push(patch.as_secs_f64() * 1e3);
            st.total_ms.push(t.elapsed().as_secs_f64() * 1e3);
        }
        st
    }

    fn report(name: &str, s: &Stat) {
        eprintln!(
            "| editor {name} | patch avg {:.2} ms | key → pixels avg {:.2} ms, p95 {:.2} ms |",
            avg(&s.patch_ms),
            avg(&s.total_ms),
            p95f(&s.total_ms)
        );
    }

    fn text() -> Vec<String> {
        (0..LINES).map(line).collect()
    }

    fn cases(w: u32, h: u32, rows: usize) -> (Stat, Stat, Stat) {
        let t = text();
        let typed = run(w, h, 2.0, &mut |i| {
            let mut tt = t.clone();
            tt[10].push_str(&"x".repeat(i % 3));
            frame(&tt, 0, rows, Some((10, 5 + i % 20)), false)
        });
        let page = run(w, h, 2.0, &mut |i| {
            frame(&t, (i % 100) * rows, rows, Some((0, 0)), false)
        });
        let select = run(w, h, 2.0, &mut |i| {
            frame(&t, (i % 3) * rows, rows, None, i % 2 == 0)
        });
        (typed, page, select)
    }

    #[test]
    #[ignore = "release perf run"]
    fn perf_editor_760x520_at_2() {
        let (typed, page, select) = cases(760, 520, 24);
        report("760x520@2 type (1 row)", &typed);
        report("760x520@2 page (all rows)", &page);
        report("760x520@2 select all rows", &select);
        if !cfg!(debug_assertions) {
            let f = factor();
            assert!(
                avg(&typed.patch_ms) <= 0.5 * f,
                "type patch {:.2}",
                avg(&typed.patch_ms)
            );
            assert!(
                avg(&page.patch_ms) <= 2.0 * f,
                "page patch {:.2}",
                avg(&page.patch_ms)
            );
            for (n, s) in [("type", &typed), ("page", &page), ("select", &select)] {
                assert!(
                    p95f(&s.total_ms) <= 16.0 * f,
                    "{n} key → pixels p95 {:.2}",
                    p95f(&s.total_ms)
                );
            }
        }
    }

    #[test]
    #[ignore = "release perf run"]
    fn perf_editor_1100x800_at_2() {
        let (typed, page, select) = cases(1100, 800, 38);
        report("1100x800@2 type (1 row)", &typed);
        report("1100x800@2 page (all rows)", &page);
        report("1100x800@2 select all rows", &select);
        if !cfg!(debug_assertions) {
            let f = factor();
            for (n, s) in [("type", &typed), ("page", &page), ("select", &select)] {
                assert!(
                    avg(&s.total_ms) <= 16.0 * f,
                    "{n} key → pixels avg {:.2}",
                    avg(&s.total_ms)
                );
            }
        }
    }
}

// ---- palette list: key → pixels in-process (docs/plans/palette-ux-parity.md) ----
//
// Engine (500 items, the per-mode cap) → `UiModel` → `PaletteDoc::apply` → `Painter::paint` →
// the layer shell's composite, per key. No compositor: the numbers are the daemon's own work
// between an input event and the committed buffer. Run:
// `cargo test --release -p magic-palette --test perf -- --ignored list --nocapture`.

mod list {
    use std::time::{Duration, Instant};

    use magic_palette::shell::buffers::{self, Painter, Rect};
    use magic_palette::ui::doc::PaletteDoc;
    use magic_palette::ui::theme::{self, Theme};
    use palette_core::engine::state::Engine;
    use palette_core::model::PaletteKey;
    use palette_core::modes::{Mode, ModeMeta, Query, Sink};
    use palette_core::proto::Item;

    use super::{factor, p95};

    struct Static(ModeMeta, Vec<Item>);

    impl Mode for Static {
        fn meta(&self) -> &ModeMeta {
            &self.0
        }
        fn query(&mut self, _q: &Query, sink: Sink) {
            sink.items(self.1.clone());
        }
    }

    fn words(i: usize) -> String {
        const W: &[&str] = &[
            "alpha", "bravo", "commit", "delta", "echo", "foxtrot", "golf", "hotel", "india",
            "juliet", "kilo", "lima", "mike", "november", "oscar", "papa",
        ];
        format!(
            "{} {} {} #{i}",
            W[i % 16],
            W[(i / 16) % 16],
            W[(i / 256) % 16]
        )
    }

    fn engine() -> Engine {
        let items: Vec<Item> = (0..500)
            .map(|i| Item {
                subtitle: Some(format!("subtitle {i}")),
                ..Item::new(i.to_string(), words(i))
            })
            .collect();
        let meta = ModeMeta {
            id: "symbols".into(),
            prefix: "s".into(),
            title: "Symbols".into(),
            ..ModeMeta::default()
        };
        let other = ModeMeta {
            id: "other".into(),
            prefix: "o".into(),
            title: "Other".into(),
            ..ModeMeta::default()
        };
        let few: Vec<Item> = (0..20)
            .map(|i| Item::new(i.to_string(), words(i * 7)))
            .collect();
        let mut e = Engine::new(
            vec![Box::new(Static(meta, items)), Box::new(Static(other, few))],
            None,
        );
        e.show();
        e
    }

    struct Stage {
        doc: PaletteDoc,
        painter: Painter,
        canvas: Vec<u8>,
        scale: f64,
    }

    impl Stage {
        fn new(scale: f64) -> Stage {
            let mut doc = PaletteDoc::new(&Theme::dark(), scale as f32).expect("document");
            let (w, h) = Self::px(scale);
            buffers::set_viewport(doc.document(), w, h, scale);
            Stage {
                doc,
                painter: Painter::default(),
                canvas: vec![0; w as usize * h as usize * 4],
                scale,
            }
        }
        fn px(scale: f64) -> (u32, u32) {
            buffers::buffer_size(theme::PANEL_W, theme::PANEL_H, scale)
        }
        /// One frame of `e`'s model: patch + resolve, paint, composite. Returns (total, patch).
        fn frame(&mut self, e: &mut Engine) -> (Duration, Duration) {
            let t = Instant::now();
            e.poll();
            let m = e.model();
            self.doc.apply(&m);
            let patch = t.elapsed();
            let (w, h) = Self::px(self.scale);
            let rgba = self.painter.paint(self.doc.document(), w, h, self.scale);
            let at = Rect { x: 0, y: 0, w, h };
            buffers::composite(&mut self.canvas, w as usize * 4, at, rgba, 0);
            std::hint::black_box(&self.canvas);
            (t.elapsed(), patch)
        }
    }

    struct Run {
        total: Vec<u64>,
        patch: Vec<u64>,
    }

    impl Run {
        fn new() -> Run {
            Run {
                total: Vec::new(),
                patch: Vec::new(),
            }
        }
        fn push(&mut self, (t, p): (Duration, Duration)) {
            self.total.push(t.as_micros() as u64);
            self.patch.push(p.as_micros() as u64);
        }
        /// (p50, p95, max) of the total in ms.
        fn stats(&mut self) -> (f64, f64, f64) {
            let mut v = self.total.clone();
            v.sort_unstable();
            let p50 = v[v.len() / 2] as f64 / 1e3;
            let max = *v.last().unwrap() as f64 / 1e3;
            (p50, p95(&mut v) as f64 / 1e3, max)
        }
        fn report(&mut self, name: &str) -> (f64, f64, f64) {
            let (p50, p95v, max) = self.stats();
            let mut p = self.patch.clone();
            eprintln!(
                "| {name} | p50 {p50:.2} ms | p95 {p95v:.2} ms | max {max:.2} ms | patch p95 {:.2} ms |",
                p95(&mut p) as f64 / 1e3
            );
            (p50, p95v, max)
        }
    }

    fn key(s: &str) -> PaletteKey {
        s.parse().unwrap()
    }

    /// Typing, scrolling and mode switches at `scale`; every frame through the real stack.
    fn cases(scale: f64) -> Vec<(&'static str, Run)> {
        let mut st = Stage::new(scale);
        let mut e = engine();
        // warm up: first frame (fonts, renderer), then enter the mode
        st.frame(&mut e);
        e.insert(">s");
        st.frame(&mut e);
        let mut typing = Run::new();
        for c in "commit delta kilo".chars().cycle().take(120) {
            if c == ' ' {
                e.key(key("ctrl+backspace"));
            } else {
                e.insert(&c.to_string());
            }
            typing.push(st.frame(&mut e));
        }
        e.set_text("");
        st.frame(&mut e);
        let mut scroll = Run::new();
        for i in 0..200 {
            e.key(key(if (i / 50) % 2 == 0 { "down" } else { "up" }));
            scroll.push(st.frame(&mut e));
        }
        let mut page = Run::new();
        for i in 0..60 {
            e.key(key(if (i / 15) % 2 == 0 {
                "pagedown"
            } else {
                "pageup"
            }));
            page.push(st.frame(&mut e));
        }
        let mut switch = Run::new();
        for i in 0..40 {
            e.set_text(if i % 2 == 0 { ">o " } else { ">s " });
            switch.push(st.frame(&mut e));
        }
        vec![
            ("type", typing),
            ("scroll (arrow)", scroll),
            ("scroll (page)", page),
            ("mode switch", switch),
        ]
    }

    fn check(scale: f64) {
        let f = factor();
        for (name, mut run) in cases(scale) {
            let (_, p95v, max) = run.report(&format!("list {name} @{scale}"));
            if !cfg!(debug_assertions) {
                assert!(
                    p95v <= 8.0 * f,
                    "{name} @{scale}: key → pixels p95 {p95v:.2} ms"
                );
                assert!(max <= 16.0 * f, "{name} @{scale}: frame max {max:.2} ms");
            }
        }
    }

    #[test]
    #[ignore = "release perf run"]
    fn perf_list_key_to_pixels_at_1() {
        check(1.0);
    }

    #[test]
    #[ignore = "release perf run"]
    fn perf_list_key_to_pixels_at_2() {
        check(2.0);
    }

    // ---- plan palette-7 lane B2: actions panel, long rows (ellipsis), late previews ----

    /// A mode whose items have actions and previews; previews answer after `latency` on a thread.
    struct Rich(ModeMeta, Vec<Item>, Duration);

    impl Mode for Rich {
        fn meta(&self) -> &ModeMeta {
            &self.0
        }
        fn query(&mut self, _q: &Query, sink: Sink) {
            sink.items(self.1.clone());
        }
        fn preview(&mut self, item: &str, sink: Sink) {
            let (item, lat) = (item.to_string(), self.2);
            let answer = move || {
                sink.preview(
                    &item,
                    Some(item.clone()),
                    palette_core::proto::PreviewFormat::Md,
                    format!(
                        "# {item}\n\nSome **text** with `code` and a [link](https://x.example).\n"
                    ),
                    Vec::new(),
                )
            };
            if lat.is_zero() {
                answer();
            } else {
                std::thread::spawn(move || {
                    std::thread::sleep(lat);
                    answer();
                });
            }
        }
    }

    fn rich(long: bool, preview: bool, latency: Duration) -> Engine {
        let items: Vec<Item> = (0..500)
            .map(|i| {
                let title = if long {
                    format!(
                        "{} {}",
                        words(i),
                        "with a rather long tail of words ".repeat(4)
                    )
                } else {
                    words(i)
                };
                let mut it = Item::new(i.to_string(), title);
                it.subtitle = Some(if long {
                    format!("/home/user/projects/some/deeply/nested/path/{i}/file-name-{i}.md")
                } else {
                    format!("subtitle {i}")
                });
                it.preview = preview;
                it.actions = (0..12)
                    .map(|a| palette_core::proto::ItemAction {
                        id: format!("a{a}"),
                        title: format!("Action number {a}"),
                        key: (a < 3).then(|| format!("ctrl+{}", (b'a' + a as u8) as char)),
                        destructive: a == 11,
                        ..Default::default()
                    })
                    .collect();
                it
            })
            .collect();
        let meta = ModeMeta {
            id: "files".into(),
            prefix: "f".into(),
            title: "Files".into(),
            preview,
            ..ModeMeta::default()
        };
        let mut e = Engine::new(vec![Box::new(Rich(meta, items, latency))], None);
        e.show();
        e.insert(">f");
        e
    }

    fn warm(st: &mut Stage, e: &mut Engine) {
        st.frame(e);
        st.frame(e);
    }

    fn assert_budget(name: &str, run: &mut Run) -> f64 {
        let (_, p95v, _) = run.report(name);
        if !cfg!(debug_assertions) {
            assert!(
                p95v <= 8.0 * factor(),
                "{name}: key → pixels p95 {p95v:.2} ms"
            );
        }
        p95v
    }

    #[test]
    #[ignore = "release perf run"]
    fn perf_panel_open_at_2() {
        let mut st = Stage::new(2.0);
        let mut e = rich(false, false, Duration::ZERO);
        warm(&mut st, &mut e);
        let mut run = Run::new();
        for i in 0..120 {
            let k = match i % 12 {
                0 | 11 => "ctrl+k",
                1..=5 => "down",
                _ => "up",
            };
            e.key(key(k));
            run.push(st.frame(&mut e));
        }
        assert_budget("panel open/move/close @2", &mut run);
    }

    #[test]
    #[ignore = "release perf run"]
    fn perf_long_rows_at_2() {
        let mut st = Stage::new(2.0);
        let mut e = rich(true, false, Duration::ZERO);
        warm(&mut st, &mut e);
        let mut run = Run::new();
        for i in 0..200 {
            e.key(key(if (i / 50) % 2 == 0 { "down" } else { "up" }));
            run.push(st.frame(&mut e));
        }
        assert_budget("long rows (ellipsis) scroll @2", &mut run);
    }

    /// Scrolling with the split pane while previews answer 200 ms late: p95 within 5 % (plus
    /// 0.3 ms of timer noise) of the same scroll with previews answered at once.
    #[test]
    #[ignore = "release perf run"]
    fn perf_list_with_late_preview() {
        let scroll = |latency: Duration| {
            let mut st = Stage::new(2.0);
            let mut e = rich(false, true, latency);
            warm(&mut st, &mut e);
            let mut run = Run::new();
            for i in 0..200 {
                if i % 10 == 0 {
                    // let the selection settle: a request goes out, answers land later
                    std::thread::sleep(Duration::from_millis(90));
                    st.frame(&mut e);
                }
                e.key(key(if (i / 50) % 2 == 0 { "down" } else { "up" }));
                run.push(st.frame(&mut e));
            }
            run
        };
        let base = assert_budget(
            "split scroll, preview at once @2",
            &mut scroll(Duration::ZERO),
        );
        let late = assert_budget(
            "split scroll, preview 200 ms late @2",
            &mut scroll(Duration::from_millis(200)),
        );
        if !cfg!(debug_assertions) {
            assert!(
                late <= base * 1.05 + 0.3,
                "late preview p95 {late:.2} ms vs {base:.2} ms"
            );
        }
    }
}

// ---- palette on headless sway: presented frames (docs/plans/palette-ux-parity.md) ----
//
// The real daemon parts in-process (`App` + `LayerShell`, built-in modes, no plugins): show →
// frame callback, and key (wtype) → the committed buffer showing it, from the shell's stats.
// [GUI] needs `sway` and `wtype`; missing = skip.

#[cfg(target_os = "linux")]
mod presented {
    use std::time::{Duration, Instant};

    use magic_palette::app::{App, AppConfig, Queue, RecordFx};
    use magic_palette::shell::Shell;
    use magic_palette::shell::layer::LayerShell;
    use palette_core::paths::{Env, Paths};
    use palette_core::settings::Settings;
    use palette_core::sock::{Cmd, Request};

    use super::{factor, have, p95, sway, wait_for};

    fn ms(d: Duration) -> u64 {
        d.as_micros() as u64
    }

    fn stats_line(name: &str, v: &[Duration]) -> (f64, f64, f64) {
        let mut u: Vec<u64> = v.iter().copied().map(ms).collect();
        u.sort_unstable();
        let p50 = u[u.len() / 2] as f64 / 1e3;
        let max = *u.last().unwrap() as f64 / 1e3;
        let p = p95(&mut u) as f64 / 1e3;
        eprintln!(
            "| {name} ({} samples) | p50 {p50:.2} ms | p95 {p:.2} ms | max {max:.2} ms |",
            v.len()
        );
        (p50, p, max)
    }

    #[test]
    #[ignore = "release perf run [GUI]"]
    fn perf_presented_show_and_keys() {
        if !have("wtype") {
            eprintln!("skip: wtype not installed");
            return;
        }
        let rt = tempfile::tempdir().unwrap();
        let Some((_sway, display)) = sway(rt.path()) else {
            return;
        };
        let socket = rt.path().join(&display);
        let root = tempfile::tempdir().unwrap();
        let p = |s: &str| Some(root.path().join(s).to_string_lossy().into_owned());
        let paths = Paths::from(&Env {
            home: p("home"),
            config: p("config"),
            data: p("data"),
            state: p("state"),
            cache: p("cache"),
            runtime: p("run"),
            uid: 0,
        });
        let queue = Queue::default();
        let (tx, rx) = std::sync::mpsc::channel();
        let q = queue.clone();
        let thread = std::thread::spawn(move || {
            let mut shell = LayerShell::connect_socket(&socket).expect("layer shell");
            let cfg = AppConfig {
                paths,
                settings: Settings::new(),
                fx: Box::new(RecordFx::default()),
                plugins: false,
                exe: None,
                debug: false,
            };
            let mut app = App::new(cfg, shell.waker(), q).expect("app");
            app.prewarm();
            tx.send((shell.waker(), shell.stats())).unwrap();
            shell.run(&mut app).expect("run");
        });
        let (waker, stats) = rx.recv().unwrap();
        let send = |cmd: Cmd| {
            queue.lock().unwrap().push_back(Request {
                cmd,
                sent_at_ms: palette_core::sock::now_ms(),
            });
            waker.wake();
        };
        let shows = || stats.lock().unwrap().show_to_frame.len();

        // first show of a prewarmed app: surface, configure, paint, frame callback
        send(Cmd::Show);
        wait_for("first frame", Duration::from_secs(5), || shows() >= 1);
        let cold = stats.lock().unwrap().show_to_frame[0];
        let cold_commit = stats.lock().unwrap().show_to_commit[0];
        for i in 0..20 {
            send(Cmd::Hide);
            std::thread::sleep(Duration::from_millis(30));
            send(Cmd::Show);
            wait_for("warm frame", Duration::from_secs(5), || shows() >= i + 2);
            std::thread::sleep(Duration::from_millis(30));
        }
        let warm: Vec<Duration> = stats.lock().unwrap().show_to_frame[1..].to_vec();
        let warm_commit: Vec<Duration> = stats.lock().unwrap().show_to_commit[1..].to_vec();

        // typing and moving: one wtype run (first key after its keymap: `-s 500`)
        let before_keys = stats.lock().unwrap().key_to_paint.len();
        let before_paints = stats.lock().unwrap().paints.len();
        let mut args: Vec<String> = ["-s", "500", "-d", "40", ">s commit delta"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        for k in [
            "Down",
            "Down",
            "Down",
            "Up",
            "Next",
            "Prior",
            "BackSpace",
            "BackSpace",
        ] {
            args.extend(["-k".to_string(), k.to_string()]);
        }
        let out = std::process::Command::new("wtype")
            .args(&args)
            .env("XDG_RUNTIME_DIR", rt.path())
            .env("WAYLAND_DISPLAY", &display)
            .output()
            .expect("wtype");
        assert!(out.status.success(), "wtype: {out:?}");
        let t = Instant::now();
        while stats.lock().unwrap().key_to_paint.len() < before_keys + 10
            && t.elapsed() < Duration::from_secs(5)
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(200));
        let (keys, paints) = {
            let s = stats.lock().unwrap();
            (
                s.key_to_paint[before_keys..].to_vec(),
                s.paints[before_paints..].to_vec(),
            )
        };
        send(Cmd::Quit);
        thread.join().unwrap();

        eprintln!("| metric (presented, headless sway 1920x1080@1) | p50 | p95 | max |");
        // Ours: surface + configure round trip + paint + commit. The frame callback adds the
        // compositor's wait for its next refresh (60 Hz here), which no client can avoid.
        let (c50, _, _) = stats_line("show → buffer committed, first show", &[cold_commit]);
        let (_, w95, _) = stats_line("show → buffer committed, warm", &warm_commit);
        stats_line("show → frame callback, first show", &[cold]);
        stats_line("show → frame callback, warm", &warm);
        let (_, k95, _) = stats_line("key → buffer committed", &keys);
        let (_, _, pmax) = stats_line("paint while typing", &paints);
        assert!(keys.len() >= 10, "{} key samples", keys.len());
        if !cfg!(debug_assertions) {
            let f = factor();
            assert!(c50 <= 16.0 * f, "first show {c50:.2} ms");
            assert!(w95 <= 4.0 * f, "warm show p95 {w95:.2} ms");
            assert!(k95 <= 8.0 * f, "key → paint p95 {k95:.2} ms");
            assert!(pmax <= 16.0 * f, "paint max {pmax:.2} ms");
        }
    }
}
