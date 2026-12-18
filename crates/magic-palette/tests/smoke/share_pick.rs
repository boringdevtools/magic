//! `magic-palette share-pick` end to end [GUI] on headless sway (plan share-picker T5): the real
//! binary with a fixture `XDPH_WINDOW_SHARING_LIST`, fake `grim`/`hyprctl`/`slurp` first on PATH,
//! keys from wtype. Waits on `MAGIC_PALETTE_TRACE` lines, never on sleeps. Missing tools (sway
//! grim wtype swaymsg) = skip. `MAGIC_SHARE_PICK_SHOT=<png>` also saves a screenshot of the
//! picker with its previews.

use super::*;

const BIN: &str = env!("CARGO_BIN_EXE_magic-palette");

/// Windows 101-104; 101..103 carry a Hyprland address (stableIds from the fake hyprctl).
const WINDOWS: &str = "101[HC>]kitty[HT>]zsh[HE>]16[HA>]\
102[HC>]firefox[HT>]Docs - Mozilla Firefox[HE>]32[HA>]\
103[HC>]kitty[HT>]vim notes.md[HE>]48[HA>]\
104[HC>]org.gnome.Nautilus[HT>]Home[HE>]0[HA>]";
const OUTPUTS: &str = "10:HEADLESS-1:0:0:1920:1080;";

struct Held(Child);
impl Drop for Held {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn script(dir: &Path, name: &str, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let p = dir.join(name);
    std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Fake tools; `slow` = previews take 5 s (killed at the 2 s limit: monogram tiles only).
fn fake_bin(dir: &Path, slow: bool, slurp: bool) -> PathBuf {
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let colors = [
        [200u8, 60, 60],
        [60, 160, 220],
        [90, 200, 120],
        [220, 180, 60],
    ];
    for (i, c) in colors.iter().enumerate() {
        image::RgbaImage::from_fn(480, 270, |x, y| {
            let band = (x / 60 + y / 45) % 2 == 0;
            let k = if band { 1.0 } else { 0.75 };
            image::Rgba([
                (f32::from(c[0]) * k) as u8,
                (f32::from(c[1]) * k) as u8,
                (f32::from(c[2]) * k) as u8,
                255,
            ])
        })
        .save(dir.join(format!("p{i}.png")))
        .unwrap();
    }
    let d = dir.display();
    let wait = if slow { "sleep 5" } else { ":" };
    script(
        &bin,
        "grim",
        &format!(
            r#"[ "$1" = -h ] && {{ echo '  -T <identifier> Capture a toplevel'; exit 0; }}
{wait}
for a; do last=$a; done
case "$2" in abc) n=0;; def) n=1;; ghi) n=2;; *) n=3;; esac
cp '{d}'/p$n.png "$last""#
        ),
    );
    script(
        &bin,
        "hyprctl",
        r#"case "$1" in
clients) echo '[{"address":"0x10","title":"zsh","class":"kitty","at":[0,0],"size":[1280,720],"stableId":"abc"},{"address":"0x20","title":"Docs - Mozilla Firefox","class":"firefox","at":[0,0],"size":[1920,1080],"stableId":"def"},{"address":"0x30","title":"vim notes.md","class":"kitty","at":[0,0],"size":[960,1080],"stableId":"ghi"}]';;
*) exit 1;;
esac"#,
    );
    if slurp {
        script(&bin, "slurp", "echo 'HEADLESS-1@10,20,300,200'");
    }
    bin
}

struct Run {
    child: Child,
    log: PathBuf,
}

