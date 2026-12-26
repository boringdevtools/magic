//! `magic-palette edit [--line N] [FILE]`: the text editor (`magic edit`). One process, one
//! window, one file; the compositor arranges them. It is the braindump's editor (`editor_host`,
//! `ui::edit_doc`, `palette-edit`) with files: open, save, unsaved text, line numbers, colours.
//! Exit: 0 closed, 1 no window, 2 usage.

pub mod files;
pub mod lang;
pub mod store;
pub mod win;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use palette_core::paths::Paths;

use crate::app::{Timer, disk_stamp};
use crate::editor_host::Metrics;
use crate::shell::{
    self, Flow, Handler, ImeRect, Kind, NullShell, SHELL_ENV, Shell, ShellEvent, Surface,
    TOPLEVEL_MIN, Toplevel, Wake,
};
use crate::ui::edit_doc::{CODE_SLOTS, EditDoc};
use crate::ui::theme::Theme;
use win::{Action, Win};

pub const APP_ID: &str = "magic-edit";
const USAGE: &str = "usage: magic-palette edit [--line N] [FILE[:LINE]]";
/// How often the open file is looked at for changes by others.
const LOOK: Duration = Duration::from_secs(1);
const SIZE: (u32, u32) = (1000, 720);
/// Below this width the status line has no room for every key hint.
const NARROW: f64 = 640.0;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Args {
    pub file: Option<PathBuf>,
    pub line: Option<usize>,
}

/// `exists` tells `notes:12` the file from line 12 of `notes`.
pub fn parse_args(args: &[String], exists: impl Fn(&Path) -> bool) -> Result<Args, String> {
    let mut out = Args::default();
    let mut it = args.iter();
    let mut plain = false;
    while let Some(a) = it.next() {
        match a.as_str() {
            "--" if !plain => plain = true,
            "--line" if !plain => {
                let n = it.next().and_then(|n| n.parse().ok());
                out.line = Some(n.ok_or("--line needs a number")?);
            }
            a if a.starts_with('-') && !plain => return Err(format!("unexpected: {a}")),
            a if out.file.is_some() => return Err(format!("one file only: {a}")),
            a => {
                let mut file = PathBuf::from(a);
                if !exists(&file)
                    && let Some((f, n)) = a.trim_end_matches(':').rsplit_once(':')
                    && let Ok(n) = n.parse()
                    && exists(Path::new(f))
                {
                    file = f.into();
                    out.line = Some(n);
                }
                out.file = Some(file);
            }
        }
    }
    Ok(out)
}

/// Wakes the window when the file it shows changes on disk.
struct Watch(Arc<Mutex<Option<PathBuf>>>);

impl Watch {
    fn new(waker: Arc<dyn Wake>) -> Watch {
        let path: Arc<Mutex<Option<PathBuf>>> = Arc::default();
        let shared = Arc::downgrade(&path);
        std::thread::spawn(move || {
            let mut seen = (None, None);
            loop {
                std::thread::sleep(LOOK);
                let Some(path) = shared.upgrade() else { return };
                let path = path.lock().unwrap().clone();
                let now = (path.clone(), path.as_deref().and_then(disk_stamp));
                if now != seen {
                    if now.0 == seen.0 {
                        waker.wake();
                    }
                    seen = now;
                }
            }
        });
        Watch(path)
    }

    fn set(&self, path: Option<&Path>) {
        let mut p = self.0.lock().unwrap();
        if p.as_deref() != path {
            *p = path.map(Path::to_path_buf);
        }
    }
}

/// The window: [`Win`] drawn by [`EditDoc`].
pub struct Edit {
    pub win: Win,
    pub doc: EditDoc,
    /// Size of the surface, before the zoom, and its scale.
    size: (u32, u32, f64),
    laid_out: f64,
    title: String,
    epoch: Instant,
    timer: Timer,
    watch: Watch,
    exe: Option<PathBuf>,
}

