//! Built-in editor window under winit: a second, decorated, resizable `Window` with its own
//! `VelloCpuWindowRenderer`, IME enabled (cursor area from `Shell::ime_rect`). `winit.rs` routes
//! its events by `WindowId`: input and `Resized` to
//! [`Handler::toplevel_event`](super::Handler::toplevel_event), the close request as
//! `ToplevelClosed` to [`Handler::event`](super::Handler::event).
//! Only specs with a minimum size ([`is_builtin`]) map a window; `min == (0, 0)` is the external
//! `$EDITOR` path ([`super::toplevel`]). Owner: E3.2 (docs/plans/palette-editor-plan.md).

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use anyrender::WindowRenderer;
use anyrender_vello_cpu::VelloCpuWindowRenderer;
use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event_loop::ActiveEventLoop;
use winit::window::{
    ImeCapabilities, ImeEnableRequest, ImeRequest, ImeRequestData, Window, WindowAttributes,
    WindowId,
};

use super::{Handler, ImeRect, ShellEvent, Surface, Toplevel};

/// A spec for the built-in editor window (a minimum size); `(0, 0)` = external editor.
pub fn is_builtin(spec: &Toplevel) -> bool {
    spec.min != (0, 0)
}

/// Window attributes for the editor (pure; tests check them).
pub fn attributes(spec: &Toplevel) -> WindowAttributes {
    let (w, h) = (spec.width.max(spec.min.0), spec.height.max(spec.min.1));
    platform(WindowAttributes::default())
        .with_title(spec.title.clone())
        .with_surface_size(LogicalSize::new(w, h))
        .with_min_surface_size(LogicalSize::new(spec.min.0, spec.min.1))
        .with_resizable(true)
        .with_decorations(true)
        .with_visible(true)
}

/// The Wayland `app_id`, which window rules and the launcher's icon go by.
#[cfg(target_os = "linux")]
fn platform(a: WindowAttributes) -> WindowAttributes {
    use winit::platform::wayland::WindowAttributesWayland;
    a.with_platform_attributes(Box::new(
        WindowAttributesWayland::default().with_name(super::app_id(), ""),
    ))
}

#[cfg(not(target_os = "linux"))]
fn platform(a: WindowAttributes) -> WindowAttributes {
    a
}

/// Logical size of a physical surface size at `scale`.
pub fn logical(width: u32, height: u32, scale: f64) -> (u32, u32) {
    (
        (width as f64 / scale).round() as u32,
        (height as f64 / scale).round() as u32,
    )
}

/// Make the document's viewport `w` x `h` px at `scale`; `true` if it changed (the
/// `buffers::set_viewport` twin, which is Linux-only).
pub fn set_viewport(doc: &mut blitz_dom::BaseDocument, w: u32, h: u32, scale: f64) -> bool {
    let vp = doc.viewport();
    if vp.window_size == (w, h) && (vp.hidpi_scale as f64 - scale).abs() < 1e-6 {
        return false;
    }
    let mut next = vp.clone();
    next.window_size = (w, h);
    next.hidpi_scale = scale as f32;
    doc.set_viewport(next);
    true
}

/// The open editor window.
pub(super) struct TopWin {
    pub(super) window: Arc<dyn Window>,
    pub(super) id: WindowId,
    renderer: VelloCpuWindowRenderer,
}

impl TopWin {
    /// Create, show and focus the window; returns it with its first `Resized`.
    pub(super) fn create(
        el: &dyn ActiveEventLoop,
        spec: &Toplevel,
    ) -> Result<(TopWin, ShellEvent)> {
        let window: Arc<dyn Window> = Arc::from(el.create_window(attributes(spec))?);
        let mut renderer = VelloCpuWindowRenderer::new();
        let size = window.surface_size();
        renderer.resume(Arc::new(window.clone()), size.width, size.height, || {});
        renderer.complete_resume();
        if let Some(req) = ImeEnableRequest::new(
            ImeCapabilities::new().with_cursor_area(),
            ImeRequestData::default().with_cursor_area(
                LogicalPosition::new(0, 0).into(),
                LogicalSize::new(1, 20).into(),
            ),
        ) {
            let _ = window.request_ime_update(ImeRequest::Enable(req));
        }
        window.focus_window();
        window.request_redraw();
        let scale = window.scale_factor();
        let (width, height) = logical(size.width, size.height, scale);
        let id = window.id();
        Ok((
            TopWin {
                window,
                id,
                renderer,
            },
            ShellEvent::Resized {
                width,
                height,
                scale,
            },
        ))
    }

    /// The surface changed size: resize the renderer; the `Resized` for the handler.
    pub(super) fn resized(&mut self, width: u32, height: u32) -> ShellEvent {
        self.renderer.set_size(width, height);
        self.window.request_redraw();
        let scale = self.window.scale_factor();
        let (w, h) = logical(width, height, scale);
        ShellEvent::Resized {
            width: w,
            height: h,
            scale,
        }
    }

    pub(super) fn scale(&self) -> f64 {
        self.window.scale_factor()
    }

    /// Move the IME candidate window to `r` (logical px).
    pub(super) fn ime_rect(&self, r: ImeRect) {
        let _ = self.window.request_ime_update(ImeRequest::Update(
            ImeRequestData::default().with_cursor_area(
                LogicalPosition::new(r.x, r.y).into(),
                LogicalSize::new(r.w.max(1), r.h.max(1)).into(),
            ),
        ));
    }

    /// Paint the editor document over the whole window; the paint time.
    pub(super) fn paint(&mut self, handler: &mut dyn Handler) -> Option<Duration> {
        let t0 = Instant::now();
        let size = self.window.surface_size();
        let scale = self.window.scale_factor() * handler.zoom(Surface::Toplevel);
        let doc = handler.document(Surface::Toplevel)?;
        if set_viewport(doc, size.width, size.height, scale) {
            doc.resolve(0.0);
        }
        self.renderer.render(|scene| {
            blitz_paint::paint_scene(scene, doc, scale, size.width, size.height, 0, 0)
        });
        Some(t0.elapsed())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toplevel_winit_builtin_and_attributes() {
        let spec = Toplevel {
            title: "kaihuman-braindump".into(),
            width: 760,
            height: 520,
            min: super::super::TOPLEVEL_MIN,
        };
        assert!(is_builtin(&spec));
        assert!(!is_builtin(&Toplevel {
            min: (0, 0),
            ..spec.clone()
        }));
        let a = attributes(&spec);
        assert_eq!(a.title, "kaihuman-braindump");
        assert_eq!(
            a.surface_size,
            Some(LogicalSize::new(760u32, 520u32).into())
        );
        assert_eq!(
            a.min_surface_size,
            Some(LogicalSize::new(320u32, 200u32).into())
        );
        assert!(a.resizable && a.decorations && a.visible);
        // A spec smaller than its minimum opens at the minimum.
        let small = attributes(&Toplevel {
            width: 100,
            height: 100,
            ..spec
        });
        assert_eq!(
            small.surface_size,
            Some(LogicalSize::new(320u32, 200u32).into())
        );
        assert_eq!(logical(1520, 1040, 2.0), (760, 520));
        assert_eq!(logical(950, 650, 1.25), (760, 520));
    }
}
