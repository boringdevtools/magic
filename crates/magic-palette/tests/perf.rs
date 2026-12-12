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