impl Edit {
    pub fn new(win: Win, theme: &Theme, waker: Arc<dyn Wake>) -> anyhow::Result<Edit> {
        let doc = EditDoc::with_slots(theme, SIZE.0, SIZE.1, 1.0, CODE_SLOTS)?;
        let mut e = Edit {
            win,
            doc,
            size: (SIZE.0, SIZE.1, 1.0),
            laid_out: 0.0,
            title: String::new(),
            epoch: Instant::now(),
            timer: Timer::new(waker.clone()),
            watch: Watch::new(waker),
            exe: std::env::current_exe().ok(),
        };
        e.lay_out();
        Ok(e)
    }

    fn now(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64
    }

    /// Size, zoom or shape changed: the text area in cells follows.
    fn lay_out(&mut self) {
        let (w, h, scale) = self.size;
        let z = self.win.zoom;
        self.doc.set_shape(self.win.shape());
        self.doc.resize(
            (w as f64 / z).ceil() as u32,
            (h as f64 / z).ceil() as u32,
            (scale * z) as f32,
        );
        let (cols, rows) = self.doc.text_area();
        let (x0, y0, cell_w, cell_h) = self.doc.cell_rect(0, 0);
        let m = Metrics {
            x0,
            y0,
            cell_w,
            cell_h,
        };
        self.win.set_area(m, cols, rows, self.now());
        self.laid_out = z;
    }

    pub fn open_window(&mut self, shell: &mut dyn Shell) -> anyhow::Result<()> {
        self.title = self.win.title();
        shell.open_toplevel(&Toplevel {
            title: self.title.clone(),
            width: SIZE.0,
            height: SIZE.1,
            min: TOPLEVEL_MIN,
        })?;
        self.render(shell);
        Ok(())
    }

    fn render(&mut self, shell: &mut dyn Shell) {
        if self.laid_out != self.win.zoom || self.doc.set_shape(self.win.shape()) {
            self.lay_out();
        }
        let (frame, toks) = self.win.frame();
        let mut chrome = self.win.chrome();
        if f64::from(self.size.0) / self.win.zoom < NARROW {
            // The last one: the command list, which has the rest.
            chrome.hints.drain(..chrome.hints.len().saturating_sub(1));
        }
        self.doc.apply_code(&frame, &chrome, &toks);
        let title = self.win.title();
        if title != self.title {
            shell.set_toplevel_title(&title);
            self.title = title;
        }
        let caret = (frame.rows.iter().enumerate()).find_map(|(i, r)| r.caret_cell.map(|c| (i, c)));
        if let Some((row, cell)) = caret {
            let cols = self.doc.text_area().0;
            let (x, y, w, h) = self.doc.cell_rect(row, cell.min(cols.saturating_sub(1)));
            let px = |v: f32| (f64::from(v) * self.win.zoom) as i32;
            shell.ime_rect(ImeRect {
                surface: Surface::Toplevel,
                x: px(x),
                y: px(y),
                w: px(w).max(1),
                h: px(h),
            });
        }
        self.watch.set(self.win.path());
        let due = self.win.deadline();
        self.timer
            .arm(due.map(|ms| self.epoch + Duration::from_millis(ms)));
        shell.redraw(Surface::Toplevel);
    }

    fn act(&mut self, shell: &mut dyn Shell, actions: Vec<Action>) -> Flow {
        for a in actions {
            match a {
                Action::Copy(text) => {
                    if let Err(e) = palette_core::fx::clip::copy(&text) {
                        self.win.host().note(&e);
                    }
                }
                Action::Window(file) => {
                    if let Err(e) = self.another(file.as_deref()) {
                        self.win.host().note(&format!("no new window: {e}"));
                    }
                }
                Action::Quit => {
                    shell.close_toplevel();
                    return Flow::Exit;
                }
            }
        }
        self.render(shell);
        Flow::Continue
    }

