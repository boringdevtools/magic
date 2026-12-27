//! Shells: the window-system side (event loop, surface, input → [`ShellEvent`], paint).
//!
//! Selection (plan section 7): `MAGIC_PALETTE_SHELL=layer|winit|null` > Wayland with
//! `zwlr_layer_shell_v1` → layer > winit. On layer compositors winit is never initialised.
//! Owner of this file: T0.3 (contract, frozen); bodies: T1.5 (layer), T1.6 (winit), T3.3 (toplevel).

#[cfg(target_os = "linux")]
pub mod buffers;
#[cfg(target_os = "linux")]
pub mod clip_watch;
#[cfg(target_os = "linux")]
pub mod keymap;
#[cfg(target_os = "linux")]
pub mod layer;
#[cfg(target_os = "linux")]
pub mod layer_input;
pub mod toplevel;
#[cfg(target_os = "linux")]
pub mod toplevel_layer;
pub mod toplevel_winit;
pub mod winit;

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use anyhow::Result;
use palette_core::model::PaletteKey;

/// Env override for the shell choice.
pub const SHELL_ENV: &str = "MAGIC_PALETTE_SHELL";
/// Layer-surface namespace (for `layerrule = blur, magic-palette`) and toplevel `app_id`.
pub const NAMESPACE: &str = "magic-palette";

static APP_ID: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

/// Another toplevel `app_id` for this process (`magic edit`); call it before the first window.
pub fn set_app_id(id: &'static str) {
    let _ = APP_ID.set(id);
}

/// `app_id` of this process's toplevels.
pub fn app_id() -> &'static str {
    APP_ID.get().copied().unwrap_or(NAMESPACE)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Layer,
    Winit,
    /// No window: records frames (daemon tests, `query`).
    Null,
}

/// Pure selection. `layer_shell` = the Wayland registry announced `zwlr_layer_shell_v1`
/// (only probed when `wayland` is true and there is no override).
pub fn choose(over: Option<&str>, wayland: bool, layer_shell: bool) -> Result<Kind, String> {
    match over.map(str::trim).filter(|s| !s.is_empty()) {
        Some("layer") if cfg!(target_os = "linux") => Ok(Kind::Layer),
        Some("layer") => Err(format!("{SHELL_ENV}=layer needs Linux (Wayland)")),
        Some("winit") => Ok(Kind::Winit),
        Some("null") => Ok(Kind::Null),
        Some(other) => Err(format!("{SHELL_ENV}={other:?}: want layer, winit or null")),
        None if wayland && layer_shell && cfg!(target_os = "linux") => Ok(Kind::Layer),
        None => Ok(Kind::Winit),
    }
}

/// Input and lifecycle events a shell delivers to the app, already translated.
#[derive(Debug, Clone, PartialEq)]
pub enum ShellEvent {
    Key(PaletteKey),
    /// Committed text (typing, IME commit, paste).
    Text(String),
    /// IME preedit; empty = cleared. Cursor as byte range into `text`.
    Preedit {
        text: String,
        cursor: Option<(usize, usize)>,
    },
    /// Pointer in logical px relative to the surface; `pressed` = button 1 down/up.
    Pointer {
        x: f32,
        y: f32,
        pressed: Option<bool>,
    },
    /// Lines (positive = down).
    Scroll(f32),
    /// Click outside the panel (layer shell) or focus lost (winit): hide.
    Outside,
    /// The [`Wake`] handle was called (socket command, plugin answer, timer).
    Wake,
    /// Logical size and scale of the surface changed (palette via `event`, the editor toplevel
    /// via `toplevel_event`).
    Resized {
        width: u32,
        height: u32,
        scale: f64,
    },
    /// The user closed the editor toplevel.
    ToplevelClosed,
}

/// What the app tells the loop after an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    Continue,
    /// Leave `Shell::run` (daemon `quit`).
    Exit,
}

/// Wakes a shell's event loop from another thread; cheap, never blocks.
pub trait Wake: Send + Sync {
    fn wake(&self);
}

/// Which surface a paint is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    Palette,
    Toplevel,
}

