//! The annotate window: winit toplevel titled `magic shot` (float rule by title), frames from
//! [`View`] blitted with softbuffer (no vello: the frame is plain pixels). Sized to the image
//! plus the bar in physical px; the compositor may make it smaller, then the image is fitted.

use std::num::NonZeroU32;
use std::sync::Arc;

use anyhow::{Context as _, Result, anyhow};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::run_on_demand::EventLoopExtRunOnDemand;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{Key as WKey, ModifiersState, NamedKey};
use winit::window::{Window, WindowAttributes, WindowId};

use super::draw::BAR_H;
use super::view::{View, to_xrgb};
use super::{Action, Editor, KeyIn, Opts, draw};

/// The window title (compositor float rules match it).
pub const TITLE: &str = "magic shot";

/// A winit key as the editor sees it.
pub fn key_in(k: &WKey) -> Option<KeyIn> {
    match k {
        WKey::Named(NamedKey::Enter) => Some(KeyIn::Enter),
        WKey::Named(NamedKey::Escape) => Some(KeyIn::Esc),
        WKey::Character(s) => s
            .chars()
            .next()
            .map(|c| KeyIn::Char(c.to_ascii_lowercase())),
        _ => None,
    }
}

struct Win {
    window: Arc<dyn Window>,
    surface: softbuffer::Surface<Arc<dyn Window>, Arc<dyn Window>>,
    _ctx: softbuffer::Context<Arc<dyn Window>>,
}

struct App {
    ed: Editor,
    view: View,
    win: Option<Win>,
    mods: ModifiersState,
    done: Option<Action>,
    err: Option<anyhow::Error>,
}

impl App {
    fn open(&mut self, el: &dyn ActiveEventLoop) -> Result<()> {
        let n = self.ed.colors.len();
        let min_w = draw::bar_min_width(n, 1.0) as u32;
        let size = PhysicalSize::new(
            self.ed.base.width().max(min_w),
            self.ed.base.height() + BAR_H as u32,
        );
        let attrs = WindowAttributes::default()
            .with_title(TITLE)
            .with_surface_size(size)
            .with_min_surface_size(PhysicalSize::new(min_w, BAR_H as u32 * 2))
            .with_resizable(true);
        let window: Arc<dyn Window> = Arc::from(el.create_window(attrs)?);
        // The bar is drawn at the window scale: grow by its extra height so the image stays 1:1.
        let scale = window.scale_factor();
        if scale > 1.0 {
            let bar = (BAR_H as f64 * scale).ceil() as u32;
            let _ = window.request_surface_size(
                PhysicalSize::new(
                    self.ed
                        .base
                        .width()
                        .max(draw::bar_min_width(n, scale as f32) as u32),
                    self.ed.base.height() + bar,
                )
                .into(),
            );
        }
        let ctx = softbuffer::Context::new(window.clone()).map_err(|e| anyhow!("{e}"))?;
        let surface = softbuffer::Surface::new(&ctx, window.clone()).map_err(|e| anyhow!("{e}"))?;
        window.focus_window();
        self.win = Some(Win {
            window,
            surface,
            _ctx: ctx,
        });
        self.resized();
        Ok(())
    }

    fn resized(&mut self) {
        if let Some(w) = &self.win {
            let s = w.window.surface_size();
            self.ed.resize(
                s.width as f32,
                s.height as f32,
                w.window.scale_factor() as f32,
            );
            w.window.request_redraw();
        }
    }

    fn paint(&mut self) -> Result<()> {
        let Some(w) = &mut self.win else {
            return Ok(());
        };
        let frame = self.view.frame(&self.ed);
        let (fw, fh) = frame.dimensions();
        let (Some(nw), Some(nh)) = (NonZeroU32::new(fw), NonZeroU32::new(fh)) else {
            return Ok(());
        };
        w.surface.resize(nw, nh).map_err(|e| anyhow!("{e}"))?;
        let mut buf = w.surface.buffer_mut().map_err(|e| anyhow!("{e}"))?;
        to_xrgb(&frame, &mut buf);
        buf.present().map_err(|e| anyhow!("{e}"))?;
        Ok(())
    }

    fn redraw(&self) {
        if let Some(w) = &self.win {
            w.window.request_redraw();
        }
    }
}

impl ApplicationHandler for App {
    fn can_create_surfaces(&mut self, el: &dyn ActiveEventLoop) {
        if self.win.is_none()
            && let Err(e) = self.open(el)
        {
            self.err = Some(e);
            el.exit();
        }
    }

    fn window_event(&mut self, el: &dyn ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::RedrawRequested => {
                if let Err(e) = self.paint() {
                    self.err = Some(e);
                    el.exit();
                }
            }
            WindowEvent::SurfaceResized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                self.resized()
            }
            WindowEvent::CloseRequested => {
                self.done = Some(Action::Cancel);
                el.exit();
            }
            WindowEvent::ModifiersChanged(m) => self.mods = m.state(),
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                if let Some(k) = key_in(&event.logical_key) {
                    let (ctrl, shift) = (self.mods.control_key(), self.mods.shift_key());
                    if let Some(a) = self.ed.key(&k, ctrl, shift) {
                        self.done = Some(a);
                        el.exit();
                    }
                    self.redraw();
                }
            }
            WindowEvent::PointerMoved { position, .. } => {
                if self.ed.motion(position.x as f32, position.y as f32) {
                    self.redraw();
                }
            }
            WindowEvent::PointerButton {
                state,
                button,
                position,
                ..
            } if button.clone().mouse_button() == Some(MouseButton::Left) => {
                let (x, y) = (position.x as f32, position.y as f32);
                if state == ElementState::Pressed {
                    if let Some(a) = self.ed.press(x, y) {
                        self.done = Some(a);
                        el.exit();
                    }
                } else {
                    self.ed.release(x, y);
                }
                self.redraw();
            }
            _ => {}
        }
    }
}

/// Show the editor until an action; the action and the final editor state.
pub fn run(o: &Opts) -> Result<(Action, Editor)> {
    let base = image::open(&o.input)
        .with_context(|| format!("read {}", o.input))?
        .to_rgba8();
    let mut el = std::panic::catch_unwind(EventLoop::new)
        .map_err(|_| anyhow!("no display (winit could not start; libxkbcommon-x11 missing?)"))?
        .context("event loop")?;
    let mut app = App {
        ed: Editor::new(base, o),
        view: View::default(),
        win: None,
        mods: ModifiersState::empty(),
        done: None,
        err: None,
    };
    el.run_app_on_demand(&mut app).context("event loop")?;
    if let Some(e) = app.err {
        return Err(e);
    }
    let a = app.done.unwrap_or(Action::Cancel);
    Ok((a, app.ed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_map() {
        assert_eq!(key_in(&WKey::Named(NamedKey::Enter)), Some(KeyIn::Enter));
        assert_eq!(key_in(&WKey::Named(NamedKey::Escape)), Some(KeyIn::Esc));
        assert_eq!(key_in(&WKey::Character("Z".into())), Some(KeyIn::Char('z')));
        assert_eq!(key_in(&WKey::Named(NamedKey::Shift)), None);
    }
}
