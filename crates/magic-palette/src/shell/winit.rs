//! winit shell (X11, GNOME, macOS, Windows): the palette as an undecorated window.
//!
//! kaihuman fallback parity (`build_palette` without layer shell): a panel-sized undecorated,
//! transparent, non-resizable window, here also always-on-top and centred on the current
//! monitor. Hide = `set_visible(false)` (X11 / macOS / Windows) or drop the window (Wayland: an
//! unmapped toplevel cannot be re-mapped reliably). Focus lost = [`ShellEvent::Outside`].
//! Paint: blitz-paint → vello_cpu → softbuffer (`VelloCpuWindowRenderer`), whole window (the
//! window *is* the panel document). Paste (Ctrl+V / Shift+Insert): winit has no clipboard, so
//! the first of `wl-paste -n`, `xclip -o -selection clipboard`, `xsel -b -o`, `pbpaste`,
//! `powershell Get-Clipboard` that works. A missing `libxkbcommon-x11` makes winit panic while
//! creating the event loop; [`WinitShell::new`] turns that into an error with the install line.
//! The built-in editor window is a second window (`toplevel_winit.rs`); window events are routed
//! by `WindowId`, input of either window through [`WinitShell::input`].
//! Owner: T1.6 (docs/plans/palette-3-plan.md), E3.2 (docs/plans/palette-editor-plan.md).

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use anyhow::{Result, anyhow};
use anyrender::WindowRenderer;
use anyrender_vello_cpu::VelloCpuWindowRenderer;
use palette_core::model::{Key, Mods, PaletteKey};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{ElementState, Ime, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::run_on_demand::EventLoopExtRunOnDemand;
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::keyboard::{Key as WKey, ModifiersState, NamedKey};
use winit::raw_window_handle::RawWindowHandle;
use winit::window::{
    ImeCapabilities, ImeEnableRequest, ImeRequest, ImeRequestData, Window, WindowAttributes,
    WindowId, WindowLevel,
};

use super::toplevel_winit::{TopWin, is_builtin};
use super::{Flow, Handler, ImeRect, NAMESPACE, Shell, ShellEvent, Surface, Toplevel, Wake};

/// Window size in logical px = the UI document (`ui::theme`, 720 x 460; kaihuman used 620 x 420).
pub use crate::ui::theme::{PANEL_H as HEIGHT, PANEL_W as WIDTH};

/// What one key press means to the app (same contract as the layer keymap).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mapped {
    Key(PaletteKey),
    Text(String),
    Paste,
}

fn named(k: NamedKey) -> Option<Key> {
    Some(match k {
        NamedKey::Escape => Key::Escape,
        NamedKey::Enter => Key::Enter,
        NamedKey::Tab => Key::Tab,
        NamedKey::Backspace => Key::Backspace,
        NamedKey::Delete => Key::Delete,
        NamedKey::ArrowLeft => Key::Left,
        NamedKey::ArrowRight => Key::Right,
        NamedKey::ArrowUp => Key::Up,
        NamedKey::ArrowDown => Key::Down,
        NamedKey::Home => Key::Home,
        NamedKey::End => Key::End,
        NamedKey::PageUp => Key::PageUp,
        NamedKey::PageDown => Key::PageDown,
        _ => return None,
    })
}

pub fn mods(m: ModifiersState) -> Mods {
    Mods {
        ctrl: m.control_key(),
        alt: m.alt_key(),
        shift: m.shift_key(),
        logo: m.meta_key(),
    }
}