/// The app side the loop calls into.
pub trait Handler {
    fn event(&mut self, shell: &mut dyn Shell, ev: ShellEvent) -> Flow;
    /// The resolved document to paint for `surface` (`None`: nothing to paint there).
    fn document(&mut self, surface: Surface) -> Option<&mut blitz_dom::BaseDocument>;
    /// Text zoom of a surface: it is painted at its scale times this (the document is laid out
    /// that much smaller).
    fn zoom(&self, surface: Surface) -> f64 {
        let _ = surface;
        1.0
    }
    /// Input and lifecycle events of the built-in editor toplevel (focused there). Palette
    /// events keep going to [`Handler::event`]; `ToplevelClosed` and `Wake` stay there too.
    fn toplevel_event(&mut self, shell: &mut dyn Shell, ev: ShellEvent) -> Flow {
        let _ = (shell, ev);
        Flow::Continue
    }
}

/// Smallest editor toplevel a shell allows (`xdg_toplevel.set_min_size`, winit min size).
pub const TOPLEVEL_MIN: (u32, u32) = (320, 200);

/// The editor window (plan section 7: xdg_toplevel through SCTK on layer compositors, winit
/// window elsewhere; title from the manifest so WM float rules match).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toplevel {
    pub title: String,
    pub width: u32,
    pub height: u32,
    /// Minimum logical size ([`TOPLEVEL_MIN`] for the built-in editor; `(0, 0)` = none).
    pub min: (u32, u32),
}

/// IME caret rectangle in logical px relative to a surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImeRect {
    pub surface: Surface,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

pub trait Shell {
    /// Map the palette surface (layer: create it; winit: show or create the window).
    fn show(&mut self) -> Result<()>;
    /// Unmap it (layer / Wayland: destroy the surface; X11/macOS/Windows: `set_visible(false)`).
    fn hide(&mut self);
    fn visible(&self) -> bool;
    /// The document changed: paint the damaged region on the next frame.
    fn redraw(&mut self, surface: Surface);
    fn waker(&self) -> Arc<dyn Wake>;
    fn open_toplevel(&mut self, spec: &Toplevel) -> Result<()>;
    fn close_toplevel(&mut self);
    /// Where the IME popup should anchor (text-input `set_cursor_rectangle`, winit
    /// `set_ime_cursor_area`). Default: ignored.
    fn ime_rect(&mut self, rect: ImeRect) {
        let _ = rect;
    }
    /// The palette input is a masked prompt step (text-input content purpose `password`).
    /// Default: ignored.
    fn set_input_masked(&mut self, masked: bool) {
        let _ = masked;
    }
    /// Retitle the open editor toplevel (the built-in editor's own toplevel only; the external
    /// editor's terminal keeps its title). Default: ignored.
    fn set_toplevel_title(&mut self, title: &str) {
        let _ = title;
    }
    /// Run the event loop until the handler returns [`Flow::Exit`].
    fn run(&mut self, handler: &mut dyn Handler) -> Result<()>;
}

/// Shell without a window: every `redraw` is recorded as a frame; `run` delivers
/// [`ShellEvent::Wake`] for each wake until the handler exits.
pub struct NullShell {
    visible: bool,
    toplevel: Option<Toplevel>,
    /// Surfaces redrawn so far, in order (palette and toplevel frames).
    pub frames: Vec<Surface>,
    /// `ime_rect` calls, in order.
    pub ime_rects: Vec<ImeRect>,
    tx: Sender<()>,
    rx: Receiver<()>,
}

struct ChannelWake(Sender<()>);

impl Wake for ChannelWake {
    fn wake(&self) {
        let _ = self.0.send(());
    }
}

impl Default for NullShell {
    fn default() -> Self {
        let (tx, rx) = channel();
        NullShell {
            visible: false,
            toplevel: None,
            frames: Vec::new(),
            ime_rects: Vec::new(),
            tx,
            rx,
        }
    }
}

impl NullShell {
    pub fn toplevel(&self) -> Option<&Toplevel> {
        self.toplevel.as_ref()
    }
}

impl Shell for NullShell {
    fn show(&mut self) -> Result<()> {
        self.visible = true;
        Ok(())
    }

