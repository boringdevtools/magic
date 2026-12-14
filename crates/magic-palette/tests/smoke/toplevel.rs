//! E3.1 / E3.2: the built-in editor toplevel on both shells.
//! `cargo nextest run -p magic-palette -E 'test(/toplevel_layer/)'` (headless sway) and
//! `-E 'test(/toplevel_winit/)'` (Xvfb). Missing tools = skip.

use super::*;
use magic_palette::shell::{TOPLEVEL_MIN, Toplevel};

/// Commands the test thread queues for the shell thread.
#[derive(Debug, Clone)]
pub enum TCmd {
    Show,
    Hide,
    Open(Toplevel),
    Close,
    Title(String),
    Quit,
}

/// Records palette and editor events apart; paints a red palette and a green editor.
pub struct TRec {
    pub cmds: Arc<Mutex<VecDeque<TCmd>>>,
    pub events: Arc<Mutex<Vec<ShellEvent>>>,
    pub top_events: Arc<Mutex<Vec<ShellEvent>>>,
    palette: cascivo_blitz::InteractiveDocument,
    top: cascivo_blitz::InteractiveDocument,
}

fn doc(bg: &str) -> cascivo_blitz::InteractiveDocument {
    let html = format!(
        "<html><body style=\"margin:0;background:{bg}\">\
         <div style=\"color:white;font-size:20px\">toplevel smoke</div></body></html>"
    );
    cascivo_blitz::App::from_html(&html, cascivo_blitz::Options::default())
        .build()
        .expect("smoke document")
}

impl TRec {
    pub fn new() -> Self {
        TRec {
            cmds: Arc::default(),
            events: Arc::default(),
            top_events: Arc::default(),
            palette: doc("#e00000"),
            top: doc("#00c000"),
        }
    }
}

impl Handler for TRec {
    fn event(&mut self, shell: &mut dyn Shell, ev: ShellEvent) -> Flow {
        if ev == ShellEvent::Wake {
            let cmds: Vec<TCmd> = self.cmds.lock().unwrap().drain(..).collect();
            for c in cmds {
                match c {
                    TCmd::Show => {
                        shell.show().expect("show");
                        shell.redraw(Surface::Palette);
                    }
                    TCmd::Hide => shell.hide(),
                    TCmd::Open(spec) => {
                        shell.open_toplevel(&spec).expect("open toplevel");
                        shell.redraw(Surface::Toplevel);
                    }
                    TCmd::Close => shell.close_toplevel(),
                    TCmd::Title(t) => shell.set_toplevel_title(&t),
                    TCmd::Quit => return Flow::Exit,
                }
            }
            return Flow::Continue;
        }
        if matches!(ev, ShellEvent::Resized { .. }) {
            self.palette.resolve(0.0);
            shell.redraw(Surface::Palette);
        }
        self.events.lock().unwrap().push(ev);
        Flow::Continue
    }

    fn toplevel_event(&mut self, shell: &mut dyn Shell, ev: ShellEvent) -> Flow {
        if matches!(ev, ShellEvent::Resized { .. }) {
            shell.redraw(Surface::Toplevel);
        }
        self.top_events.lock().unwrap().push(ev);
        Flow::Continue
    }

    fn document(&mut self, surface: Surface) -> Option<&mut blitz_dom::BaseDocument> {
        Some(match surface {
            Surface::Palette => &mut self.palette,
            Surface::Toplevel => &mut self.top,
        })
    }
}

pub fn spec(title: &str) -> Toplevel {
    Toplevel {
        title: title.into(),
        width: 760,
        height: 520,
        min: TOPLEVEL_MIN,
    }
}

/// Text and key events as short strings.
pub fn typed(events: &[ShellEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            ShellEvent::Key(k) => Some(k.to_string()),
            ShellEvent::Text(t) => Some(format!("text:{t}")),
            _ => None,
        })
        .collect()
}

pub fn last_resize(events: &[ShellEvent]) -> Option<(u32, u32)> {
    events.iter().rev().find_map(|e| match e {
        ShellEvent::Resized { width, height, .. } => Some((*width, *height)),
        _ => None,
    })
}

