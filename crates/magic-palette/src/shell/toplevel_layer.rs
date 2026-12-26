//! Built-in editor window on layer-shell compositors: SCTK `xdg_toplevel` (app id
//! `magic-palette`, title from the spec), its own shm pool (two buffers), scale
//! (`wp_fractional_scale` + viewporter like the palette, else integer buffer scale), and the
//! close request. Input focus per surface lives in `layer_input.rs`; events of this window go
//! to [`Handler::toplevel_event`](super::Handler::toplevel_event), `ToplevelClosed` to
//! [`Handler::event`](super::Handler::event). No decorations drawn: the window asks for server
//! side ones (`xdg-decoration`), the compositor decides.
//! Only specs with a minimum size ([`is_builtin`]) map a window; `min == (0, 0)` is the external
//! `$EDITOR` path ([`super::toplevel`]). Owner: E3.1 (docs/plans/palette-editor-plan.md).

use std::time::Instant;

use anyhow::{Context, Result, anyhow};
use smithay_client_toolkit::{
    compositor::FrameCallbackData,
    reexports::client::{
        Connection, QueueHandle,
        protocol::{wl_shm, wl_surface::WlSurface},
    },
    shell::{
        WaylandSurface,
        xdg::window::{Window, WindowConfigure, WindowDecorations, WindowHandler},
    },
    shm::slot::{Buffer, SlotPool},
};
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::WpFractionalScaleV1;
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;

use super::buffers::{self, Painter, Rect};
use super::layer::State;
use super::toplevel_winit::is_builtin;
use super::{Handler, ShellEvent, Surface, Toplevel};

/// Opaque colour under the document's transparent pixels (premultiplied ARGB8888).
const UNDER: u32 = 0xff00_0000;

/// The mapped editor window (exists between `open_toplevel` and `close_toplevel`).
pub(super) struct Top {
    pub(super) window: Window,
    fractional: Option<WpFractionalScaleV1>,
    viewport: Option<WpViewport>,
    pool: SlotPool,
    buffers: Vec<Buffer>,
    /// Logical size (0 = not configured yet).
    pub(super) size: (u32, u32),
    /// Size asked for by the spec (used while the compositor leaves the size to us).
    want: (u32, u32),
    min: (u32, u32),
    int_scale: i32,
    frac_scale: Option<f64>,
    frame_pending: bool,
    pub(super) needs_paint: bool,
    opened_at: Option<Instant>,
}

impl Top {
    pub(super) fn scale(&self) -> f64 {
        self.frac_scale.unwrap_or(self.int_scale as f64)
    }

    pub(super) fn surface(&self) -> &WlSurface {
        self.window.wl_surface()
    }

    pub(super) fn is_fractional(&self, p: &WpFractionalScaleV1) -> bool {
        self.fractional.as_ref() == Some(p)
    }
}

/// Logical size after a configure: the compositor's suggestion per axis, else the current size,
/// else the spec's; never below `min`.
pub fn configure_size(
    suggested: (Option<u32>, Option<u32>),
    current: (u32, u32),
    want: (u32, u32),
    min: (u32, u32),
) -> (u32, u32) {
    let axis = |s: Option<u32>, cur: u32, want: u32, min: u32| {
        s.filter(|v| *v > 0)
            .unwrap_or(if cur > 0 { cur } else { want })
            .max(min)
            .max(1)
    };
    (
        axis(suggested.0, current.0, want.0, min.0),
        axis(suggested.1, current.1, want.1, min.1),
    )
}

impl State {
    /// Map the editor window (or retitle the open one: one editor window at a time).
    pub(super) fn open_top(&mut self, spec: &Toplevel) -> Result<()> {
        if !is_builtin(spec) {
            return super::toplevel::open(spec);
        }
        if let Some(t) = &self.top {
            t.window.set_title(spec.title.clone());
            t.window.commit();
            return Ok(());
        }
        let qh = self.input.qh.clone();
        let xdg = self
            .xdg
            .as_ref()
            .ok_or_else(|| anyhow!("this compositor has no xdg_wm_base"))?;
        let wl = self.compositor.create_surface(&qh);
        let (fractional, viewport) = self.scalers(&wl, &qh);
        let window = xdg.create_window(wl, WindowDecorations::RequestServer, &qh);
        window.set_title(spec.title.clone());
        window.set_app_id(super::app_id());
        window.set_min_size(Some(spec.min));
        window.commit();
        let want = (spec.width.max(spec.min.0), spec.height.max(spec.min.1));
        let pool = SlotPool::new((want.0 * want.1 * 4) as usize, &self.shm).context("shm pool")?;
        self.top = Some(Top {
            window,
            fractional,
            viewport,
            pool,
            buffers: Vec::new(),
            size: (0, 0),
            want,
            min: spec.min,
            int_scale: 1,
            frac_scale: None,
            frame_pending: false,
            needs_paint: false,
            opened_at: Some(Instant::now()),
        });
        Ok(())
    }

    /// Unmap and destroy the editor window (no event: the app asked for it).
    pub(super) fn close_top(&mut self) {
        if let Some(t) = self.top.take() {
            self.input.surface_gone(t.surface(), Surface::Toplevel);
            if let Some(f) = t.fractional {
                f.destroy();
            }
            if let Some(v) = t.viewport {
                v.destroy();
            }
            drop(t.buffers);
            drop(t.window);
        }
        // Events of the closed window must not reach the next one.
        self.top_pending.clear();
        super::toplevel::close();
    }