    fn hide(&mut self) {
        self.visible = false;
    }

    fn visible(&self) -> bool {
        self.visible
    }

    fn redraw(&mut self, surface: Surface) {
        self.frames.push(surface);
    }

    fn waker(&self) -> Arc<dyn Wake> {
        Arc::new(ChannelWake(self.tx.clone()))
    }

    fn open_toplevel(&mut self, spec: &Toplevel) -> Result<()> {
        self.toplevel = Some(spec.clone());
        Ok(())
    }

    fn close_toplevel(&mut self) {
        self.toplevel = None;
    }

    fn ime_rect(&mut self, rect: ImeRect) {
        self.ime_rects.push(rect);
    }

    fn set_toplevel_title(&mut self, title: &str) {
        if let Some(t) = &mut self.toplevel {
            t.title = title.to_string();
        }
    }

    fn run(&mut self, handler: &mut dyn Handler) -> Result<()> {
        while self.rx.recv().is_ok() {
            if handler.event(self, ShellEvent::Wake) == Flow::Exit {
                break;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_table() {
        let layer = if cfg!(target_os = "linux") {
            Ok(Kind::Layer)
        } else {
            Ok(Kind::Winit)
        };
        type Case<'a> = (Option<&'a str>, bool, bool, Result<Kind, ()>);
        let cases: &[Case] = &[
            (None, true, true, layer),
            (None, true, false, Ok(Kind::Winit)),
            (None, false, false, Ok(Kind::Winit)),
            (Some(""), true, true, layer),
            (Some("winit"), true, true, Ok(Kind::Winit)),
            (Some("null"), false, false, Ok(Kind::Null)),
            (Some("gtk"), true, true, Err(())),
        ];
        for (over, wl, ls, want) in cases {
            let got = choose(*over, *wl, *ls).map_err(|_| ());
            assert_eq!(&got, want, "{over:?} {wl} {ls}");
        }
        assert_eq!(
            choose(Some("layer"), false, false).is_ok(),
            cfg!(target_os = "linux")
        );
    }

    struct Counter(u32);

    impl Handler for Counter {
        fn event(&mut self, shell: &mut dyn Shell, ev: ShellEvent) -> Flow {
            assert_eq!(ev, ShellEvent::Wake);
            self.0 += 1;
            shell.redraw(Surface::Palette);
            if self.0 == 3 {
                Flow::Exit
            } else {
                Flow::Continue
            }
        }

        fn document(&mut self, _: Surface) -> Option<&mut blitz_dom::BaseDocument> {
            None
        }
    }

    #[test]
    fn null_shell_runs_until_exit() {
        let mut s = NullShell::default();
        let w = s.waker();
        std::thread::spawn(move || {
            for _ in 0..5 {
                w.wake();
            }
        });
        let mut h = Counter(0);
        s.run(&mut h).unwrap();
        assert_eq!(h.0, 3);
        assert_eq!(s.frames, vec![Surface::Palette; 3]);
        s.show().unwrap();
        assert!(s.visible());
        s.open_toplevel(&Toplevel {
            title: "kaihuman-braindump".into(),
            width: 760,
            height: 520,
            min: TOPLEVEL_MIN,
        })
        .unwrap();
        assert_eq!(s.toplevel().unwrap().width, 760);
        s.set_toplevel_title("draft");
        assert_eq!(s.toplevel().unwrap().title, "draft");
        let r = ImeRect {
            surface: Surface::Toplevel,
            x: 10,
            y: 20,
            w: 1,
            h: 18,
        };
        s.ime_rect(r);
        assert_eq!(s.ime_rects, vec![r]);
        s.redraw(Surface::Toplevel);
        assert_eq!(s.frames.last(), Some(&Surface::Toplevel));
        // Default `toplevel_event` ignores events.
        let mut h = Counter(0);
        let flow = h.toplevel_event(&mut s, ShellEvent::Text("x".into()));
        assert_eq!((flow, h.0), (Flow::Continue, 0));
        s.close_toplevel();
        s.set_toplevel_title("gone");
        assert!(s.toplevel().is_none());
    }
}