    fn another(&self, file: Option<&Path>) -> std::io::Result<()> {
        use std::os::unix::process::CommandExt;
        let exe = (self.exe.as_ref()).ok_or_else(|| std::io::Error::other("no program"))?;
        let mut c = Command::new(exe);
        c.arg("edit");
        if let Some(f) = file {
            c.arg("--").arg(f);
        }
        // It outlives this window and the terminal that started it.
        let mut child = c
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()?;
        std::thread::spawn(move || child.wait());
        Ok(())
    }
}

impl Handler for Edit {
    fn event(&mut self, shell: &mut dyn Shell, ev: ShellEvent) -> Flow {
        match ev {
            ShellEvent::Wake => {
                self.win.poll(self.now());
                if self.win.check_disk() {
                    self.render(shell);
                } else {
                    let due = self.win.deadline();
                    self.timer
                        .arm(due.map(|ms| self.epoch + Duration::from_millis(ms)));
                }
                Flow::Continue
            }
            ShellEvent::ToplevelClosed => {
                let a = self.win.event(&ev, self.now());
                self.act(shell, a)
            }
            _ => Flow::Continue,
        }
    }

    fn toplevel_event(&mut self, shell: &mut dyn Shell, ev: ShellEvent) -> Flow {
        let z = self.win.zoom as f32;
        let ev = match ev {
            ShellEvent::Resized {
                width,
                height,
                scale,
            } => {
                self.size = (width, height, scale);
                self.lay_out();
                self.render(shell);
                return Flow::Continue;
            }
            ShellEvent::Pointer { x, y, pressed } => ShellEvent::Pointer {
                x: x / z,
                y: y / z,
                pressed,
            },
            ev => ev,
        };
        let a = self.win.event(&ev, self.now());
        self.act(shell, a)
    }

    fn document(&mut self, surface: Surface) -> Option<&mut blitz_dom::BaseDocument> {
        match surface {
            Surface::Palette => None,
            Surface::Toplevel => Some(self.doc.document()),
        }
    }

    fn zoom(&self, _: Surface) -> f64 {
        self.win.zoom
    }
}

fn open_shell() -> Result<Box<dyn Shell>, String> {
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
        Kind::Layer => match shell::layer::LayerShell::connect_plain() {
            Ok(l) => Ok(Box::new(l)),
            Err(_) if over.is_none() => winit(),
            Err(e) => Err(format!("{e:#}")),
        },
        _ => winit(),
    }
}

/// `magic-palette edit …`: exit code.
pub fn run(args: &[String]) -> i32 {
    let a = match parse_args(args, Path::exists) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("magic-palette: {e}\n{USAGE}");
            return 2;
        }
    };
    shell::set_app_id(APP_ID);
    let paths = Paths::from_env();
    let home = std::env::var_os("HOME").map_or_else(|| "/".into(), PathBuf::from);
    let place = files::Place {
        cwd: std::env::current_dir().unwrap_or_else(|_| home.clone()),
        home,
    };
    let mut win = Win::new(store::Store::new(&paths.state), place);
    match &a.file {
        None => win.start_empty(),
        Some(f) => {
            if let Err(e) = win.open(f, a.line) {
                // Started from a launcher nobody sees stderr: the window says it too.
                eprintln!("magic-palette: edit: {e}");
                win.host().note(&e);
            }
        }
    }
    let settings = crate::theme_live::read_settings(&paths.settings_file()).unwrap_or_default();
    let theme = crate::theme_live::resolve(settings.theme.as_ref());
    let done = open_shell().and_then(|mut sh| {
        let mut e = Edit::new(win, &theme, sh.waker()).map_err(|e| format!("{e:#}"))?;
        e.open_window(sh.as_mut()).map_err(|e| format!("{e:#}"))?;
        sh.run(&mut e).map_err(|e| format!("{e:#}"))
    });
    match done {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("magic-palette: edit: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests;