/// Map a winit key press (logical key, modifiers, committed text).
pub fn map(key: &WKey, mods: Mods, text: Option<&str>) -> Option<Mapped> {
    let cmd = mods.ctrl || mods.alt || mods.logo;
    let is_v = matches!(key, WKey::Character(c) if c.eq_ignore_ascii_case("v"));
    if (mods.ctrl && !mods.alt && !mods.logo && is_v)
        || (mods.shift && !cmd && matches!(key, WKey::Named(NamedKey::Insert)))
    {
        return Some(Mapped::Paste);
    }
    match key {
        WKey::Named(n) => {
            if let Some(k) = named(*n) {
                return Some(Mapped::Key(PaletteKey { key: k, mods }));
            }
        }
        WKey::Character(c) if cmd => {
            let ch = c.chars().next()?;
            let lower = ch.to_lowercase().next().unwrap_or(ch);
            return Some(Mapped::Key(PaletteKey {
                key: Key::Char(lower),
                mods,
            }));
        }
        _ => {}
    }
    if cmd {
        return None;
    }
    let t = text.filter(|t| !t.is_empty() && !t.chars().any(char::is_control))?;
    Some(Mapped::Text(t.to_string()))
}

/// Turn winit's event-loop creation panic into an actionable message.
pub fn explain_init_failure(panic_msg: &str) -> String {
    if panic_msg.contains("xkbcommon") || panic_msg.contains("libxkbcommon-x11") {
        format!(
            "cannot start the window shell: libxkbcommon-x11 is missing ({panic_msg}); install \
             it: sudo apt-get install -y libxkbcommon-x11-0 (Fedora: sudo dnf install \
             libxkbcommon-x11)"
        )
    } else {
        format!("cannot start the window shell: {panic_msg}")
    }
}

/// Read the clipboard with the first external tool that works (`None`: nothing / no tool).
pub fn read_clipboard() -> Option<String> {
    const TOOLS: &[&[&str]] = &[
        &["wl-paste", "-n"],
        &["xclip", "-o", "-selection", "clipboard"],
        &["xsel", "-b", "-o"],
        &["pbpaste"],
        &["powershell", "-NoProfile", "-Command", "Get-Clipboard"],
    ];
    TOOLS.iter().find_map(|argv| {
        let out = output_within(argv, std::time::Duration::from_secs(1))?;
        (!out.is_empty()).then(|| String::from_utf8_lossy(&out).into_owned())
    })
}

/// stdout of `argv` if it succeeds within `limit`; a hung tool (unresponsive selection owner)
/// is killed.
fn output_within(argv: &[&str], limit: std::time::Duration) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut child = std::process::Command::new(argv[0])
        .args(&argv[1..])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = stdout.read_to_end(&mut b);
        b
    });
    let t = std::time::Instant::now();
    let ok = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st.success(),
            Ok(None) if t.elapsed() < limit => {
                std::thread::sleep(std::time::Duration::from_millis(10))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    let out = reader.join().ok()?;
    ok.then_some(out)
}

struct ProxyWake(EventLoopProxy);

impl Wake for ProxyWake {
    fn wake(&self) {
        self.0.wake_up();
    }
}

/// Window state shared between the `Shell` methods and the event loop callbacks.
struct Win {
    window: Arc<dyn Window>,
    renderer: VelloCpuWindowRenderer,
    /// Wayland windows are dropped on hide instead of unmapped.
    wayland: bool,
    /// `Focused(true)` seen since the last show (ignore the initial unfocused state).
    focused_once: bool,
}

pub struct WinitShell {
    event_loop: Option<EventLoop>,
    proxy: EventLoopProxy,
    win: Option<Win>,
    /// `show()` called while no event loop was at hand: create the window in the next callback.
    want_window: bool,
    visible: bool,
    mods: Mods,
    cursor: PhysicalPosition<f64>,
    pending: Vec<ShellEvent>,
    exit: bool,
    /// Clipboard text read by a paste thread (with the surface that asked), delivered on the
    /// next proxy wake.
    pasted: Arc<std::sync::Mutex<Vec<(Surface, String)>>>,
    /// Last paint duration (tests / perf).
    pub last_paint: std::time::Duration,
    /// The built-in editor window.
    top: Option<TopWin>,
    /// `open_toplevel` called: create the editor window in the next callback.
    want_top: Option<Toplevel>,
    /// Events for `Handler::toplevel_event`.
    top_pending: Vec<ShellEvent>,
    /// Last editor window paint duration.
    pub top_last_paint: std::time::Duration,
}

