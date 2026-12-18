//! magic-palette integration tests: smoke.
//!
//! Owner: T1.5 (layer), T1.6 (winit) (docs/plans/palette-3-plan.md). [GUI]: the layer part needs
//! `sway` (headless, pixman), `grim`, `wtype`; the winit part `Xvfb`. Missing tools = skip.

mod smoke {
    use std::collections::VecDeque;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use magic_palette::shell::{Flow, Handler, Shell, ShellEvent, Surface};

    pub fn have(tool: &str) -> bool {
        Command::new("sh")
            .args(["-c", &format!("command -v {tool}")])
            .stdout(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    pub fn wait_for(what: &str, limit: Duration, mut f: impl FnMut() -> bool) {
        let t = Instant::now();
        while !f() {
            assert!(t.elapsed() < limit, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Commands the test thread queues for the shell thread (delivered on `wake`).
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub enum Cmd {
        Show,
        Hide,
        Quit,
    }

    /// Records every event; obeys queued commands on `Wake`; paints a solid panel.
    pub struct Rec {
        pub cmds: Arc<Mutex<VecDeque<Cmd>>>,
        pub events: Arc<Mutex<Vec<ShellEvent>>>,
        pub doc: cascivo_blitz::InteractiveDocument,
    }

    impl Rec {
        pub fn new() -> Self {
            let html = "<html><body style=\"margin:0;background:#e00000\">\
                        <div style=\"color:white;font-size:20px\">magic palette smoke</div>\
                        </body></html>";
            let doc = cascivo_blitz::App::from_html(html, cascivo_blitz::Options::default())
                .build()
                .expect("smoke document");
            Rec {
                cmds: Arc::default(),
                events: Arc::default(),
                doc,
            }
        }
    }

    impl Handler for Rec {
        fn event(&mut self, shell: &mut dyn Shell, ev: ShellEvent) -> Flow {
            if ev == ShellEvent::Wake {
                let cmds: Vec<Cmd> = self.cmds.lock().unwrap().drain(..).collect();
                for c in cmds {
                    match c {
                        Cmd::Show => {
                            shell.show().expect("show");
                            shell.redraw(Surface::Palette);
                        }
                        Cmd::Hide => shell.hide(),
                        Cmd::Quit => return Flow::Exit,
                    }
                }
                return Flow::Continue;
            }
            if matches!(ev, ShellEvent::Resized { .. }) {
                self.doc.resolve(0.0);
                shell.redraw(Surface::Palette);
            }
            self.events.lock().unwrap().push(ev);
            Flow::Continue
        }

        fn document(&mut self, surface: Surface) -> Option<&mut blitz_dom::BaseDocument> {
            (surface == Surface::Palette).then_some(&mut self.doc)
        }
    }

    /// RGB of pixel (x, y) from a binary PPM (P6, maxval 255) as grim writes it.
    pub fn ppm_pixel(data: &[u8], x: usize, y: usize) -> [u8; 3] {
        let mut fields = Vec::new();
        let mut i = 0;
        while fields.len() < 4 {
            while data[i].is_ascii_whitespace() {
                i += 1;
            }
            let start = i;
            while !data[i].is_ascii_whitespace() {
                i += 1;
            }
            fields.push(String::from_utf8_lossy(&data[start..i]).into_owned());
        }
        assert_eq!(fields[0], "P6");
        let w: usize = fields[1].parse().unwrap();
        let px = &data[i + 1 + (y * w + x) * 3..][..3];
        [px[0], px[1], px[2]]
    }

    /// A private headless sway; killed on drop.
    pub struct Sway {
        child: Child,
        pub runtime: tempfile::TempDir,
        pub socket: PathBuf,
    }

    impl Sway {
        pub fn start() -> Option<Sway> {
            Self::start_scaled("1")
        }

        pub fn start_scaled(scale: &str) -> Option<Sway> {
            for tool in ["sway", "grim", "wtype", "swaymsg"] {
                if !have(tool) {
                    eprintln!("skip: {tool} not installed (plan rule 7)");
                    return None;
                }
            }
            let runtime = tempfile::tempdir().unwrap();
            let cfg = runtime.path().join("sway.cfg");
            std::fs::write(
                &cfg,
                format!("output HEADLESS-1 resolution 1920x1080 scale {scale}\n"),
            )
            .unwrap();
            let child = Command::new("sway")
                .args(["-c"])
                .arg(&cfg)
                .env("XDG_RUNTIME_DIR", runtime.path())
                .env("WLR_BACKENDS", "headless")
                .env("WLR_LIBINPUT_NO_DEVICES", "1")
                .env("WLR_RENDERER", "pixman")
                .env_remove("WAYLAND_DISPLAY")
                .env_remove("DISPLAY")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn sway");
            let mut s = Sway {
                child,
                socket: PathBuf::new(),
                runtime,
            };
            let dir = s.runtime.path().to_path_buf();
            wait_for("sway socket", Duration::from_secs(10), || {
                std::fs::read_dir(&dir).unwrap().flatten().any(|e| {
                    let n = e.file_name().to_string_lossy().into_owned();
                    n.starts_with("wayland-") && !n.ends_with(".lock")
                })
            });
            let name = std::fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .find(|n| n.starts_with("wayland-") && !n.ends_with(".lock"))
                .unwrap();
            s.socket = dir.join(&name);
            Some(s)
        }

        /// Run a client tool against this compositor.
        pub fn cmd(&self, prog: &str) -> Command {
            let mut c = Command::new(prog);
            c.env("XDG_RUNTIME_DIR", self.runtime.path())
                .env("WAYLAND_DISPLAY", self.socket.file_name().unwrap());
            if prog == "swaymsg" {
                let ipc = std::fs::read_dir(self.runtime.path())
                    .unwrap()
                    .flatten()
                    .map(|e| e.path())
                    .find(|p| {
                        p.file_name()
                            .is_some_and(|n| n.to_string_lossy().starts_with("sway-ipc"))
                    });
                if let Some(ipc) = ipc {
                    c.env("SWAYSOCK", ipc);
                }
            }
            c
        }

        pub fn run(&self, prog: &str, args: &[&str]) {
            let st = self.cmd(prog).args(args).status().expect(prog);
            assert!(st.success(), "{prog} {args:?} failed");
        }

        pub fn grab(&self, out: &Path) -> Vec<u8> {
            self.run("grim", &["-t", "ppm", out.to_str().unwrap()]);
            std::fs::read(out).unwrap()
        }
    }

    impl Drop for Sway {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    /// T5.1: the daemon binary end to end (`cargo nextest run -p magic-palette -E 'test(/e2e/)'`).
    #[cfg(target_os = "linux")]
    #[path = "e2e.rs"]
    mod e2e;

    /// `magic-palette annotate` window (`-E 'test(/e2e_annotate/)'`).
    #[cfg(target_os = "linux")]
    #[path = "annotate.rs"]
    mod annotate;

    /// `magic-palette share-pick` (xdph picker, `-E 'test(/e2e_share_pick/)'`).
    #[cfg(target_os = "linux")]
    #[path = "share_pick.rs"]
    mod share_pick;

    /// E3.1 / E3.2: the built-in editor toplevel (`-E 'test(/toplevel_layer|toplevel_winit/)'`).
    #[path = "toplevel.rs"]
    mod toplevel;

    #[cfg(target_os = "linux")]
    /// A long-lived virtual pointer (zwlr_virtual_pointer_v1): headless sway has no pointer
    /// device, and per-call tools (wlrctl) race the client's wl_pointer bind.
    pub mod vptr {
        use smithay_client_toolkit::reexports::client::{
            Connection, Dispatch, EventQueue, QueueHandle,
            globals::{GlobalListContents, registry_queue_init},
            protocol::{wl_pointer::ButtonState, wl_registry::WlRegistry, wl_seat::WlSeat},
        };
        use smithay_client_toolkit::reexports::protocols_wlr::virtual_pointer::v1::client::{
            zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1,
            zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1,
        };

        pub struct S;
        impl Dispatch<WlRegistry, GlobalListContents> for S {
            fn event(
                _: &mut S,
                _: &WlRegistry,
                _: <WlRegistry as smithay_client_toolkit::reexports::client::Proxy>::Event,
                _: &GlobalListContents,
                _: &Connection,
                _: &QueueHandle<S>,
            ) {
            }
        }
        impl Dispatch<WlSeat, ()> for S {
            fn event(
                _: &mut S,
                _: &WlSeat,
                _: <WlSeat as smithay_client_toolkit::reexports::client::Proxy>::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<S>,
            ) {
            }
        }
        smithay_client_toolkit::reexports::client::delegate_noop!(S: ignore ZwlrVirtualPointerManagerV1);
        smithay_client_toolkit::reexports::client::delegate_noop!(S: ignore ZwlrVirtualPointerV1);

        pub struct VPtr {
            q: EventQueue<S>,
            p: ZwlrVirtualPointerV1,
            t: u32,
        }

        impl VPtr {
            pub fn new(socket: &std::path::Path) -> VPtr {
                let conn = Connection::from_socket(
                    std::os::unix::net::UnixStream::connect(socket).unwrap(),
                )
                .unwrap();
                let (globals, mut q) = registry_queue_init::<S>(&conn).unwrap();
                let qh = q.handle();
                let seat: WlSeat = globals.bind(&qh, 1..=7, ()).unwrap();
                let m: ZwlrVirtualPointerManagerV1 = globals.bind(&qh, 1..=2, ()).unwrap();
                let p = m.create_virtual_pointer(Some(&seat), &qh, ());
                q.roundtrip(&mut S).unwrap();
                VPtr { q, p, t: 0 }
            }

            fn sync(&mut self) {
                self.p.frame();
                self.q.roundtrip(&mut S).unwrap();
            }

            pub fn click(&mut self, x: u32, y: u32) {
                self.t += 10;
                self.p.motion_absolute(self.t, x, y, 1920, 1080);
                self.sync();
                self.p.button(self.t, 0x110, ButtonState::Pressed);
                self.sync();
                self.p.button(self.t + 5, 0x110, ButtonState::Released);
                self.sync();
            }
            /// Move to `(x, y)` on the 1920x1080 output.
            pub fn move_to(&mut self, x: u32, y: u32) {
                self.t += 10;
                self.p.motion_absolute(self.t, x, y, 1920, 1080);
                self.sync();
            }

            /// Press (`true`) or release the left button.
            pub fn left(&mut self, pressed: bool) {
                self.t += 10;
                let st = if pressed {
                    ButtonState::Pressed
                } else {
                    ButtonState::Released
                };
                self.p.button(self.t, 0x110, st);
                self.sync();
            }
        }
    }

    #[cfg(target_os = "linux")]
    mod layer {
        use super::*;
        use magic_palette::shell::layer::LayerShell;

        use super::vptr;

        fn keys(events: &[ShellEvent]) -> Vec<String> {
            events
                .iter()
                .filter_map(|e| match e {
                    ShellEvent::Key(k) => Some(k.to_string()),
                    ShellEvent::Text(t) => Some(format!("text:{t}")),
                    ShellEvent::Outside => Some("outside".into()),
                    ShellEvent::Pointer {
                        pressed: Some(p), ..
                    } => Some(format!("pointer:{p}")),
                    _ => None,
                })
                .collect()
        }

        #[test]
        fn show_frame_keys_hide() {
            let Some(sway) = Sway::start() else { return };
            let socket = sway.socket.clone();
            let (tx, rx) = std::sync::mpsc::channel();
            let thread = std::thread::spawn(move || {
                let mut rec = Rec::new();
                let mut shell = LayerShell::connect_socket(&socket).expect("layer shell");
                let shared = (rec.cmds.clone(), rec.events.clone());
                tx.send((shell.waker(), shell.stats(), shared)).unwrap();
                shell.run(&mut rec).expect("run");
            });
            let (waker, stats, (cmds, events)) = rx.recv().unwrap();
            let send = |c: Cmd| {
                cmds.lock().unwrap().push_back(c);
                waker.wake();
            };

            // show → first frame
            send(Cmd::Show);
            wait_for("first frame", Duration::from_secs(5), || {
                !stats.lock().unwrap().show_to_frame.is_empty()
            });
            let first = stats.lock().unwrap().show_to_frame[0];
            eprintln!(
                "show → frame: {:.1} ms (paint {:.1} ms)",
                first.as_secs_f64() * 1e3,
                stats.lock().unwrap().last_paint.as_secs_f64() * 1e3
            );
            if !cfg!(debug_assertions) {
                let factor: f64 = std::env::var("MAGIC_PALETTE_PERF_FACTOR")
                    .ok()
                    .and_then(|f| f.parse().ok())
                    .unwrap_or(1.0);
                assert!(
                    first.as_secs_f64() * 1e3 <= 30.0 * factor,
                    "show → frame {first:?}"
                );
            }

            // grim: panel red at the centre, dimmed backdrop in the corner.
            let shot = sway.runtime.path().join("shot.ppm");
            let img = sway.grab(&shot);
            let centre = ppm_pixel(&img, 960, 600);
            let corner = ppm_pixel(&img, 5, 5);
            assert!(centre[0] > 200 && centre[1] < 40, "panel pixel {centre:?}");
            assert!(corner[0] < 60, "backdrop pixel {corner:?}");
            let resized = events
                .lock()
                .unwrap()
                .iter()
                .find_map(|e| match e {
                    ShellEvent::Resized {
                        width,
                        height,
                        scale,
                    } => Some((*width, *height, *scale)),
                    _ => None,
                })
                .expect("resized");
            assert_eq!(resized, (720, 460, 1.0));

            // keys via the virtual keyboard
            // One wtype run: its virtual keyboard appears as a new seat capability; the leading
            // sleep lets the shell bind wl_keyboard before the first key.
            #[rustfmt::skip]
            sway.run("wtype", &[
                "-s", "500", "ab", "-k", "Escape", "-M", "ctrl", "s", "-m", "ctrl",
                "-M", "shift", "-k", "Return", "-m", "shift",
            ]);
            let t = Instant::now();
            while keys(&events.lock().unwrap()).len() < 5 && t.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(10));
            }
            let got = keys(&events.lock().unwrap());
            assert_eq!(
                got,
                ["text:a", "text:b", "esc", "ctrl+s", "shift+enter"],
                "{got:?}"
            );

            // Ctrl+V reads the wl_data_device selection (wl-copy, if installed).
            if have("wl-copy") {
                events.lock().unwrap().clear();
                sway.run("wl-copy", &["pasted text"]);
                std::thread::sleep(Duration::from_millis(200));
                sway.run("wtype", &["-s", "500", "-M", "ctrl", "v", "-m", "ctrl"]);
                wait_for("paste", Duration::from_secs(5), || {
                    !keys(&events.lock().unwrap()).is_empty()
                });
                assert_eq!(keys(&events.lock().unwrap()), ["text:pasted text"]);
            } else {
                eprintln!("skip paste: wl-copy not installed");
            }

            // pointer: outside the panel = Outside, inside = press/release (panel-relative).
            let mut vp = vptr::VPtr::new(&sway.socket);
            std::thread::sleep(Duration::from_millis(300)); // shell binds wl_pointer
            events.lock().unwrap().clear();
            vp.click(10, 10);
            vp.click(960, 540);
            wait_for("pointer", Duration::from_secs(5), || {
                keys(&events.lock().unwrap()).len() >= 3
            });
            let got = keys(&events.lock().unwrap());
            assert_eq!(got, ["outside", "pointer:true", "pointer:false"], "{got:?}");
            let at = events.lock().unwrap().iter().find_map(|e| match e {
                ShellEvent::Pointer {
                    x,
                    y,
                    pressed: Some(true),
                } => Some((*x, *y)),
                _ => None,
            });
            assert_eq!(at, Some((360.0, 230.0)), "panel-relative position");

            // repaint after a redraw: panel rect damage only (frames counted)
            let frames = stats.lock().unwrap().frames;
            assert!(frames >= 1);

            // hide → surface gone (backdrop no longer dimmed, no panel)
            send(Cmd::Hide);
            std::thread::sleep(Duration::from_millis(200));
            let img = sway.grab(&shot);
            let centre = ppm_pixel(&img, 960, 600);
            assert!(centre[0] < 100, "after hide {centre:?}");

            // show again → a new surface paints
            send(Cmd::Show);
            wait_for("second frame", Duration::from_secs(5), || {
                stats.lock().unwrap().show_to_frame.len() >= 2
            });
            let img = sway.grab(&shot);
            assert!(ppm_pixel(&img, 960, 600)[0] > 200);
            eprintln!(
                "second show → frame: {:.1} ms",
                stats.lock().unwrap().show_to_frame[1].as_secs_f64() * 1e3
            );

            send(Cmd::Quit);
            thread.join().unwrap();
        }

        #[test]
        fn fractional_scale() {
            let Some(sway) = Sway::start_scaled("1.5") else {
                return;
            };
            let socket = sway.socket.clone();
            let (tx, rx) = std::sync::mpsc::channel();
            let thread = std::thread::spawn(move || {
                let mut rec = Rec::new();
                let mut shell = LayerShell::connect_socket(&socket).expect("layer shell");
                let shared = (rec.cmds.clone(), rec.events.clone());
                tx.send((shell.waker(), shell.stats(), shared)).unwrap();
                shell.run(&mut rec).expect("run");
            });
            let (waker, stats, (cmds, events)) = rx.recv().unwrap();
            cmds.lock().unwrap().push_back(Cmd::Show);
            waker.wake();
            wait_for("first frame", Duration::from_secs(5), || {
                !stats.lock().unwrap().show_to_frame.is_empty()
            });
            let scale = events.lock().unwrap().iter().find_map(|e| match e {
                ShellEvent::Resized {
                    width,
                    height,
                    scale,
                } => Some((*width, *height, *scale)),
                _ => None,
            });
            // 1920x1080 px at 1.5 = 1280x720 logical; panel 720 x min(460, 70% of 720).
            assert_eq!(scale, Some((720, 460, 1.5)));
            let img = sway.grab(&sway.runtime.path().join("shot.ppm"));
            let centre = ppm_pixel(&img, 960, 540);
            assert!(centre[0] > 200 && centre[1] < 40, "panel pixel {centre:?}");
            // panel edge in buffer px: x = (1280 - 720) / 2 * 1.5 = 420
            assert!(ppm_pixel(&img, 424, 540)[0] > 200 && ppm_pixel(&img, 416, 540)[0] < 60);
            cmds.lock().unwrap().push_back(Cmd::Quit);
            waker.wake();
            thread.join().unwrap();
        }
    }

    /// winit shell under Xvfb. The parent starts Xvfb and re-runs this binary for `child` with
    /// `DISPLAY` set (edition 2024 `set_var` is `unsafe`, which the crate forbids).
    mod winit {
        use super::*;
        use magic_palette::shell::winit::WinitShell;

        const CHILD_ENV: &str = "MAGIC_PALETTE_SMOKE_X";

        /// RGB at (x, y) of an `xwd -root` dump (ZPixmap, 24 or 32 bpp, B G R order when LSB).
        fn xwd_pixel(d: &[u8], x: usize, y: usize) -> [u8; 3] {
            let be = |o: usize| u32::from_be_bytes(d[o..o + 4].try_into().unwrap()) as usize;
            let (header, bpp, bpl, ncolors, byte_order) = (be(0), be(44), be(48), be(76), be(28));
            assert!(bpp == 24 || bpp == 32, "xwd bpp {bpp}");
            let off = header + ncolors * 12 + y * bpl + x * (bpp / 8);
            let p = &d[off..off + 3];
            if byte_order == 0 {
                [p[2], p[1], p[0]]
            } else {
                [p[0], p[1], p[2]]
            }
        }

        #[test]
        fn xvfb() {
            for tool in ["Xvfb", "xdotool", "xwd", "xwininfo"] {
                if !have(tool) {
                    eprintln!("skip: {tool} not installed");
                    return;
                }
            }
            let n = 90 + std::process::id() % 100;
            let mut x = Command::new("Xvfb")
                .args([
                    &format!(":{n}"),
                    "-screen",
                    "0",
                    "1920x1080x24",
                    "-nolisten",
                    "tcp",
                ])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("Xvfb");
            wait_for("Xvfb", Duration::from_secs(10), || {
                Path::new(&format!("/tmp/.X11-unix/X{n}")).exists()
            });
            let log = tempfile::NamedTempFile::new().unwrap();
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "smoke::winit::child", "--ignored", "--nocapture"])
                .env("DISPLAY", format!(":{n}"))
                .env_remove("WAYLAND_DISPLAY")
                .env(CHILD_ENV, "1")
                .stdout(log.reopen().unwrap())
                .stderr(log.reopen().unwrap())
                .spawn()
                .unwrap();
            let t = Instant::now();
            let status = loop {
                if let Some(st) = child.try_wait().unwrap() {
                    break Some(st);
                }
                if t.elapsed() > Duration::from_secs(60) {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(50));
            };
            let _ = x.kill();
            let _ = x.wait();
            let text = std::fs::read_to_string(log.path()).unwrap_or_default();
            eprintln!("{text}");
            let st = status.expect("child timed out after 60 s");
            assert!(st.success() && text.contains("1 passed"), "child failed");
        }

        fn xdo(args: &[&str]) -> String {
            let out = Command::new("xdotool")
                .args(args)
                .output()
                .expect("xdotool");
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        }

        fn wininfo(id: &str) -> String {
            let out = Command::new("xwininfo").args(["-id", id]).output().unwrap();
            String::from_utf8_lossy(&out.stdout).into_owned()
        }

        fn texts(events: &[ShellEvent]) -> Vec<String> {
            events
                .iter()
                .filter_map(|e| match e {
                    ShellEvent::Key(k) => Some(k.to_string()),
                    ShellEvent::Text(t) => Some(format!("text:{t}")),
                    ShellEvent::Pointer {
                        pressed: Some(p),
                        x,
                        y,
                    } => Some(format!("pointer:{p}@{x:.0},{y:.0}")),
                    _ => None,
                })
                .collect()
        }

        #[test]
        #[ignore = "run by smoke::winit::xvfb with DISPLAY set"]
        fn child() {
            if std::env::var_os(CHILD_ENV).is_none() {
                return;
            }
            let mut shell = WinitShell::new(true).expect("winit shell");
            let mut rec = Rec::new();
            let (cmds, events) = (rec.cmds.clone(), rec.events.clone());
            let waker = shell.waker();
            let driver = std::thread::spawn(move || {
                let send = |c: Cmd| {
                    cmds.lock().unwrap().push_back(c);
                    waker.wake();
                };
                // Always end the loop, also when an assertion fails.
                let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    send(Cmd::Show);
                    let mut id = String::new();
                    wait_for("window", Duration::from_secs(10), || {
                        id = xdo(&["search", "--onlyvisible", "--name", "^magic-palette$"]);
                        !id.is_empty()
                    });
                    let info = wininfo(&id);
                    assert!(
                        info.contains("Width: 720") && info.contains("Height: 460"),
                        "{info}"
                    );
                    assert!(
                        info.contains("Absolute upper-left X:  600"),
                        "centred: {info}"
                    );
                    assert!(
                        info.contains("Absolute upper-left Y:  310"),
                        "centred: {info}"
                    );
                    std::thread::sleep(Duration::from_millis(300));
                    let dump = Command::new("xwd")
                        .args(["-root", "-silent"])
                        .output()
                        .unwrap()
                        .stdout;
                    let px = xwd_pixel(&dump, 960, 540);
                    assert!(px[0] > 200 && px[1] < 40, "panel pixel {px:?}");

                    xdo(&["windowfocus", "--sync", &id]);
                    xdo(&["type", "--window", &id, "ab"]);
                    xdo(&["key", "--window", &id, "Escape", "ctrl+s", "shift+Return"]);
                    xdo(&["mousemove", "960", "540", "click", "1"]);
                    let mut want = vec![
                        "text:a",
                        "text:b",
                        "esc",
                        "ctrl+s",
                        "shift+enter",
                        "pointer:true@360,230",
                        "pointer:false@360,230",
                    ];
                    if have("xclip") {
                        let mut c = Command::new("xclip")
                            // -l 1: serve one paste, then exit; no inherited stdio (it forks).
                            .args(["-selection", "clipboard", "-l", "1"])
                            .stdin(Stdio::piped())
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .spawn()
                            .unwrap();
                        use std::io::Write;
                        c.stdin.take().unwrap().write_all(b"pasted").unwrap();
                        c.wait().unwrap();
                        xdo(&["key", "--window", &id, "ctrl+v"]);
                        want.push("text:pasted");
                    }
                    let n = want.len();
                    let t = Instant::now();
                    while texts(&events.lock().unwrap()).len() < n
                        && t.elapsed() < Duration::from_secs(5)
                    {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    let got = texts(&events.lock().unwrap());
                    assert_eq!(got, want, "{got:?}");

                    send(Cmd::Hide);
                    std::thread::sleep(Duration::from_millis(300));
                    assert!(
                        wininfo(&id).contains("IsUnMapped"),
                        "hidden: {}",
                        wininfo(&id)
                    );
                    send(Cmd::Show);
                    std::thread::sleep(Duration::from_millis(300));
                    assert!(wininfo(&id).contains("IsViewable"), "re-shown");
                }));
                send(Cmd::Quit);
                if let Err(p) = res {
                    std::panic::resume_unwind(p);
                }
            });
            shell.run(&mut rec).expect("run");
            driver.join().expect("driver");
        }
    }

