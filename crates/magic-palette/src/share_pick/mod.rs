//! `magic-palette share-pick [--allow-token] [--list]`: xdph custom picker (plan
//! docs/plans/share-picker-plan.md). `model` = pure state and keys, `capture` = preview workers
//! (grim, hyprctl), `doc` = Blitz document (plan T4 places it here, beside the model).
//!
//! Contract: stdout carries only `[SELECTION]<flags>/<target>\n`. Exit 0 picked, 1 cancelled
//! (nothing printed), 2 usage, 3 UI could not start (nothing printed; the omarchy wrapper then
//! runs the stock picker). Short-lived process on the existing shells (`shell::choose`: layer
//! shell on wlroots/Hyprland, winit elsewhere); first frame from the env list alone, `hyprctl`
//! and grim previews arrive later through `Wake`.

pub mod capture;
pub mod doc;
pub mod model;

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use magic_sys::xdph::{self, Out, Pick, Win};
use palette_core::model::{Key, PaletteKey};

use crate::shell::{self, Flow, Handler, Kind, NullShell, SHELL_ENV, Shell, ShellEvent, Surface};
use capture::{Job, Lookup, Pool, TmpDir, Tools};
use doc::PickDoc;
use model::{Model, Step, Target, Tile, preview_scale};

pub const EXIT_PICKED: i32 = 0;
pub const EXIT_CANCEL: i32 = 1;
pub const EXIT_USAGE: i32 = 2;
pub const EXIT_NO_UI: i32 = 3;

pub const USAGE: &str = "usage: magic-palette share-pick [--allow-token] [--list]
  xdph custom picker: reads XDPH_WINDOW_SHARING_LIST / XDPH_OUTPUT_SHARING_LIST, prints
  [SELECTION]<flags>/<target> on stdout. --list prints the parsed lists as JSON (no window).
  exit 0 picked, 1 cancelled, 2 usage, 3 UI could not start";

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Args {
    pub allow_token: bool,
    pub list: bool,
    pub help: bool,
}

pub fn parse_args(args: &[String]) -> Result<Args, String> {
    let mut a = Args::default();
    for s in args {
        match s.as_str() {
            "--allow-token" => a.allow_token = true,
            "--list" => a.list = true,
            "-h" | "--help" => a.help = true,
            o => return Err(format!("share-pick: unknown argument {o:?}")),
        }
    }
    Ok(a)
}