impl WinitShell {
    /// Create the event loop (main thread on macOS; `any_thread` for tests elsewhere).
    pub fn new(any_thread: bool) -> Result<Self> {
        let built = catch_unwind(AssertUnwindSafe(|| {
            let mut b = EventLoop::builder();
            #[cfg(all(target_os = "linux", not(target_os = "android")))]
            {
                use winit::platform::wayland::EventLoopBuilderExtWayland;
                use winit::platform::x11::EventLoopBuilderExtX11;
                EventLoopBuilderExtX11::with_any_thread(&mut b, any_thread);
                EventLoopBuilderExtWayland::with_any_thread(&mut b, any_thread);
            }
            #[cfg(target_os = "windows")]
            {
                use winit::platform::windows::EventLoopBuilderExtWindows;
                b.with_any_thread(any_thread);
            }
            let _ = any_thread;
            b.build()
        }));
        let event_loop = match built {
            Ok(Ok(el)) => el,
            Ok(Err(e)) => return Err(anyhow!(explain_init_failure(&e.to_string()))),
            Err(p) => {
                let msg = p
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_else(|| "panic".into());
                return Err(anyhow!(explain_init_failure(&msg)));
            }
        };
        Ok(WinitShell {
            proxy: event_loop.create_proxy(),
            event_loop: Some(event_loop),
            win: None,
            want_window: false,
            visible: false,
            mods: Mods::default(),
            cursor: PhysicalPosition::new(0.0, 0.0),
            pending: Vec::new(),
            exit: false,
            pasted: Arc::default(),
            last_paint: Default::default(),
            top: None,
            want_top: None,
            top_pending: Vec::new(),
            top_last_paint: Default::default(),
        })
    }

    fn create_window(&mut self, el: &dyn ActiveEventLoop) -> Result<()> {
        let mut attrs = WindowAttributes::default()
            .with_title(NAMESPACE)
            .with_surface_size(LogicalSize::new(WIDTH, HEIGHT))
            .with_decorations(false)
            .with_transparent(true)
            .with_resizable(false)
            .with_window_level(WindowLevel::AlwaysOnTop)
            .with_visible(true);
        let monitor = el
            .primary_monitor()
            .or_else(|| el.available_monitors().next());
        if let Some(m) = monitor
            && let (Some(pos), Some(mode)) = (m.position(), m.current_video_mode())
        {
            let scale = m.scale_factor();
            let size = mode.size();
            let w = (WIDTH as f64 * scale) as i32;
            let h = (HEIGHT as f64 * scale) as i32;
            attrs = attrs.with_position(PhysicalPosition::new(
                pos.x + (size.width as i32 - w) / 2,
                pos.y + (size.height as i32 - h) / 2,
            ));
        }
        let window: Arc<dyn Window> = Arc::from(el.create_window(attrs)?);
        let wayland = matches!(
            window
                .rwh_06_window_handle()
                .window_handle()
                .map(|h| h.as_raw()),
            Ok(RawWindowHandle::Wayland(_))
        );
        let mut renderer = VelloCpuWindowRenderer::new();
        let size = window.surface_size();
        renderer.resume(Arc::new(window.clone()), size.width, size.height, || {});
        renderer.complete_resume();
        if let Some(req) = ImeEnableRequest::new(
            ImeCapabilities::new().with_cursor_area(),
            ImeRequestData::default(),
        ) {
            let _ = window.request_ime_update(ImeRequest::Enable(req));
        }
        window.focus_window();
        window.request_redraw();
        let scale = window.scale_factor();
        self.pending.push(ShellEvent::Resized {
            width: (size.width as f64 / scale).round() as u32,
            height: (size.height as f64 / scale).round() as u32,
            scale,
        });
        self.win = Some(Win {
            window,
            renderer,
            wayland,
            focused_once: false,
        });
        Ok(())
    }