#[cfg(target_os = "linux")]
mod layer {
    use super::*;
    use magic_palette::shell::layer::LayerShell;

    /// Sway views with our app id: (name, app_id, floating rect w x h).
    fn views(sway: &Sway) -> Vec<(String, String, (u64, u64))> {
        let out = sway
            .cmd("swaymsg")
            .args(["-r", "-t", "get_tree"])
            .output()
            .expect("swaymsg");
        let tree: serde_json::Value = serde_json::from_slice(&out.stdout).expect("tree json");
        let mut found = Vec::new();
        fn walk(n: &serde_json::Value, out: &mut Vec<(String, String, (u64, u64))>) {
            if let Some(app) = n.get("app_id").and_then(|a| a.as_str()) {
                let r = &n["rect"];
                out.push((
                    n["name"].as_str().unwrap_or_default().to_string(),
                    app.to_string(),
                    (
                        r["width"].as_u64().unwrap_or(0),
                        r["height"].as_u64().unwrap_or(0),
                    ),
                ));
            }
            for k in ["nodes", "floating_nodes"] {
                for c in n[k].as_array().into_iter().flatten() {
                    walk(c, out);
                }
            }
        }
        walk(&tree, &mut found);
        found
    }

    fn wait_typed(ev: &Mutex<Vec<ShellEvent>>, n: usize) -> Vec<String> {
        let t = Instant::now();
        while typed(&ev.lock().unwrap()).len() < n && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        typed(&ev.lock().unwrap())
    }

    #[test]
    fn toplevel_layer_smoke() {
        let Some(sway) = Sway::start() else { return };
        let socket = sway.socket.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let mut rec = TRec::new();
            let mut shell = LayerShell::connect_socket(&socket).expect("layer shell");
            let shared = (rec.cmds.clone(), rec.events.clone(), rec.top_events.clone());
            tx.send((shell.waker(), shell.stats(), shared)).unwrap();
            shell.run(&mut rec).expect("run");
        });
        let (waker, stats, (cmds, events, top)) = rx.recv().unwrap();
        let send = |c: TCmd| {
            cmds.lock().unwrap().push_back(c);
            waker.wake();
        };

        // open → mapped with title + app id, painted green, sized by the compositor (tiled).
        send(TCmd::Open(spec("kaihuman-braindump")));
        wait_for("editor frame", Duration::from_secs(5), || {
            stats.lock().unwrap().top_frames > 0
        });
        {
            let s = stats.lock().unwrap();
            eprintln!(
                "open → frame: {:?} (paint {:?})",
                s.top_open_to_frame, s.top_last_paint
            );
        }
        let v = views(&sway);
        assert!(
            v.iter()
                .any(|(n, a, _)| n == "kaihuman-braindump" && a == "magic-palette"),
            "{v:?}"
        );
        let tiled = last_resize(&top.lock().unwrap()).expect("toplevel resized");
        assert!(tiled.0 > 760 && tiled.1 > 520, "tiled size {tiled:?}");
        std::thread::sleep(Duration::from_millis(200));
        let shot = sway.runtime.path().join("top.ppm");
        let px = ppm_pixel(&sway.grab(&shot), 960, 540);
        assert!(px[1] > 150 && px[0] < 40, "editor pixel {px:?}");

        // keys reach toplevel_event, not the palette handler.
        #[rustfmt::skip]
        sway.run("wtype", &["-s", "500", "hi", "-k", "Escape", "-M", "ctrl", "s", "-m", "ctrl"]);
        let got = wait_typed(&top, 4);
        assert_eq!(got, ["text:h", "text:i", "esc", "ctrl+s"], "{got:?}");
        assert!(typed(&events.lock().unwrap()).is_empty());

        // resize (floating, sway sizes the window) → Resized on the toplevel.
        sway.run(
            "swaymsg",
            &["[app_id=magic-palette] floating enable, border none, resize set 640 400"],
        );
        let t = Instant::now();
        while last_resize(&top.lock().unwrap()) != Some((640, 400))
            && t.elapsed() < Duration::from_secs(5)
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            last_resize(&top.lock().unwrap()),
            Some((640, 400)),
            "{:?}",
            views(&sway)
        );
        // Below the minimum: clamped by the compositor or by us.
        sway.run("swaymsg", &["[app_id=magic-palette] resize set 100 100"]);
        std::thread::sleep(Duration::from_millis(300));
        let r = last_resize(&top.lock().unwrap()).unwrap();
        assert!(r.0 >= 320 && r.1 >= 200, "min size {r:?}");

        // palette toggle while the editor is open: keys follow the focused surface.
        top.lock().unwrap().clear();
        send(TCmd::Show);
        wait_for("palette frame", Duration::from_secs(5), || {
            !stats.lock().unwrap().show_to_frame.is_empty()
        });
        sway.run("wtype", &["-s", "300", "x"]);
        assert_eq!(wait_typed(&events, 1), ["text:x"]);
        send(TCmd::Hide);
        std::thread::sleep(Duration::from_millis(300));
        sway.run("wtype", &["-s", "300", "y"]);
        assert_eq!(wait_typed(&top, 1), ["text:y"]);
        assert_eq!(typed(&events.lock().unwrap()), ["text:x"]);

        // retitle
        send(TCmd::Title("draft".into()));
        wait_for("title", Duration::from_secs(5), || {
            views(&sway).iter().any(|(n, _, _)| n == "draft")
        });

        // compositor close → ToplevelClosed on the palette handler; the app closes it.
        sway.run("swaymsg", &["[app_id=magic-palette] kill"]);
        wait_for("ToplevelClosed", Duration::from_secs(5), || {
            events.lock().unwrap().contains(&ShellEvent::ToplevelClosed)
        });
        send(TCmd::Close);
        wait_for("unmapped", Duration::from_secs(5), || {
            !views(&sway).iter().any(|(_, a, _)| a == "magic-palette")
        });

        // reopen works after close.
        send(TCmd::Open(spec("again")));
        wait_for("reopened", Duration::from_secs(5), || {
            views(&sway).iter().any(|(n, _, _)| n == "again")
        });

        send(TCmd::Quit);
        thread.join().unwrap();
    }
}