    /// Size and scale changed: viewport / buffer scale, then `Resized` to the toplevel handler.
    pub(super) fn top_size(&mut self) {
        let Some(t) = self.top.as_mut().filter(|t| t.size.0 > 0) else {
            return;
        };
        if let Some(v) = &t.viewport {
            v.set_destination(t.size.0 as i32, t.size.1 as i32);
        }
        if t.frac_scale.is_none() {
            t.surface().set_buffer_scale(t.int_scale);
        }
        t.buffers.clear();
        t.needs_paint = true;
        let ev = ShellEvent::Resized {
            width: t.size.0,
            height: t.size.1,
            scale: t.scale(),
        };
        self.top_pending.push(ev);
    }

    pub(super) fn top_scale(&mut self, int: Option<i32>, frac: Option<f64>) {
        let Some(t) = self.top.as_mut() else { return };
        let before = t.scale();
        if let Some(i) = int {
            t.int_scale = i.max(1);
        }
        if frac.is_some() {
            t.frac_scale = frac;
        }
        if (t.scale() - before).abs() > 1e-9 {
            self.top_size();
        }
    }

    /// The toplevel's frame callback arrived.
    pub(super) fn top_frame(&mut self) {
        if let Some(t) = self.top.as_mut() {
            t.frame_pending = false;
            if let Some(at) = t.opened_at.take()
                && let Ok(mut s) = self.stats.lock()
            {
                s.top_open_to_frame.push(at.elapsed());
            }
        }
    }

    /// Paint the editor document if wanted and the compositor is ready (whole window).
    pub(super) fn paint_top(
        &mut self,
        painter: &mut Painter,
        handler: &mut dyn Handler,
    ) -> Result<()> {
        let Some(t) = self.top.as_mut() else {
            return Ok(());
        };
        if !t.needs_paint || t.frame_pending || t.size.0 == 0 {
            return Ok(());
        }
        let zoom = handler.zoom(Surface::Toplevel);
        let Some(doc) = handler.document(Surface::Toplevel) else {
            return Ok(());
        };
        let t0 = Instant::now();
        let scale = t.scale();
        let (bw, bh) = buffers::buffer_size(t.size.0, t.size.1, scale);
        let stride = bw as i32 * 4;
        t.buffers
            .retain(|b| b.height() == bh as i32 && b.stride() == stride);
        let idx = match t.buffers.iter().position(|b| t.pool.canvas(b).is_some()) {
            Some(i) => i,
            None if t.buffers.len() < 2 => {
                let (b, _) = t
                    .pool
                    .create_buffer(bw as i32, bh as i32, stride, wl_shm::Format::Argb8888)
                    .context("shm buffer")?;
                t.buffers.push(b);
                t.buffers.len() - 1
            }
            None => return Ok(()),
        };
        let scale = scale * zoom;
        if buffers::set_viewport(doc, bw, bh, scale) {
            doc.resolve(0.0);
        }
        let rgba = painter.paint(doc, bw, bh, scale);
        let buf = &t.buffers[idx];
        let canvas = t.pool.canvas(buf).expect("buffer is free");
        let all = Rect {
            x: 0,
            y: 0,
            w: bw,
            h: bh,
        };
        buffers::composite(canvas, stride as usize, all, rgba, UNDER);
        let wl = t.window.wl_surface();
        buf.attach_to(wl).context("attach buffer")?;
        wl.damage_buffer(0, 0, bw as i32, bh as i32);
        wl.frame(&self.input.qh, FrameCallbackData(wl.clone()));
        t.window.commit();
        t.frame_pending = true;
        t.needs_paint = false;
        if let Ok(mut s) = self.stats.lock() {
            s.top_frames += 1;
            s.top_last_paint = t0.elapsed();
        }
        Ok(())
    }
}

impl WindowHandler for State {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, window: &Window) {
        if self.top.as_ref().is_some_and(|t| &t.window == window) {
            self.pending.push(ShellEvent::ToplevelClosed);
        }
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        window: &Window,
        cfg: WindowConfigure,
        _: u32,
    ) {
        let Some(t) = self.top.as_mut().filter(|t| &t.window == window) else {
            return;
        };
        let suggested = (
            cfg.new_size.0.map(|n| n.get()),
            cfg.new_size.1.map(|n| n.get()),
        );
        let size = configure_size(suggested, t.size, t.want, t.min);
        t.needs_paint = true;
        if size != t.size {
            t.size = size;
            self.top_size();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toplevel_layer_configure_size() {
        let min = (320, 200);
        type Case = ((Option<u32>, Option<u32>), (u32, u32), (u32, u32));
        let cases: &[Case] = &[
            // First configure, floating: the spec's size.
            ((None, None), (0, 0), (760, 520)),
            // Tiled: the compositor's size.
            ((Some(1904), Some(1064)), (0, 0), (1904, 1064)),
            // Later configure without a size keeps the current one.
            ((None, None), (800, 600), (800, 600)),
            // One axis only.
            ((Some(1000), None), (800, 600), (1000, 600)),
            // Never below the minimum.
            ((Some(100), Some(50)), (800, 600), (320, 200)),
            ((Some(0), Some(0)), (0, 0), (760, 520)),
        ];
        for (sugg, cur, want) in cases {
            assert_eq!(
                configure_size(*sugg, *cur, (760, 520), min),
                *want,
                "{sugg:?} {cur:?}"
            );
        }
        assert_eq!(configure_size((None, None), (0, 0), (0, 0), (0, 0)), (1, 1));
    }
}