    fn paint(&mut self, handler: &mut dyn Handler) {
        let Some(win) = self.win.as_mut() else {
            return;
        };
        let t0 = std::time::Instant::now();
        let size = win.window.surface_size();
        let scale = win.window.scale_factor();
        let Some(doc) = handler.document(Surface::Palette) else {
            return;
        };
        let vp = doc.viewport();
        if vp.window_size != (size.width, size.height)
            || (vp.hidpi_scale as f64 - scale).abs() > 1e-6
        {
            let mut next = vp.clone();
            next.window_size = (size.width, size.height);
            next.hidpi_scale = scale as f32;
            doc.set_viewport(next);
            doc.resolve(0.0);
        }
        win.renderer.render(|scene| {
            blitz_paint::paint_scene(scene, doc, scale, size.width, size.height, 0, 0)
        });
        self.last_paint = t0.elapsed();
    }

    /// Queue `ev` for the handler of `to`.
    fn emit(&mut self, to: Surface, ev: ShellEvent) {
        match to {
            Surface::Palette => self.pending.push(ev),
            Surface::Toplevel => self.top_pending.push(ev),
        }
    }

    fn key(&mut self, to: Surface, key: &WKey, text: Option<&str>) {
        match map(key, self.mods, text) {
            Some(Mapped::Key(k)) => self.emit(to, ShellEvent::Key(k)),
            Some(Mapped::Text(t)) => self.emit(to, ShellEvent::Text(t)),
            // Off the event-loop thread: a slow clipboard tool must not freeze the palette.
            Some(Mapped::Paste) => {
                let (pasted, proxy) = (self.pasted.clone(), self.proxy.clone());
                std::thread::spawn(move || {
                    if let Some(t) = read_clipboard() {
                        if let Ok(mut p) = pasted.lock() {
                            p.push((to, t));
                        }
                        proxy.wake_up();
                    }
                });
            }
            None => {}
        }
    }

    /// Input shared by both windows (keys, IME, pointer, wheel) for surface `to` at `scale`;
    /// `false` = not an input event.
    fn input(&mut self, to: Surface, scale: f64, event: WindowEvent) -> bool {
        let logical = |p: PhysicalPosition<f64>| ((p.x / scale) as f32, (p.y / scale) as f32);
        match event {
            WindowEvent::ModifiersChanged(m) => self.mods = mods(m.state()),
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                self.key(to, &event.logical_key, event.text.as_deref());
            }
            WindowEvent::Ime(Ime::Preedit(text, cursor)) => {
                self.emit(to, ShellEvent::Preedit { text, cursor })
            }
            WindowEvent::Ime(Ime::Commit(text)) => self.emit(to, ShellEvent::Text(text)),
            WindowEvent::PointerMoved { position, .. } => {
                if to == Surface::Palette {
                    self.cursor = position;
                }
                let (x, y) = logical(position);
                self.emit(
                    to,
                    ShellEvent::Pointer {
                        x,
                        y,
                        pressed: None,
                    },
                );
            }
            WindowEvent::PointerButton {
                state,
                button,
                position,
                ..
            } if button.clone().mouse_button() == Some(MouseButton::Left) => {
                if to == Surface::Palette {
                    self.cursor = position;
                }
                let (x, y) = logical(position);
                self.emit(
                    to,
                    ShellEvent::Pointer {
                        x,
                        y,
                        pressed: Some(state == ElementState::Pressed),
                    },
                );
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, y) => -y,
                    MouseScrollDelta::PixelDelta(p) => (-p.y / 15.0) as f32,
                    _ => 0.0,
                };
                if lines != 0.0 {
                    self.emit(to, ShellEvent::Scroll(lines));
                }
            }
            _ => return false,
        }
        true
    }

    /// Events of the editor window.
    fn top_event(&mut self, handler: &mut dyn Handler, event: WindowEvent) {
        let Some(top) = self.top.as_mut() else { return };
        let scale = top.scale();
        match event {
            WindowEvent::RedrawRequested => {
                if let Some(d) = top.paint(handler) {
                    self.top_last_paint = d;
                }
            }
            WindowEvent::SurfaceResized(size) => {
                let ev = top.resized(size.width, size.height);
                self.top_pending.push(ev);
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                let size = top.window.surface_size();
                let ev = top.resized(size.width, size.height);
                self.top_pending.push(ev);
            }
            WindowEvent::CloseRequested => self.pending.push(ShellEvent::ToplevelClosed),
            // Destroyed from outside (X11 `XDestroyWindow`, xkill): the editor is gone.
            WindowEvent::Destroyed => {
                self.top = None;
                self.top_pending.clear();
                self.pending.push(ShellEvent::ToplevelClosed);
            }
            other => {
                self.input(Surface::Toplevel, scale, other);
            }
        }
    }
}