mod winit {
    use super::*;
    use magic_palette::shell::winit::WinitShell;

    const CHILD_ENV: &str = "MAGIC_PALETTE_SMOKE_TOP_X";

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

    /// RGB at (x, y) of an `xwd -root` dump.
    fn xwd_pixel(d: &[u8], x: usize, y: usize) -> [u8; 3] {
        let be = |o: usize| u32::from_be_bytes(d[o..o + 4].try_into().unwrap()) as usize;
        let (header, bpp, bpl, ncolors, byte_order) = (be(0), be(44), be(48), be(76), be(28));
        let off = header + ncolors * 12 + y * bpl + x * (bpp / 8);
        let p = &d[off..off + 3];
        if byte_order == 0 {
            [p[2], p[1], p[0]]
        } else {
            [p[0], p[1], p[2]]
        }
    }

    fn find(name: &str) -> String {
        xdo(&["search", "--onlyvisible", "--name", &format!("^{name}$")])
    }

    #[test]
    fn toplevel_winit_xvfb() {
        for tool in ["Xvfb", "xdotool", "xwd", "xwininfo"] {
            if !have(tool) {
                eprintln!("skip: {tool} not installed");
                return;
            }
        }
        let n = 190 + std::process::id() % 100;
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
            .args([
                "--exact",
                "smoke::toplevel::winit::toplevel_winit_child",
                "--ignored",
                "--nocapture",
            ])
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

    #[test]
    #[ignore = "run by toplevel_winit_xvfb with DISPLAY set"]
    fn toplevel_winit_child() {
        if std::env::var_os(CHILD_ENV).is_none() {
            return;
        }
        let mut shell = WinitShell::new(true).expect("winit shell");
        let mut rec = TRec::new();
        let (cmds, events, top) = (rec.cmds.clone(), rec.events.clone(), rec.top_events.clone());
        let waker = shell.waker();
        let driver = std::thread::spawn(move || {
            let send = |c: TCmd| {
                cmds.lock().unwrap().push_back(c);
                waker.wake();
            };
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                // open → second window: title, size, green paint, first Resized.
                send(TCmd::Open(spec("kaihuman-braindump")));
                let mut id = String::new();
                wait_for("editor window", Duration::from_secs(10), || {
                    id = find("kaihuman-braindump");
                    !id.is_empty()
                });
                let info = wininfo(&id);
                assert!(
                    info.contains("Width: 760") && info.contains("Height: 520"),
                    "{info}"
                );
                wait_for("resized", Duration::from_secs(5), || {
                    last_resize(&top.lock().unwrap()) == Some((760, 520))
                });
                std::thread::sleep(Duration::from_millis(300));
                let ax: usize = info
                    .lines()
                    .find_map(|l| l.trim().strip_prefix("Absolute upper-left X:"))
                    .and_then(|v| v.trim().parse().ok())
                    .unwrap_or(0);
                let ay: usize = info
                    .lines()
                    .find_map(|l| l.trim().strip_prefix("Absolute upper-left Y:"))
                    .and_then(|v| v.trim().parse().ok())
                    .unwrap_or(0);
                let dump = Command::new("xwd")
                    .args(["-root", "-silent"])
                    .output()
                    .unwrap()
                    .stdout;
                let px = xwd_pixel(&dump, ax + 380, ay + 260);
                assert!(px[1] > 150 && px[0] < 40, "editor pixel {px:?}");

                // keys of the editor window go to toplevel_event.
                xdo(&["windowfocus", "--sync", &id]);
                xdo(&["type", "--window", &id, "hi"]);
                xdo(&["key", "--window", &id, "Escape", "ctrl+s"]);
                wait_for("typed", Duration::from_secs(5), || {
                    typed(&top.lock().unwrap()).len() >= 4
                });
                assert_eq!(
                    typed(&top.lock().unwrap()),
                    ["text:h", "text:i", "esc", "ctrl+s"]
                );
                assert!(typed(&events.lock().unwrap()).is_empty());

                // resize
                xdo(&["windowsize", &id, "640", "400"]);
                wait_for("resize", Duration::from_secs(5), || {
                    last_resize(&top.lock().unwrap()) == Some((640, 400))
                });

                // palette shown while the editor is open; its keys stay with the palette.
                send(TCmd::Show);
                let mut pid = String::new();
                wait_for("palette window", Duration::from_secs(10), || {
                    pid = find("magic-palette");
                    !pid.is_empty()
                });
                xdo(&["windowfocus", "--sync", &pid]);
                xdo(&["type", "--window", &pid, "x"]);
                let t = Instant::now();
                while typed(&events.lock().unwrap()).is_empty()
                    && t.elapsed() < Duration::from_secs(5)
                {
                    std::thread::sleep(Duration::from_millis(10));
                }
                assert_eq!(
                    typed(&events.lock().unwrap()),
                    ["text:x"],
                    "palette {:?} editor {:?}",
                    events.lock().unwrap(),
                    typed(&top.lock().unwrap())
                );
                send(TCmd::Hide);
                assert_eq!(typed(&top.lock().unwrap()).len(), 4);

                // retitle
                send(TCmd::Title("draft".into()));
                wait_for("title", Duration::from_secs(5), || {
                    !find("draft").is_empty()
                });

                // app close → window gone.
                send(TCmd::Close);
                wait_for("closed", Duration::from_secs(5), || {
                    find("draft").is_empty()
                });

                // reopen, then destroyed from outside → ToplevelClosed.
                send(TCmd::Open(spec("again")));
                let mut id2 = String::new();
                wait_for("reopened", Duration::from_secs(10), || {
                    id2 = find("again");
                    !id2.is_empty()
                });
                xdo(&["windowclose", &id2]);
                wait_for("ToplevelClosed", Duration::from_secs(5), || {
                    events.lock().unwrap().contains(&ShellEvent::ToplevelClosed)
                });
            }));
            send(TCmd::Quit);
            if let Err(p) = res {
                std::panic::resume_unwind(p);
            }
        });
        shell.run(&mut rec).expect("run");
        driver.join().expect("driver");
    }
}