    /// T3.3 gate: spawn → editor visible on headless sway (`foot` + a scripted editor), write →
    /// `changed` ≤ 400 ms + poll, exit → `hidden`.
    #[cfg(target_os = "linux")]
    mod editor {
        use super::*;
        use magic_palette::shell::toplevel::{EditorWindow, editor_argv};
        use magic_palette::shell::{Toplevel, Wake};
        use magic_palette::ui::editor::Out;

        struct Ping(std::sync::mpsc::Sender<()>);
        impl Wake for Ping {
            fn wake(&self) {
                let _ = self.0.send(());
            }
        }

        #[test]
        fn foot_on_sway() {
            if !have("foot") {
                eprintln!("skip: foot not installed");
                return;
            }
            let Some(sway) = Sway::start() else { return };
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("editor/kaihuman.braindump.md");
            let mark = dir.path().join("go");
            // "Editor": waits for the test's go, appends a line, waits, exits.
            let fake = dir.path().join("fake-editor.sh");
            std::fs::write(
                &fake,
                format!(
                    "while [ ! -e {m} ]; do sleep 0.05; done\nprintf ' edited' >> \"$1\"\nsleep 1\n",
                    m = mark.display()
                ),
            )
            .unwrap();
            let spec = Toplevel {
                title: "kaihuman-braindump".into(),
                width: 760,
                height: 520,
                min: (0, 0),
            };
            let editor = format!("sh {}", fake.display());
            let mut argv = vec![
                "env".to_string(),
                format!("XDG_RUNTIME_DIR={}", sway.runtime.path().display()),
                format!(
                    "WAYLAND_DISPLAY={}",
                    sway.socket.file_name().unwrap().to_string_lossy()
                ),
            ];
            argv.extend(editor_argv(&["foot".to_string()], &spec, &editor, &file));
            let (tx, rx) = std::sync::mpsc::channel();
            let t0 = Instant::now();
            let ed = EditorWindow::open(
                "kaihuman.braindump",
                &spec,
                &file,
                "dump",
                &argv,
                Arc::new(Ping(tx)),
            )
            .expect("open editor");
            // visible: sway's tree has a window with the manifest title
            wait_for("editor window", Duration::from_secs(10), || {
                let out = sway
                    .cmd("swaymsg")
                    .args(["-t", "get_tree"])
                    .output()
                    .unwrap();
                String::from_utf8_lossy(&out.stdout).contains("\"name\": \"kaihuman-braindump\"")
            });
            eprintln!(
                "spawn → visible: {:.0} ms",
                t0.elapsed().as_secs_f64() * 1e3
            );
            std::fs::write(&mark, "").unwrap();
            let t1 = Instant::now();
            let mut got = Vec::new();
            let mut changed_at = None;
            while !matches!(got.last(), Some(Out::Hidden(_))) {
                let _ = rx.recv_timeout(Duration::from_secs(10));
                for o in ed.events() {
                    if matches!(o, Out::Changed(_)) && changed_at.is_none() {
                        changed_at = Some(t1.elapsed());
                    }
                    got.push(o);
                }
                assert!(t1.elapsed() < Duration::from_secs(15), "{got:?}");
            }
            let lat = changed_at.expect("changed");
            eprintln!("write → changed: {:.0} ms", lat.as_secs_f64() * 1e3);
            // 400 ms debounce + 200 ms poll + the fake editor's own 50 ms wait loop.
            assert!(
                lat <= Duration::from_millis(400 + 200 + 50 + 150),
                "{lat:?}"
            );
            assert_eq!(
                got,
                [
                    Out::Changed("dump edited".into()),
                    Out::Hidden("dump edited".into())
                ]
            );
            assert!(ed.done());
        }
    }
}