impl Shell for WinitShell {
    fn show(&mut self) -> Result<()> {
        self.visible = true;
        match &mut self.win {
            Some(w) => {
                w.focused_once = false;
                w.window.set_visible(true);
                w.window.focus_window();
                w.window.request_redraw();
            }
            None => self.want_window = true,
        }
        Ok(())
    }

    fn hide(&mut self) {
        self.visible = false;
        self.want_window = false;
        if let Some(w) = &self.win {
            if w.wayland {
                self.win = None;
            } else {
                w.window.set_visible(false);
            }
        }
    }

    fn visible(&self) -> bool {
        self.visible
    }

    fn redraw(&mut self, surface: Surface) {
        match surface {
            Surface::Palette => {
                if let Some(w) = &self.win {
                    w.window.request_redraw();
                }
            }
            Surface::Toplevel => {
                if let Some(t) = &self.top {
                    t.window.request_redraw();
                }
            }
        }
    }

    fn waker(&self) -> Arc<dyn Wake> {
        Arc::new(ProxyWake(self.proxy.clone()))
    }

    fn open_toplevel(&mut self, spec: &Toplevel) -> Result<()> {
        if !is_builtin(spec) {
            return super::toplevel::open(spec);
        }
        // One editor window at a time: an open one is retitled and raised.
        match &self.top {
            Some(t) => {
                t.window.set_title(&spec.title);
                t.window.focus_window();
            }
            None => self.want_top = Some(spec.clone()),
        }
        Ok(())
    }

    fn close_toplevel(&mut self) {
        self.want_top = None;
        self.top = None;
        // Events of the closed window must not reach the next one.
        self.top_pending.clear();
        super::toplevel::close();
    }

    fn set_toplevel_title(&mut self, title: &str) {
        if let Some(t) = &self.top {
            t.window.set_title(title);
        } else if let Some(w) = self.want_top.as_mut() {
            w.title = title.to_string();
        }
    }

    fn ime_rect(&mut self, rect: ImeRect) {
        match rect.surface {
            Surface::Toplevel => {
                if let Some(t) = &self.top {
                    t.ime_rect(rect);
                }
            }
            Surface::Palette => {
                if let Some(w) = &self.win {
                    let _ = w.window.request_ime_update(ImeRequest::Update(
                        ImeRequestData::default().with_cursor_area(
                            winit::dpi::LogicalPosition::new(rect.x, rect.y).into(),
                            LogicalSize::new(rect.w.max(1), rect.h.max(1)).into(),
                        ),
                    ));
                }
            }
        }
    }

    fn run(&mut self, handler: &mut dyn Handler) -> Result<()> {
        let mut el = self
            .event_loop
            .take()
            .ok_or_else(|| anyhow!("winit shell: run called twice"))?;
        self.exit = false;
        let res = el.run_app_on_demand(App {
            shell: &mut *self,
            handler,
        });
        self.event_loop = Some(el);
        res.map_err(|e| anyhow!("winit event loop: {e}"))
    }
}