impl Run {
    fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    fn wait_trace(&self, what: &str, f: impl Fn(&str) -> bool) -> String {
        let t = Instant::now();
        loop {
            if let Some(l) = self
                .log()
                .lines()
                .find(|l| l.starts_with("magic-palette: trace share-pick") && f(l))
            {
                return l.to_string();
            }
            assert!(
                t.elapsed() < Duration::from_secs(20),
                "timed out waiting for {what}\n{}",
                self.log()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn finish(self) -> (Option<i32>, String) {
        let out = self.child.wait_with_output().unwrap();
        (out.status.code(), String::from_utf8(out.stdout).unwrap())
    }
}

fn spawn(sway: &Sway, dir: &Path, bin: &Path, args: &[&str], name: &str) -> Run {
    let log = dir.join(format!("{name}.log"));
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let child = sway
        .cmd(BIN)
        .arg("share-pick")
        .args(args)
        .env("PATH", path)
        .env("XDPH_WINDOW_SHARING_LIST", WINDOWS)
        .env("XDPH_OUTPUT_SHARING_LIST", OUTPUTS)
        .env("MAGIC_PALETTE_TRACE", "1")
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env_remove("MAGIC_PALETTE_SHELL")
        .stdout(Stdio::piped())
        .stderr(std::fs::File::create(&log).unwrap())
        .spawn()
        .expect("spawn share-pick");
    Run { child, log }
}

fn perf_factor() -> f64 {
    std::env::var("MAGIC_PALETTE_PERF_FACTOR")
        .ok()
        .and_then(|f| f.parse().ok())
        .unwrap_or(1.0)
}

#[test]
fn e2e_share_pick_window_screen_region_cancel() {
    let Some(sway) = Sway::start() else { return };
    let dir = tempfile::tempdir().unwrap();
    let _kb = sway
        .cmd("wtype")
        .args(["-s", "60000"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(Held)
        .unwrap();

    // 1. Slow grim: the first frame comes from the env list alone, under budget.
    let slow = fake_bin(&dir.path().join("slow"), true, false);
    let r = spawn(&sway, dir.path(), &slow, &["--allow-token"], "window");
    let frame = r.wait_trace("first frame", |l| l.contains(" frame ms="));
    let ms: f64 = frame.rsplit('=').next().unwrap().parse().unwrap();
    eprintln!("share-pick start -> first frame: {ms:.1} ms");
    let budget = 300.0 * perf_factor();
    // Debug builds measured 134-141 ms on headless sway (4 vCPU): asserted in both profiles.
    assert!(ms <= budget, "first frame {ms} ms > {budget} ms");
    r.wait_trace("first model", |l| l.contains("tiles=4"));
    sway.run("wtype", &["-s", "500", "kit"]);
    r.wait_trace("filter", |l| {
        l.contains(r#"filter="kit""#) && l.contains("tiles=2")
    });
    sway.run("wtype", &["-s", "200", "-k", "Return"]);
    let (code, out) = r.finish();
    assert_eq!(out, "[SELECTION]r/window:103\n");
    assert_eq!(code, Some(0));

    // 2. Fast grim: previews swap in; Shift+Tab twice = Screens (Region last), Enter.
    let fast = fake_bin(&dir.path().join("fast"), false, true);
    let r = spawn(&sway, dir.path(), &fast, &[], "screen");
    r.wait_trace("previews", |l| l.contains("images=4"));
    if let Some(shot) = std::env::var_os("MAGIC_SHARE_PICK_SHOT") {
        // The trace line comes before the paint: give the compositor a moment (screenshot only).
        std::thread::sleep(Duration::from_millis(500));
        let png = dir.path().join("shot.png");
        sway.run("grim", &[png.to_str().unwrap()]);
        std::fs::copy(&png, &shot).unwrap();
        eprintln!("screenshot: {}", PathBuf::from(shot).display());
    }
    #[rustfmt::skip]
    sway.run("wtype", &[
        "-s", "500", "-M", "shift", "-k", "Tab", "-k", "Tab", "-m", "shift",
    ]);
    r.wait_trace("screens chip", |l| l.contains(r#"chip="Screens""#));
    sway.run("wtype", &["-s", "200", "-k", "Return"]);
    let (code, out) = r.finish();
    assert_eq!(out, "[SELECTION]/screen:HEADLESS-1\n");
    assert_eq!(code, Some(0));

    // 3. Region: hide, fake slurp, answer.
    let r = spawn(&sway, dir.path(), &fast, &["--allow-token"], "region");
    r.wait_trace("first model", |l| l.contains("tiles=4"));
    #[rustfmt::skip]
    sway.run("wtype", &["-s", "500", "-M", "shift", "-k", "Tab", "-m", "shift"]);
    r.wait_trace("region chip", |l| l.contains(r#"chip="Region""#));
    sway.run("wtype", &["-s", "200", "-k", "Return"]);
    let (code, out) = r.finish();
    assert_eq!(out, "[SELECTION]r/region:HEADLESS-1@10,20,300,200\n");
    assert_eq!(code, Some(0));

    // 4. Esc: nothing on stdout, exit 1.
    let r = spawn(&sway, dir.path(), &fast, &["--allow-token"], "cancel");
    r.wait_trace("first model", |l| l.contains("tiles=4"));
    sway.run("wtype", &["-s", "500", "-k", "Escape"]);
    let (code, out) = r.finish();
    assert_eq!(out, "");
    assert_eq!(code, Some(1));
}

#[test]
fn e2e_share_pick_list_and_usage() {
    // No window: `--list` JSON and exit 2 for bad argv (no sway needed).
    let dir = tempfile::tempdir().unwrap();
    let bin = fake_bin(dir.path(), false, false);
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let out = Command::new(BIN)
        .args(["share-pick", "--list", "--allow-token"])
        .env("PATH", &path)
        .env("XDPH_WINDOW_SHARING_LIST", WINDOWS)
        .env("XDPH_OUTPUT_SHARING_LIST", OUTPUTS)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["windows"].as_array().unwrap().len(), 4);
    assert_eq!(v["windows"][0]["stableId"], "abc");
    assert_eq!(v["windows"][3]["stableId"], serde_json::Value::Null);
    assert_eq!(v["windows"][3]["app"], "nautilus");
    assert_eq!(v["outputs"][0]["name"], "HEADLESS-1");
    assert_eq!(v["grim_t"], true);
    assert_eq!(v["restore"], true);
    let out = Command::new(BIN)
        .args(["share-pick", "--bogus"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    // UI cannot start (no display, forced winit fails or layer missing): exit 3, empty stdout.
    let out = Command::new(BIN)
        .args(["share-pick"])
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .env("MAGIC_PALETTE_SHELL", "layer")
        .env("XDG_RUNTIME_DIR", dir.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    assert!(out.stdout.is_empty());
}