/// First `name` on `path` (a `PATH` value) that is an executable file.
pub fn which_in(name: &str, path: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    std::env::split_paths(path?)
        .map(|d| d.join(name))
        .find(|p| {
            std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

/// Outputs of `hyprctl monitors -j` in xdph's terms (logical geometry).
pub fn outs_of(monitors: &[magic_sys::wm::Monitor]) -> Vec<Out> {
    monitors
        .iter()
        .map(|m| {
            let (x, y, w, h) = m.logical_rect();
            Out {
                name: m.name.clone(),
                x,
                y,
                w,
                h,
            }
        })
        .collect()
}

/// Preview jobs: windows with a `stableId` (only when grim has `-T`), then outputs.
/// `sizes` = physical (w, h) per output name when known (else the logical size).
pub fn jobs(
    m: &Model,
    stable: &[Option<String>],
    clients: &[magic_sys::wm::Client],
    grim_t: bool,
    sizes: &HashMap<String, (u32, u32)>,
) -> Vec<Job> {
    let mut v = Vec::new();
    if grim_t {
        for (w, st) in m.wins.iter().zip(stable) {
            let Some(st) = st else { continue };
            let (cw, ch) = clients
                .iter()
                .find(|c| c.toplevel.as_ref() == Some(st))
                .map_or((1920, 1080), |c| (c.w, c.h));
            v.push(Job {
                tile: Tile::Win(w.id),
                target: Target::Toplevel(st.clone()),
                scale: preview_scale(cw, ch),
            });
        }
    }
    for o in &m.outputs {
        let (w, h) = sizes.get(&o.name).copied().unwrap_or((o.w, o.h));
        v.push(Job {
            tile: Tile::Screen(o.name.clone()),
            target: Target::Output(o.name.clone()),
            scale: preview_scale(w, h),
        });
    }
    v
}

/// `--list`: the parsed model as JSON (debug + tests).
pub fn list_json(m: &Model, stable: &[Option<String>], grim_t: bool) -> serde_json::Value {
    use serde_json::json;
    let wins: Vec<_> = m
        .wins
        .iter()
        .enumerate()
        .map(|(i, w)| {
            json!({
                "id": w.id,
                "class": w.class,
                "title": w.title,
                "app": model::app_name(&w.class),
                "addr": w.addr,
                "stableId": stable.get(i).cloned().flatten(),
            })
        })
        .collect();
    let outs: Vec<_> = m
        .outputs
        .iter()
        .map(|o| json!({"name": o.name, "x": o.x, "y": o.y, "w": o.w, "h": o.h}))
        .collect();
    let chips: Vec<_> = m
        .chips()
        .into_iter()
        .map(|(_, l, n)| json!({"label": l, "count": n}))
        .collect();
    json!({
        "restore": m.restore,
        "region": m.can_region,
        "grim_t": grim_t,
        "windows": wins,
        "outputs": outs,
        "chips": chips,
    })
}

/// `MAGIC_PALETTE_TRACE=1` line per rendered model (e2e tests wait on it).
pub fn trace_line(m: &Model, images: usize) -> String {
    let chip = m
        .chips()
        .into_iter()
        .find(|c| c.0 == m.chip)
        .map(|c| c.1)
        .unwrap_or_default();
    let sel = match &m.sel {
        Some(Tile::Win(id)) => format!("window:{id}"),
        Some(Tile::Screen(n)) => format!("screen:{n}"),
        None => "-".into(),
    };
    format!(
        "magic-palette: trace share-pick filter={:?} chip={chip:?} sel={sel} tiles={} screens={} images={images} restore={}",
        m.filter,
        m.visible().len(),
        m.outputs.len(),
        m.restore
    )
}

/// How the picker ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Line(String),
    Cancel,
}

/// The `Handler`: model + document + capture plumbing.
pub struct Picker {
    pub model: Model,
    doc: PickDoc,
    images: HashMap<Tile, PathBuf>,
    tools: Tools,
    dir: PathBuf,
    /// The outputs came from `XDPH_OUTPUT_SHARING_LIST` (hyprctl monitors do not replace them).
    env_outputs: bool,
    lookup: Option<Receiver<Lookup>>,
    pool: Option<Pool>,
    region: Option<Receiver<Option<Pick>>>,
    slurp: PathBuf,
    slurp_limit: Duration,
    slurp_cancel: Arc<AtomicBool>,
    pub outcome: Option<Outcome>,
    trace: bool,
}

impl Picker {
    pub fn new(
        model: Model,
        env_outputs: bool,
        theme: &crate::ui::theme::Theme,
        dir: &Path,
        tools: Tools,
    ) -> anyhow::Result<Picker> {
        let mut doc = PickDoc::new(theme, dir)?;
        doc.apply(&model, &HashMap::new());
        Ok(Picker {
            model,
            doc,
            images: HashMap::new(),
            tools,
            dir: dir.to_path_buf(),
            env_outputs,
            lookup: None,
            pool: None,
            region: None,
            slurp: PathBuf::from("slurp"),
            slurp_limit: SLURP_LIMIT,
            slurp_cancel: Arc::new(AtomicBool::new(false)),
            outcome: None,
            trace: std::env::var_os("MAGIC_PALETTE_TRACE").is_some_and(|v| v == "1"),
        })
    }

    /// Start `hyprctl` + `grim -h` on a thread; results come back through the shell's `Wake`.
    pub fn start(&mut self, shell: &dyn Shell) {
        self.lookup = Some(capture::lookup(self.tools.clone(), shell.waker()));
        self.render(None);
    }

    fn render(&mut self, shell: Option<&mut dyn Shell>) {
        self.doc.apply(&self.model, &self.images);
        if self.trace {
            eprintln!("{}", trace_line(&self.model, self.images.len()));
        }
        if let Some(s) = shell {
            s.redraw(Surface::Palette);
        }
    }

    fn on_lookup(&mut self, l: Lookup, shell: &dyn Shell) {
        if !self.env_outputs && !l.monitors.is_empty() {
            self.model.set_outputs(outs_of(&l.monitors));
        }
        let stable = xdph::join(&self.model.wins, &l.clients);
        let sizes: HashMap<String, (u32, u32)> = l
            .monitors
            .iter()
            .map(|m| (m.name.clone(), (m.w, m.h)))
            .collect();
        let jobs = jobs(&self.model, &stable, &l.clients, l.grim_t, &sizes);
        if !jobs.is_empty() {
            let mut pool = Pool::new(
                self.tools.clone(),
                self.dir.clone(),
                capture::LIMIT,
                capture::WORKERS,
                shell.waker(),
            );
            for j in jobs {
                pool.submit(j);
            }
            self.pool = Some(pool);
        }
    }

    fn start_region(&mut self, shell: &mut dyn Shell) {
        shell.hide();
        let (tx, rx) = mpsc::channel();
        let wake = shell.waker();
        let slurp = self.slurp.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        self.slurp_cancel = cancel.clone();
        let limit = self.slurp_limit;
        std::thread::spawn(move || {
            let pick = run_slurp(&slurp, limit, &cancel).and_then(|o| xdph::parse_slurp(&o));
            let _ = tx.send(pick);
            wake.wake();
        });
        self.region = Some(rx);
    }

    fn finish(&mut self, o: Outcome) -> Flow {
        self.slurp_cancel.store(true, Ordering::SeqCst);
        self.outcome = Some(o);
        Flow::Exit
    }

    fn step(&mut self, shell: &mut dyn Shell, s: Step) -> Flow {
        match s {
            Step::None => Flow::Continue,
            Step::Redraw => {
                self.render(Some(shell));
                Flow::Continue
            }
            Step::Pick(p, restore) => match xdph::selection_line(&p, restore) {
                Some(line) => self.finish(Outcome::Line(line)),
                None => {
                    eprintln!("magic-palette: share-pick: cannot answer {p:?}");
                    Flow::Continue
                }
            },
            Step::Region => {
                self.start_region(shell);
                Flow::Continue
            }
            Step::Cancel => self.finish(Outcome::Cancel),
        }
    }

    fn on_wake(&mut self, shell: &mut dyn Shell) -> Flow {
        if let Some(rx) = &self.region
            && let Ok(pick) = rx.try_recv()
        {
            self.region = None;
            return match pick.and_then(|p| xdph::selection_line(&p, self.model.restore)) {
                Some(line) => self.finish(Outcome::Line(line)),
                None => self.finish(Outcome::Cancel),
            };
        }
        let mut changed = false;
        if let Some(l) = self.lookup.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.lookup = None;
            self.on_lookup(l, shell);
            changed = true;
        }
        while let Some(d) = self.pool.as_ref().and_then(Pool::try_recv) {
            if let Some(p) = d.path {
                self.images.insert(d.tile, p);
                changed = true;
            }
        }
        if changed && self.region.is_none() {
            self.render(Some(shell));
        }
        Flow::Continue
    }
}

impl Handler for Picker {
    fn event(&mut self, shell: &mut dyn Shell, ev: ShellEvent) -> Flow {
        // While slurp runs the surface is hidden: only its answer counts.
        if self.region.is_some() && ev != ShellEvent::Wake {
            if matches!(ev, ShellEvent::Outside | ShellEvent::ToplevelClosed) {
                return self.finish(Outcome::Cancel);
            }
            return Flow::Continue;
        }
        match ev {
            ShellEvent::Key(k) => {
                let s = self.model.key(k);
                self.step(shell, s)
            }
            ShellEvent::Text(t) => {
                let s = self.model.text(&t);
                self.step(shell, s)
            }
            ShellEvent::Pointer {
                x,
                y,
                pressed: Some(true),
            } => match self.doc.hit(x, y) {
                Some(h) => {
                    let s = self.model.click(h);
                    self.step(shell, s)
                }
                None => Flow::Continue,
            },
            ShellEvent::Pointer {
                x,
                y,
                pressed: None,
            } => {
                if self.doc.hover(x, y) {
                    shell.redraw(Surface::Palette);
                }
                Flow::Continue
            }
            ShellEvent::Pointer { .. } | ShellEvent::Preedit { .. } => Flow::Continue,
            ShellEvent::Scroll(l) => {
                let k = if l > 0.0 { Key::Down } else { Key::Up };
                let s = self.model.key(PaletteKey::plain(k));
                self.step(shell, s)
            }
            ShellEvent::Outside | ShellEvent::ToplevelClosed => self.finish(Outcome::Cancel),
            ShellEvent::Wake => self.on_wake(shell),
            ShellEvent::Resized { .. } => {
                shell.redraw(Surface::Palette);
                Flow::Continue
            }
        }
    }

    fn document(&mut self, surface: Surface) -> Option<&mut blitz_dom::BaseDocument> {
        let d: &mut blitz_dom::BaseDocument = match surface {
            Surface::Palette => self.doc.document(),
            Surface::Toplevel => return None,
        };
        Some(d)
    }
}

/// Longest a slurp selection may take before it counts as a cancel.
const SLURP_LIMIT: Duration = Duration::from_secs(60);

/// Run slurp; stdout when it exits 0 within `limit` and `cancel` stays unset (else it is killed).
fn run_slurp(prog: &Path, limit: Duration, cancel: &AtomicBool) -> Option<String> {
    use std::io::Read;
    let mut child = std::process::Command::new(prog)
        .args(["-f", "%o@%X,%Y,%W,%H"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = out.read_to_end(&mut b);
        String::from_utf8_lossy(&b).into_owned()
    });
    let t0 = Instant::now();
    let ok = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st.success(),
            Ok(None) if t0.elapsed() < limit && !cancel.load(Ordering::SeqCst) => {
                std::thread::sleep(Duration::from_millis(20))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    let text = reader.join().ok()?;
    ok.then_some(text)
}

/// The model from xdph's env lists.
pub fn model_from_env(allow_token: bool, can_region: bool) -> (Model, bool) {
    let lossy = |k: &str| std::env::var_os(k).map(|v| v.to_string_lossy().into_owned());
    let wins: Vec<Win> = lossy("XDPH_WINDOW_SHARING_LIST")
        .map(|s| xdph::parse_windows(&s))
        .unwrap_or_default();
    let outs = lossy("XDPH_OUTPUT_SHARING_LIST")
        .map(|s| xdph::parse_outputs(&s))
        .unwrap_or_default();
    let mut m = Model::new(wins, None, allow_token, can_region);
    let env_outputs = !outs.is_empty();
    if env_outputs {
        m.set_outputs(outs);
    }
    (m, env_outputs)
}

fn open_shell(trace_t0: Option<Instant>) -> Result<Box<dyn Shell>, String> {
    let over = std::env::var(SHELL_ENV).ok();
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    let winit = || {
        shell::winit::WinitShell::new(false)
            .map(|s| Box::new(s) as Box<dyn Shell>)
            .map_err(|e| format!("{e:#}"))
    };
    match shell::choose(over.as_deref(), wayland, wayland)? {
        Kind::Null => Ok(Box::new(NullShell::default())),
        #[cfg(target_os = "linux")]
        Kind::Layer => match shell::layer::LayerShell::connect() {
            Ok(l) => {
                if let Some(t0) = trace_t0 {
                    // First committed buffer, measured from process start (spike T0 / perf).
                    let stats = l.stats();
                    std::thread::spawn(move || {
                        while t0.elapsed() < Duration::from_secs(30) {
                            if stats.lock().is_ok_and(|s| s.frames > 0) {
                                eprintln!(
                                    "magic-palette: trace share-pick frame ms={:.1}",
                                    t0.elapsed().as_secs_f64() * 1e3
                                );
                                return;
                            }
                            std::thread::sleep(Duration::from_millis(2));
                        }
                    });
                }
                Ok(Box::new(l))
            }
            Err(_) if over.is_none() => winit(),
            Err(e) => Err(format!("{e:#}")),
        },
        _ => winit(),
    }
}

/// `magic-palette share-pick …`: exit code.
pub fn run(args: &[String]) -> i32 {
    let t0 = Instant::now();
    let a = match parse_args(args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("magic-palette: {e}\n{USAGE}");
            return EXIT_USAGE;
        }
    };
    if a.help {
        eprintln!("{USAGE}");
        return EXIT_PICKED;
    }
    let path = std::env::var_os("PATH");
    let can_region = which_in("slurp", path.as_deref()).is_some();
    let (mut m, env_outputs) = model_from_env(a.allow_token, can_region);
    if a.list {
        let rx = capture::lookup(Tools::default(), Arc::new(NoWake));
        let l = rx.recv_timeout(Duration::from_secs(10)).unwrap_or_default();
        if !env_outputs && !l.monitors.is_empty() {
            m.set_outputs(outs_of(&l.monitors));
        }
        let stable = xdph::join(&m.wins, &l.clients);
        println!("{}", list_json(&m, &stable, l.grim_t));
        return EXIT_PICKED;
    }
    let trace = std::env::var_os("MAGIC_PALETTE_TRACE").is_some_and(|v| v == "1");
    let no_ui = |e: &dyn std::fmt::Display| {
        eprintln!("magic-palette: share-pick: {e}");
        EXIT_NO_UI
    };
    let tmp = match TmpDir::new() {
        Ok(t) => t,
        Err(e) => return no_ui(&e),
    };
    let settings =
        crate::theme_live::read_settings(&palette_core::paths::Paths::from_env().settings_file())
            .unwrap_or_default();
    let theme = crate::theme_live::resolve(settings.theme.as_ref());
    let mut picker = match Picker::new(m, env_outputs, &theme, tmp.path(), Tools::default()) {
        Ok(p) => p,
        Err(e) => return no_ui(&e),
    };
    let mut sh = match open_shell(trace.then_some(t0)) {
        Ok(s) => s,
        Err(e) => return no_ui(&e),
    };
    if let Err(e) = sh.show() {
        return no_ui(&e);
    }
    sh.redraw(Surface::Palette);
    picker.start(sh.as_ref());
    if let Err(e) = sh.run(&mut picker) {
        return no_ui(&e);
    }
    drop(sh);
    match picker.outcome {
        Some(Outcome::Line(l)) => {
            let mut out = std::io::stdout().lock();
            if out
                .write_all(l.as_bytes())
                .and_then(|_| out.flush())
                .is_err()
            {
                return EXIT_CANCEL;
            }
            EXIT_PICKED
        }
        _ => EXIT_CANCEL,
    }
}

struct NoWake;
impl crate::shell::Wake for NoWake {
    fn wake(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::Theme;
    use magic_sys::wm::{Client, Monitor};
    use palette_core::model::Mods;
    use std::os::unix::fs::PermissionsExt;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    fn win(id: u32, class: &str, title: &str, addr: Option<u64>) -> Win {
        Win {
            id,
            class: class.into(),
            title: title.into(),
            addr,
        }
    }

    fn client(addr: &str, st: Option<&str>, focused: bool) -> Client {
        Client {
            id: addr.into(),
            title: "t".into(),
            class: "c".into(),
            x: 0,
            y: 0,
            w: 960,
            h: 540,
            focused,
            toplevel: st.map(str::to_string),
            visible: true,
        }
    }

    fn monitor(name: &str) -> Monitor {
        Monitor {
            name: name.into(),
            x: 0,
            y: 0,
            w: 3840,
            h: 2160,
            lw: 1920,
            lh: 1080,
            scale: 2.0,
            focused: true,
        }
    }

    #[test]
    fn argv() {
        assert_eq!(parse_args(&[]), Ok(Args::default()));
        let a = parse_args(&s(&["--allow-token", "--list"])).unwrap();
        assert!(a.allow_token && a.list);
        assert!(parse_args(&s(&["-x"])).is_err());
        assert!(parse_args(&s(&["--help"])).unwrap().help);
    }

    #[test]
    fn which_finds_executables_only() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("slurp");
        std::fs::write(&p, "#!/bin/sh\n").unwrap();
        let path = std::ffi::OsString::from(d.path());
        assert_eq!(which_in("slurp", Some(&path)), None);
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(which_in("slurp", Some(&path)), Some(p));
        assert_eq!(which_in("slurp", None), None);
    }

    #[test]
    fn jobs_need_grim_t_for_windows() {
        let mut m = Model::new(
            vec![win(1, "kitty", "a", Some(16)), win(2, "kitty", "b", None)],
            None,
            false,
            false,
        );
        m.set_outputs(outs_of(&[monitor("DP-1")]));
        assert_eq!(m.outputs[0].w, 1920);
        let stable = vec![Some("abc".to_string()), None];
        let clients = vec![client("0x10", Some("abc"), false)];
        let sizes = HashMap::from([("DP-1".to_string(), (3840, 2160))]);
        let j = jobs(&m, &stable, &clients, true, &sizes);
        assert_eq!(j.len(), 2);
        assert_eq!(j[0].target, Target::Toplevel("abc".into()));
        assert!((j[0].scale - 0.5).abs() < 1e-9);
        assert_eq!(j[1].tile, Tile::Screen("DP-1".into()));
        assert!((j[1].scale - 0.125).abs() < 1e-9);
        let j = jobs(&m, &stable, &clients, false, &sizes);
        assert_eq!(j.len(), 1, "no -T: screens only");
    }

    #[test]
    fn list_json_and_trace() {
        let mut m = Model::new(
            vec![win(7, "google-chrome", "Meet", Some(16))],
            None,
            true,
            true,
        );
        m.set_outputs(outs_of(&[monitor("DP-1")]));
        let j = list_json(&m, &[Some("abc".into())], true);
        assert_eq!(j["windows"][0]["app"], "chrome");
        assert_eq!(j["windows"][0]["stableId"], "abc");
        assert_eq!(j["outputs"][0]["name"], "DP-1");
        assert_eq!(j["chips"].as_array().unwrap().len(), 4);
        assert_eq!(j["restore"], true);
        assert_eq!(
            trace_line(&m, 1),
            r#"magic-palette: trace share-pick filter="" chip="All" sel=window:7 tiles=1 screens=1 images=1 restore=true"#
        );
    }

    fn picker(m: Model, dir: &Path) -> Picker {
        Picker::new(m, false, &Theme::dark(), dir, Tools::default()).unwrap()
    }

    fn key(k: Key) -> ShellEvent {
        ShellEvent::Key(PaletteKey::plain(k))
    }

    #[test]
    fn handler_keys_pick_and_cancel() {
        let d = tempfile::tempdir().unwrap();
        let wins = vec![win(1, "kitty", "zsh", None), win(2, "firefox", "web", None)];
        let mut sh = NullShell::default();
        let mut p = picker(Model::new(wins.clone(), None, true, false), d.path());
        assert_eq!(
            p.event(&mut sh, ShellEvent::Text("kit".into())),
            Flow::Continue
        );
        assert_eq!(sh.frames.len(), 1);
        assert_eq!(p.event(&mut sh, key(Key::Enter)), Flow::Exit);
        assert_eq!(
            p.outcome,
            Some(Outcome::Line("[SELECTION]r/window:1\n".into()))
        );
        // Esc clears, then cancels
        let mut p = picker(Model::new(wins.clone(), None, false, false), d.path());
        p.event(&mut sh, ShellEvent::Text("w".into()));
        assert_eq!(p.event(&mut sh, key(Key::Escape)), Flow::Continue);
        assert_eq!(p.event(&mut sh, key(Key::Escape)), Flow::Exit);
        assert_eq!(p.outcome, Some(Outcome::Cancel));
        // click outside the panel cancels
        let mut p = picker(Model::new(wins.clone(), None, false, false), d.path());
        assert_eq!(p.event(&mut sh, ShellEvent::Outside), Flow::Exit);
        assert_eq!(p.outcome, Some(Outcome::Cancel));
        // Alt+R then Alt+2: no restore flag
        let mut p = picker(Model::new(wins, None, true, false), d.path());
        let alt = |c| {
            ShellEvent::Key(PaletteKey {
                key: Key::Char(c),
                mods: Mods {
                    alt: true,
                    ..Mods::default()
                },
            })
        };
        p.event(&mut sh, alt('r'));
        assert_eq!(p.event(&mut sh, alt('2')), Flow::Exit);
        assert_eq!(
            p.outcome,
            Some(Outcome::Line("[SELECTION]/window:1\n".into()))
        );
    }

    #[test]
    fn handler_click_selects_then_picks() {
        let d = tempfile::tempdir().unwrap();
        let wins = vec![win(1, "kitty", "zsh", None), win(2, "kitty", "vim", None)];
        let mut sh = NullShell::default();
        let mut p = picker(Model::new(wins, None, false, false), d.path());
        let (x, y) = p.doc.centre_of(&model::Hit::Tile(1)).unwrap();
        let click = ShellEvent::Pointer {
            x,
            y,
            pressed: Some(true),
        };
        assert_eq!(p.event(&mut sh, click.clone()), Flow::Continue);
        assert_eq!(p.model.sel, Some(Tile::Win(1)));
        assert_eq!(p.event(&mut sh, click), Flow::Exit);
        assert_eq!(
            p.outcome,
            Some(Outcome::Line("[SELECTION]/window:1\n".into()))
        );
    }

    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    /// Drive `NullShell::run` until the picker exits (or `limit`).
    fn run_null(p: &mut Picker, sh: &mut NullShell) {
        sh.run(p).unwrap();
    }

    #[test]
    fn region_runs_slurp_hidden_and_answers() {
        let d = tempfile::tempdir().unwrap();
        let mut sh = NullShell::default();
        sh.show().unwrap();
        let wins = vec![win(1, "kitty", "zsh", None)];
        let mut p = picker(Model::new(wins.clone(), None, true, true), d.path());
        p.slurp = script(d.path(), "slurp", "echo 'DP-1@10,20,300,200'");
        p.event(&mut sh, key(Key::Tab)); // kitty
        p.event(&mut sh, key(Key::Tab)); // Region
        assert_eq!(p.event(&mut sh, key(Key::Enter)), Flow::Continue);
        assert!(!sh.visible(), "hidden while slurp runs");
        // keys are ignored meanwhile
        assert_eq!(p.event(&mut sh, key(Key::Escape)), Flow::Continue);
        run_null(&mut p, &mut sh);
        assert_eq!(
            p.outcome,
            Some(Outcome::Line(
                "[SELECTION]r/region:DP-1@10,20,300,200\n".into()
            ))
        );
        // slurp that outlives its limit = cancel, and is killed
        let mut p = picker(
            Model::new(vec![win(1, "kitty", "zsh", None)], None, true, true),
            d.path(),
        );
        p.slurp = script(d.path(), "slurp_slow", "exec sleep 30");
        p.slurp_limit = Duration::from_millis(150);
        p.event(&mut sh, key(Key::Tab));
        p.event(&mut sh, key(Key::Tab));
        p.event(&mut sh, key(Key::Enter));
        let t0 = Instant::now();
        run_null(&mut p, &mut sh);
        assert_eq!(p.outcome, Some(Outcome::Cancel));
        assert!(t0.elapsed() < Duration::from_secs(5));
        // slurp cancel (exit 1) = picker cancel
        let mut p = picker(Model::new(wins, None, true, true), d.path());
        p.slurp = script(d.path(), "slurp1", "echo cancelled >&2; exit 1");
        p.event(&mut sh, key(Key::Tab));
        p.event(&mut sh, key(Key::Tab));
        p.event(&mut sh, key(Key::Enter));
        run_null(&mut p, &mut sh);
        assert_eq!(p.outcome, Some(Outcome::Cancel));
    }

    #[test]
    fn lookup_and_previews_arrive_through_wake() {
        let d = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let png = bin.path().join("fixture.png");
        image::RgbaImage::from_pixel(64, 36, image::Rgba([0, 200, 0, 255]))
            .save(&png)
            .unwrap();
        let grim = script(
            bin.path(),
            "grim",
            &format!(
                "[ \"$1\" = -h ] && {{ echo '  -T <id>  toplevel'; exit 0; }}\nfor a; do last=$a; done; cp '{}' \"$last\"",
                png.display()
            ),
        );
        let hyprctl = script(
            bin.path(),
            "hyprctl",
            r#"case "$1" in
clients) echo '[{"address":"0x10","title":"vim","class":"kitty","at":[0,0],"size":[960,540],"stableId":"abc","focusHistoryID":0},{"address":"0x20","title":"zsh","class":"foot","at":[0,0],"size":[960,540],"stableId":"def","focusHistoryID":1}]';;
monitors) echo '[{"name":"DP-1","x":0,"y":0,"width":1920,"height":1080,"scale":1.0,"focused":true,"transform":0}]';;
esac"#,
        );
        let wins = vec![
            win(1, "kitty", "vim", Some(16)),
            win(2, "foot", "zsh", Some(32)),
        ];
        let tools = Tools {
            grim: grim.into_os_string(),
            hyprctl: hyprctl.into_os_string(),
        };
        let mut p = Picker::new(
            Model::new(wins, None, false, false),
            false,
            &Theme::dark(),
            d.path(),
            tools,
        )
        .unwrap();
        let mut sh = NullShell::default();
        sh.show().unwrap();
        p.start(&sh);
        // a wake per answer: lookup, then 3 previews (2 windows + 1 screen)
        let t = Instant::now();
        while p.images.len() < 3 && t.elapsed() < Duration::from_secs(10) {
            p.event(&mut sh, ShellEvent::Wake);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(p.images.len(), 3, "{:?}", p.images);
        assert_eq!(p.model.outputs.len(), 1, "screens from hyprctl monitors");
        let snap = p.doc.snapshot();
        assert!(snap.tiles.iter().all(|t| t.3), "{snap:?}");
    }
}