struct App<'a> {
    shell: &'a mut WinitShell,
    handler: &'a mut dyn Handler,
}

impl App<'_> {
    /// Deliver queued events, then do what the handler asked for (window creation needs `el`).
    fn flush(&mut self, el: &dyn ActiveEventLoop) {
        self.deliver();
        if let Some(spec) = self.shell.want_top.take()
            && self.shell.top.is_none()
            && !self.shell.exit
        {
            match TopWin::create(el, &spec) {
                Ok((top, resized)) => {
                    self.shell.top = Some(top);
                    self.shell.top_pending.push(resized);
                }
                Err(e) => eprintln!("magic-palette: editor window: {e:#}"),
            }
            self.deliver();
        }
        if self.shell.want_window && self.shell.win.is_none() && !self.shell.exit {
            self.shell.want_window = false;
            if let Err(e) = self.shell.create_window(el) {
                eprintln!("magic-palette: {e:#}");
                self.shell.visible = false;
            }
            // Resized from create_window.
            let events = std::mem::take(&mut self.shell.pending);
            for ev in events {
                if self.handler.event(self.shell, ev) == Flow::Exit {
                    self.shell.exit = true;
                }
            }
        }
        if self.shell.exit {
            self.shell.win = None;
            self.shell.top = None;
            el.exit();
        }
    }

    /// Hand queued palette and editor events to the handler until none are left.
    fn deliver(&mut self) {
        loop {
            let events = std::mem::take(&mut self.shell.pending);
            let top = std::mem::take(&mut self.shell.top_pending);
            if events.is_empty() && top.is_empty() {
                break;
            }
            for ev in events {
                if self.handler.event(self.shell, ev) == Flow::Exit {
                    self.shell.exit = true;
                }
            }
            for ev in top {
                if self.handler.toplevel_event(self.shell, ev) == Flow::Exit {
                    self.shell.exit = true;
                }
            }
            if self.shell.exit {
                break;
            }
        }
    }
}

