//! `magic-palette annotate` end to end [GUI] on headless sway: the real binary opens its
//! `magic shot` window, keys come from wtype, the drag from a virtual pointer (`vptr`); checks the
//! JSON line and the full-resolution PNG. Missing tools (sway grim wtype swaymsg) = skip.

use super::*;

const BIN: &str = env!("CARGO_BIN_EXE_magic-palette");

/// The `magic shot` window's content rect (x, y, w, h) in the tree, once mapped.
fn shot_rect(sway: &Sway) -> Option<(f64, f64, f64, f64)> {
    let o = sway.cmd("swaymsg").args(["-t", "get_tree"]).output().ok()?;
    let tree: serde_json::Value = serde_json::from_slice(&o.stdout).ok()?;
    fn find(n: &serde_json::Value) -> Option<&serde_json::Value> {
        if n["name"] == "magic shot" && n["pid"].is_number() {
            return Some(n);
        }
        ["nodes", "floating_nodes"]
            .iter()
            .filter_map(|k| n[k].as_array())
            .flatten()
            .find_map(find)
    }
    let n = find(&tree)?;
    let (r, w) = (&n["rect"], &n["window_rect"]);
    let f = |v: &serde_json::Value| v.as_f64().unwrap_or(0.0);
    let rect = (
        f(&r["x"]) + f(&w["x"]),
        f(&r["y"]) + f(&w["y"]),
        f(&w["width"]),
        f(&w["height"]),
    );
    (rect.2 > 0.0).then_some(rect)
}

fn spawn(sway: &Sway, dir: &Path, extra: &[&str]) -> Child {
    sway.cmd(BIN)
        .arg("annotate")
        .args(["--in", dir.join("in.png").to_str().unwrap()])
        .args(["--out", dir.join("out.png").to_str().unwrap()])
        .args(extra)
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn annotate")
}

fn finish(child: Child) -> String {
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "exit {:?}", out.status);
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn e2e_annotate_keys_drag_save_and_cancel() {
    let Some(sway) = Sway::start() else { return };
    let dir = tempfile::tempdir().unwrap();
    image::RgbaImage::from_pixel(300, 200, image::Rgba([255, 255, 255, 255]))
        .save(dir.path().join("in.png"))
        .unwrap();
    let _kb = sway
        .cmd("wtype")
        .args(["-s", "60000"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(Held)
        .unwrap();

    // No title bar: the tree rect is then the content rect.
    sway.run("swaymsg", &["default_border none"]);
    // Pointer first: the client binds wl_pointer when it starts.
    let mut ptr = super::vptr::VPtr::new(&sway.socket);

    // Run 1: arrow, color 5 (index 4), drag, Enter = --action save.
    let child = spawn(&sway, dir.path(), &["--tool", "rect", "--action", "save"]);
    let mut rect = None;
    wait_for("magic shot window", Duration::from_secs(15), || {
        rect = shot_rect(&sway);
        rect.is_some()
    });
    let (x, y, w, h) = rect.unwrap();
    std::thread::sleep(Duration::from_millis(300));
    sway.run("wtype", &["-s", "500", "a5"]);
    // Image at 1:1, centred above the 44 px bar.
    let (ox, oy) = (
        x + ((w - 300.0) / 2.0).floor(),
        y + ((h - 44.0 - 200.0) / 2.0).floor(),
    );
    let at = |px: f64, py: f64| ((ox + px) as u32, (oy + py) as u32);
    let (sx, sy) = at(40.0, 100.0);
    ptr.move_to(sx, sy);
    ptr.left(true);
    for i in 1..=10 {
        let (px, py) = at(40.0 + 22.0 * i as f64, 100.0);
        ptr.move_to(px, py);
    }
    ptr.left(false);
    sway.run("wtype", &["-s", "200", "-k", "Return"]);
    let line = finish(child);
    assert_eq!(line.trim(), r#"{"action":"save","color":4,"tool":"arrow"}"#);
    let out = image::open(dir.path().join("out.png")).unwrap().to_rgba8();
    assert_eq!(out.dimensions(), (300, 200), "full resolution");
    assert_eq!(
        out.get_pixel(120, 100).0,
        [0x00, 0xac, 0xc1, 255],
        "arrow shaft"
    );
    assert_eq!(out.get_pixel(5, 5).0, [255, 255, 255, 255]);

    // Run 2: Esc = cancel, nothing written.
    std::fs::remove_file(dir.path().join("out.png")).unwrap();
    let child = spawn(&sway, dir.path(), &[]);
    wait_for("magic shot window", Duration::from_secs(15), || {
        shot_rect(&sway).is_some()
    });
    std::thread::sleep(Duration::from_millis(300));
    sway.run("wtype", &["-s", "500", "-k", "Escape"]);
    assert_eq!(
        finish(child).trim(),
        r#"{"action":"cancel","color":0,"tool":"arrow"}"#
    );
    assert!(!dir.path().join("out.png").exists());

    // Run 3: click the Save button (same line as Ctrl+S).
    let child = spawn(&sway, dir.path(), &[]);
    let mut rect = None;
    wait_for("magic shot window", Duration::from_secs(15), || {
        rect = shot_rect(&sway);
        rect.is_some()
    });
    let (x, y, w, h) = rect.unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let cells = magic_palette::annotate::draw::bar_layout(w as f32, 10, 1.0);
    let r = cells
        .iter()
        .find(|(b, _)| *b == magic_palette::annotate::draw::BarHit::Save)
        .unwrap()
        .1;
    let (bx, by) = (
        x + r[0] as f64 + r[2] as f64 / 2.0,
        y + h - 44.0 + r[1] as f64 + r[3] as f64 / 2.0,
    );
    ptr.move_to(bx as u32, by as u32);
    ptr.left(true);
    ptr.left(false);
    assert_eq!(
        finish(child).trim(),
        r#"{"action":"save","color":0,"tool":"arrow"}"#
    );
    assert!(dir.path().join("out.png").exists());
}

/// Kills the held virtual keyboard on drop.
struct Held(Child);
impl Drop for Held {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