impl ApplicationHandler for App<'_> {
    fn can_create_surfaces(&mut self, el: &dyn ActiveEventLoop) {
        self.flush(el);
    }

    fn proxy_wake_up(&mut self, el: &dyn ActiveEventLoop) {
        let pasted: Vec<(Surface, String)> = self
            .shell
            .pasted
            .lock()
            .map(|mut p| p.drain(..).collect())
            .unwrap_or_default();
        let sh = &mut *self.shell;
        for (to, t) in pasted {
            // A paste for an editor window closed meanwhile is dropped.
            if to == Surface::Palette || sh.top.is_some() {
                sh.emit(to, ShellEvent::Text(t));
            }
        }
        sh.pending.push(ShellEvent::Wake);
        self.flush(el);
    }

    fn window_event(&mut self, el: &dyn ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let sh = &mut *self.shell;
        if sh.top.as_ref().is_some_and(|t| t.id == id) {
            sh.top_event(self.handler, event);
            self.flush(el);
            return;
        }
        // Late events of a dropped window (closed editor, hidden Wayland palette) are ignored.
        if sh.win.as_ref().is_none_or(|w| w.window.id() != id) {
            return;
        }
        let scale = sh.win.as_ref().map_or(1.0, |w| w.window.scale_factor());
        match event {
            WindowEvent::RedrawRequested => {
                if sh.visible {
                    sh.paint(self.handler);
                }
            }
            WindowEvent::SurfaceResized(size) => {
                if let Some(w) = sh.win.as_mut() {
                    w.renderer.set_size(size.width, size.height);
                    let scale = w.window.scale_factor();
                    sh.pending.push(ShellEvent::Resized {
                        width: (size.width as f64 / scale).round() as u32,
                        height: (size.height as f64 / scale).round() as u32,
                        scale,
                    });
                    w.window.request_redraw();
                }
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                if let Some(w) = &sh.win {
                    w.window.request_redraw();
                }
            }
            WindowEvent::CloseRequested => {
                // Closing only hides (kaihuman: prevent_close + hide).
                sh.pending.push(ShellEvent::Outside);
            }
            WindowEvent::Focused(true) => {
                if let Some(w) = sh.win.as_mut() {
                    w.focused_once = true;
                }
            }
            WindowEvent::Focused(false) => {
                if sh.visible && sh.win.as_ref().is_some_and(|w| w.focused_once) {
                    sh.pending.push(ShellEvent::Outside);
                }
            }
            other => {
                sh.input(Surface::Palette, scale, other);
            }
        }
        self.flush(el);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(s: &str) -> WKey {
        WKey::Character(s.into())
    }

    fn key(s: &str) -> Option<Mapped> {
        Some(Mapped::Key(s.parse().unwrap()))
    }

    #[test]
    fn keymap_table() {
        let none = Mods::default();
        let ctrl = Mods { ctrl: true, ..none };
        let shift = Mods {
            shift: true,
            ..none
        };
        let alt = Mods { alt: true, ..none };
        let cases: Vec<(WKey, Mods, Option<&str>, Option<Mapped>)> = vec![
            (WKey::Named(NamedKey::Escape), none, None, key("esc")),
            (
                WKey::Named(NamedKey::Enter),
                shift,
                Some("\r"),
                key("shift+enter"),
            ),
            (
                WKey::Named(NamedKey::Enter),
                ctrl,
                Some("\r"),
                key("ctrl+enter"),
            ),
            (WKey::Named(NamedKey::Tab), shift, None, key("shift+tab")),
            (
                WKey::Named(NamedKey::Backspace),
                none,
                None,
                key("backspace"),
            ),
            (WKey::Named(NamedKey::ArrowDown), none, None, key("down")),
            (WKey::Named(NamedKey::PageUp), none, None, key("pageup")),
            (ch("s"), ctrl, Some("\u{13}"), key("ctrl+s")),
            (
                ch("S"),
                Mods {
                    shift: true,
                    ..ctrl
                },
                None,
                key("ctrl+shift+s"),
            ),
            (ch("m"), alt, Some("m"), key("alt+m")),
            (ch("v"), ctrl, None, Some(Mapped::Paste)),
            (
                WKey::Named(NamedKey::Insert),
                shift,
                None,
                Some(Mapped::Paste),
            ),
            (ch(" "), ctrl, Some(" "), key("ctrl+space")),
            (ch(" "), none, Some(" "), Some(Mapped::Text(" ".into()))),
            (ch("a"), none, Some("a"), Some(Mapped::Text("a".into()))),
            (ch("Ä"), shift, Some("Ä"), Some(Mapped::Text("Ä".into()))),
            (WKey::Named(NamedKey::Shift), shift, None, None),
            (WKey::Named(NamedKey::F5), none, None, None),
        ];
        for (k, m, t, want) in cases {
            assert_eq!(map(&k, m, t), want, "{k:?} {m:?}");
        }
    }

    #[test]
    fn clipboard_tool_timeout() {
        let t = std::time::Instant::now();
        assert_eq!(
            output_within(&["sleep", "5"], std::time::Duration::from_millis(200)),
            None
        );
        assert!(t.elapsed() < std::time::Duration::from_secs(2));
        assert_eq!(
            output_within(&["echo", "hi"], std::time::Duration::from_secs(2)),
            Some(b"hi\n".to_vec())
        );
        assert_eq!(
            output_within(&["false"], std::time::Duration::from_secs(2)),
            None
        );
    }

    #[test]
    fn init_failure_message() {
        let m = explain_init_failure("Failed to load libxkbcommon-x11.so.0");
        assert!(m.contains("apt-get install -y libxkbcommon-x11-0"), "{m}");
        assert!(explain_init_failure("no display").contains("no display"));
    }
}
