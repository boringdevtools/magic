//! Layer shell (wlr-layer-shell through SCTK): the palette as an overlay on the focused output.
//!
//! Surface: `Layer::Overlay`, namespace `magic-palette`, anchored to all edges, exclusive zone
//! -1, exclusive keyboard (kaihuman `layer.rs`: on-demand never got keys on Hyprland #2264).
//! Created on show, destroyed on hide (with its shm pool, so a hidden daemon holds no buffers).
//! Paint: backdrop dim filled by the shell once per buffer, the panel document composited at
//! [`buffers::panel_rect`], damage = the panel rect after the first frame; two buffers alternate.
//! Scale: `wp_fractional_scale_v1` + `wp_viewporter` when offered, else integer
//! `wl_surface.preferred_buffer_scale` / output scale.
//! Input: `layer_input.rs`; the built-in editor window: `toplevel_layer.rs`.
//! Owner: T1.5 (docs/plans/palette-3-plan.md), E3.1 (docs/plans/palette-editor-plan.md).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, FrameCallbackData},
    delegate_registry,
    dispatch2::Dispatch2,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{
            EventLoop, LoopHandle,
            ping::{Ping, make_ping},
        },
        calloop_wayland_source::WaylandSource,
        client::{
            Connection, Proxy, QueueHandle,
            globals::registry_queue_init,
            protocol::{wl_output, wl_shm, wl_surface},
        },
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    shell::{
        WaylandSurface,
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell as WlrLayerShell, LayerShellHandler,
            LayerSurface, LayerSurfaceConfigure,
        },
        xdg::XdgShell,
    },
    shm::{
        Shm, ShmHandler,
        slot::{Buffer, SlotPool},
    },
};
use wayland_protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
    wp_fractional_scale_v1::{self, WpFractionalScaleV1},
};
use wayland_protocols::wp::viewporter::client::{
    wp_viewport::WpViewport, wp_viewporter::WpViewporter,
};

use super::buffers::{self, DIM, Painter, Rect};
use super::layer_input::Input;
use super::toplevel_layer::Top;
use super::{Flow, Handler, ImeRect, NAMESPACE, Shell, ShellEvent, Surface, Toplevel, Wake};

/// Timings the smoke / perf tests read (shared with the caller through [`LayerShell::stats`]).
#[derive(Debug, Default, Clone)]
pub struct Stats {
    /// `show()` → first frame callback (frame presented), per show.
    pub show_to_frame: Vec<Duration>,
    /// `show()` → first buffer committed (configure round trip + paint), per show.
    pub show_to_commit: Vec<Duration>,
    /// Frames committed since start.
    pub frames: u64,
    /// Last paint (resolve + paint + composite) duration.
    pub last_paint: Duration,
    /// Editor toplevel: `open_toplevel` → first frame callback, per open.
    pub top_open_to_frame: Vec<Duration>,
    /// Editor toplevel frames committed since start.
    pub top_frames: u64,
    /// Last editor toplevel paint duration.
    pub top_last_paint: Duration,
    /// Editor toplevel: key or text event dispatched → the buffer showing it committed.
    pub top_key_to_paint: Vec<Duration>,
    /// Palette: key / text / scroll event received → the buffer showing it committed.
    pub key_to_paint: Vec<Duration>,
    /// Palette: every paint (resolve + paint + composite) duration.
    pub paints: Vec<Duration>,
}

/// Long-running daemon: keep the newest samples only.
fn push_capped(v: &mut Vec<Duration>, d: Duration) {
    if v.len() >= 4096 {
        v.drain(..2048);
    }
    v.push(d);
}

/// User data for the protocol objects SCTK does not wrap (dispatched via `Dispatch2`).
pub struct Ud;

struct PingWake(Ping);

impl Wake for PingWake {
    fn wake(&self) {
        self.0.ping();
    }
}

/// One shm buffer with what it already holds.
pub(super) struct Slot {
    buffer: Buffer,
    /// Backdrop already filled, for this (scaled panel rect, scale).
    dimmed: Option<(Rect, f64)>,
}

/// A slot needs the full backdrop fill unless it was filled for the same panel and scale.
fn needs_full_fill(dimmed: Option<(Rect, f64)>, panel: Rect, scale: f64) -> bool {
    dimmed != Some((panel, scale))
}

/// The mapped palette surface (exists only while shown).
pub(super) struct Surf {
    pub(super) layer: LayerSurface,
    fractional: Option<WpFractionalScaleV1>,
    viewport: Option<WpViewport>,
    pool: SlotPool,
    slots: Vec<Slot>,
    /// Logical size from configure (0 = not configured yet).
    pub(super) size: (u32, u32),
    int_scale: i32,
    frac_scale: Option<f64>,
    frame_pending: bool,
    shown_at: Option<Instant>,
    /// A buffer was committed since `show()`.
    committed: bool,
}

impl Surf {
    pub(super) fn scale(&self) -> f64 {
        self.frac_scale.unwrap_or(self.int_scale as f64)
    }

    /// Panel rect in logical surface coordinates.
    pub(super) fn panel(&self) -> Rect {
        buffers::panel_rect(self.size.0, self.size.1)
    }
}

pub struct State {
    pub(super) registry: RegistryState,
    pub(super) output: OutputState,
    pub(super) compositor: CompositorState,
    pub(super) wlr: WlrLayerShell,
    pub(super) shm: Shm,
    /// `xdg_wm_base` for the editor toplevel (`None`: no built-in editor window).
    pub(super) xdg: Option<XdgShell>,
    fractional: Option<WpFractionalScaleManagerV1>,
    viewporter: Option<WpViewporter>,
    pub(super) input: Input,
    pub(super) surf: Option<Surf>,
    /// shm pool and buffers of the last hidden surface, reused by the next show (no new
    /// memfd, backdrop already filled).
    spare: Option<(SlotPool, Vec<Slot>)>,
    /// The built-in editor window (`toplevel_layer.rs`).
    pub(super) top: Option<Top>,
    /// Events for the handler, drained after each dispatch.
    pub(super) pending: Vec<ShellEvent>,
    /// Events of the editor toplevel, for `Handler::toplevel_event`.
    pub(super) top_pending: Vec<ShellEvent>,
    pub(super) needs_paint: bool,
    pub(super) handle: LoopHandle<'static, State>,
    pub(super) stats: Arc<Mutex<Stats>>,
}

/// The layer shell. Create with [`LayerShell::connect`], then [`Shell::run`].
pub struct LayerShell {
    conn: Connection,
    event_loop: EventLoop<'static, State>,
    state: State,
    ping: Ping,
    painter: Painter,
    top_painter: Painter,
}

impl LayerShell {
    /// Connect to `$WAYLAND_DISPLAY`; fails when the compositor has no `zwlr_layer_shell_v1`.
    pub fn connect() -> Result<Self> {
        let conn = Connection::connect_to_env().context("connect to the Wayland display")?;
        Self::with_connection(conn).inspect(|_| super::clip_watch::spawn())
    }

    /// [`LayerShell::connect`] without the clipboard history's watcher: for a process of its own
    /// beside the daemon, which records already.
    pub fn connect_plain() -> Result<Self> {
        Self::with_connection(
            Connection::connect_to_env().context("connect to the Wayland display")?,
        )
    }

    /// Connect to the compositor socket at `path` (tests: a private headless sway).
    pub fn connect_socket(path: &std::path::Path) -> Result<Self> {
        let stream = std::os::unix::net::UnixStream::connect(path)
            .with_context(|| format!("connect to {}", path.display()))?;
        Self::with_connection(Connection::from_socket(stream)?)
    }

    fn with_connection(conn: Connection) -> Result<Self> {
        let (globals, queue) = registry_queue_init::<State>(&conn).context("Wayland registry")?;
        let qh = queue.handle();
        let event_loop: EventLoop<'static, State> = EventLoop::try_new()?;
        let handle = event_loop.handle();
        WaylandSource::new(conn.clone(), queue)
            .insert(handle.clone())
            .map_err(|e| anyhow!("insert the Wayland source: {e}"))?;
        let (ping, ping_src) = make_ping()?;
        handle
            .insert_source(ping_src, |_, _, st: &mut State| {
                st.pending.push(ShellEvent::Wake)
            })
            .map_err(|e| anyhow!("insert the wake source: {e}"))?;

        let compositor = CompositorState::bind(&globals, &qh).context("wl_compositor")?;
        let wlr = WlrLayerShell::bind(&globals, &qh).context(
            "this compositor has no zwlr_layer_shell_v1 (use MAGIC_PALETTE_SHELL=winit)",
        )?;
        let shm = Shm::bind(&globals, &qh).context("wl_shm")?;
        let xdg = XdgShell::bind(&globals, &qh).ok();
        let fractional = globals.bind(&qh, 1..=1, Ud).ok();
        let viewporter = globals.bind(&qh, 1..=1, Ud).ok();
        let input = Input::new(&globals, &qh);
        let state = State {
            registry: RegistryState::new(&globals),
            output: OutputState::new(&globals, &qh),
            compositor,
            wlr,
            shm,
            xdg,
            fractional,
            viewporter,
            input,
            surf: None,
            spare: None,
            top: None,
            pending: Vec::new(),
            top_pending: Vec::new(),
            needs_paint: false,
            handle,
            stats: Arc::default(),
        };
        Ok(LayerShell {
            conn,
            event_loop,
            state,
            ping,
            painter: Painter::default(),
            top_painter: Painter::default(),
        })
    }

    /// Shared timing record (read it from another thread while `run` is going).
    pub fn stats(&self) -> Arc<Mutex<Stats>> {
        self.state.stats.clone()
    }

    fn qh(&self) -> QueueHandle<State> {
        self.state.input.qh.clone()
    }

    /// Paint the palette if a frame is wanted and the compositor is ready for one.
    fn paint(&mut self, handler: &mut dyn Handler) -> Result<()> {
        let st = &mut self.state;
        let Some(surf) = st.surf.as_mut() else {
            return Ok(());
        };
        if !st.needs_paint || surf.frame_pending || surf.size.0 == 0 {
            return Ok(());
        }
        let t0 = Instant::now();
        let scale = surf.scale();
        let (bw, bh) = buffers::buffer_size(surf.size.0, surf.size.1, scale);
        let stride = bw as i32 * 4;
        let panel = surf.panel().scaled(scale);

        // Find a slot of the right size the compositor released; else make one (max 2).
        surf.slots
            .retain(|s| s.buffer.height() == bh as i32 && s.buffer.stride() == stride);
        let idx = match surf
            .slots
            .iter()
            .position(|s| surf.pool.canvas(&s.buffer).is_some())
        {
            Some(i) => i,
            None if surf.slots.len() < 2 => {
                let (buffer, _) = surf
                    .pool
                    .create_buffer(bw as i32, bh as i32, stride, wl_shm::Format::Argb8888)
                    .context("shm buffer")?;
                surf.slots.push(Slot {
                    buffer,
                    dimmed: None,
                });
                surf.slots.len() - 1
            }
            // Both busy: the release event repaints (needs_paint stays set).
            None => return Ok(()),
        };
        let slot = &mut surf.slots[idx];
        let canvas = surf.pool.canvas(&slot.buffer).expect("slot is free");
        let full = needs_full_fill(slot.dimmed, panel, scale);
        if full {
            buffers::fill(
                canvas,
                stride as usize,
                Rect {
                    x: 0,
                    y: 0,
                    w: bw,
                    h: bh,
                },
                DIM,
            );
            slot.dimmed = Some((panel, scale));
        }
        if let Some(doc) = handler.document(Surface::Palette) {
            if buffers::set_viewport(doc, panel.w, panel.h, scale) {
                doc.resolve(0.0);
            }
            let (rgba, _) = self.painter.paint_kept(doc, panel.w, panel.h, scale);
            buffers::composite(canvas, stride as usize, panel, rgba, DIM);
        } else {
            buffers::fill(canvas, stride as usize, panel, DIM);
        }

        let wl = surf.layer.wl_surface();
        slot.buffer.attach_to(wl).context("attach buffer")?;
        // A new surface (show reusing a dimmed spare buffer) gets full damage once.
        if full || !surf.committed {
            wl.damage_buffer(0, 0, bw as i32, bh as i32);
        } else {
            wl.damage_buffer(
                panel.x as i32,
                panel.y as i32,
                panel.w as i32,
                panel.h as i32,
            );
        }
        wl.frame(&st.input.qh, FrameCallbackData(wl.clone()));
        surf.layer.commit();
        surf.frame_pending = true;
        st.needs_paint = false;
        let first = !surf.committed;
        surf.committed = true;
        if let Ok(mut s) = st.stats.lock() {
            if first && let Some(at) = surf.shown_at {
                push_capped(&mut s.show_to_commit, at.elapsed());
            }
            s.frames += 1;
            s.last_paint = t0.elapsed();
            let d = s.last_paint;
            push_capped(&mut s.paints, d);
        }
        Ok(())
    }
}

impl Shell for LayerShell {
    fn show(&mut self) -> Result<()> {
        if self.state.surf.is_some() {
            return Ok(());
        }
        let qh = self.qh();
        let st = &mut self.state;
        let wl = st.compositor.create_surface(&qh);
        let (fractional, viewport) = st.scalers(&wl, &qh);
        let layer = st
            .wlr
            .create_layer_surface(&qh, wl, Layer::Overlay, Some(NAMESPACE), None);
        layer.set_anchor(Anchor::all());
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
        layer.set_size(0, 0);
        layer.commit();
        let (pool, slots) = match st.spare.take() {
            Some((pool, slots)) => (pool, slots),
            None => (
                SlotPool::new(4096, &st.shm).context("shm pool")?,
                Vec::new(),
            ),
        };
        st.surf = Some(Surf {
            layer,
            fractional,
            viewport,
            pool,
            slots,
            size: (0, 0),
            int_scale: 1,
            frac_scale: None,
            frame_pending: false,
            shown_at: Some(Instant::now()),
            committed: false,
        });
        st.needs_paint = true;
        self.conn.flush().ok();
        Ok(())
    }

    fn hide(&mut self) {
        self.state.teardown();
        self.conn.flush().ok();
    }

    fn visible(&self) -> bool {
        self.state.surf.is_some()
    }

    fn redraw(&mut self, surface: Surface) {
        match surface {
            Surface::Palette if self.state.surf.is_some() => self.state.needs_paint = true,
            Surface::Toplevel => {
                if let Some(t) = self.state.top.as_mut() {
                    t.needs_paint = true;
                }
            }
            Surface::Palette => {}
        }
    }

    fn waker(&self) -> Arc<dyn Wake> {
        Arc::new(PingWake(self.ping.clone()))
    }

    fn open_toplevel(&mut self, spec: &Toplevel) -> Result<()> {
        let res = self.state.open_top(spec);
        self.conn.flush().ok();
        res
    }

    fn close_toplevel(&mut self) {
        self.state.close_top();
        self.conn.flush().ok();
    }

    fn set_toplevel_title(&mut self, title: &str) {
        if let Some(t) = &self.state.top {
            t.window.set_title(title.to_string());
            t.window.commit();
            self.conn.flush().ok();
        }
    }

    fn ime_rect(&mut self, rect: ImeRect) {
        self.state.set_ime_rect(rect);
        self.conn.flush().ok();
    }

    fn set_input_masked(&mut self, masked: bool) {
        self.state.set_masked(masked);
        self.conn.flush().ok();
    }

    fn run(&mut self, handler: &mut dyn Handler) -> Result<()> {
        let mut key_at: Option<Instant> = None;
        let mut pal_key_at: Option<Instant> = None;
        loop {
            // Pending work from the last round (e.g. a paint waiting for a free buffer) must
            // not block: poll, else sleep until an fd fires.
            let timeout = if self.state.pending.is_empty() && self.state.top_pending.is_empty() {
                None
            } else {
                Some(Duration::ZERO)
            };
            self.event_loop
                .dispatch(timeout, &mut self.state)
                .context("Wayland event loop")?;
            let events = std::mem::take(&mut self.state.pending);
            if pal_key_at.is_none()
                && events.iter().any(|e| {
                    matches!(
                        e,
                        ShellEvent::Key(_) | ShellEvent::Text(_) | ShellEvent::Scroll(_)
                    )
                })
            {
                pal_key_at = Some(Instant::now());
            }
            let pal_before = self.state.stats.lock().map_or(0, |s| s.frames);
            for ev in events {
                if handler.event(self, ev) == Flow::Exit {
                    self.hide();
                    self.close_toplevel();
                    return Ok(());
                }
            }
            // Events that draw nothing (modifiers, ignored keys) end the measurement.
            if !self.state.needs_paint {
                pal_key_at = None;
            }
            let events = std::mem::take(&mut self.state.top_pending);
            if key_at.is_none()
                && events
                    .iter()
                    .any(|e| matches!(e, ShellEvent::Key(_) | ShellEvent::Text(_)))
            {
                key_at = Some(Instant::now());
            }
            for ev in events {
                if handler.toplevel_event(self, ev) == Flow::Exit {
                    self.hide();
                    self.close_toplevel();
                    return Ok(());
                }
            }
            // A transient shm / attach failure must not end the daemon: retry next round.
            if let Err(e) = self.paint(handler) {
                eprintln!("magic-palette: paint: {e:#}");
            }
            if let Some(t) = pal_key_at
                && let Ok(mut s) = self.state.stats.lock()
                && s.frames > pal_before
            {
                push_capped(&mut s.key_to_paint, t.elapsed());
                pal_key_at = None;
            }
            let before = self.state.stats.lock().map_or(0, |s| s.top_frames);
            if let Err(e) = self.state.paint_top(&mut self.top_painter, handler) {
                eprintln!("magic-palette: paint editor: {e:#}");
            }
            if let Some(t) = key_at
                && let Ok(mut s) = self.state.stats.lock()
                && s.top_frames > before
            {
                s.top_key_to_paint.push(t.elapsed());
                key_at = None;
            }
            self.conn.flush().ok();
        }
    }
}

impl State {
    /// Fractional scale + viewport for a new surface (fractional only with a viewport to size
    /// the buffer; else integer scale).
    pub(super) fn scalers(
        &self,
        wl: &wl_surface::WlSurface,
        qh: &QueueHandle<State>,
    ) -> (Option<WpFractionalScaleV1>, Option<WpViewport>) {
        let fractional = match (&self.fractional, &self.viewporter) {
            (Some(m), Some(_)) => Some(m.get_fractional_scale(wl, qh, Ud)),
            _ => None,
        };
        let viewport = match (&fractional, &self.viewporter) {
            (Some(_), Some(v)) => Some(v.get_viewport(wl, qh, Ud)),
            _ => None,
        };
        (fractional, viewport)
    }

    /// Destroy the palette surface and everything tied to it.
    fn teardown(&mut self) {
        if let Some(surf) = self.surf.take() {
            self.input
                .surface_gone(surf.layer.wl_surface(), Surface::Palette);
            if let Some(f) = surf.fractional {
                f.destroy();
            }
            if let Some(v) = surf.viewport {
                v.destroy();
            }
            drop(surf.layer);
            // Keep the pool and one buffer the compositor released (backdrop already dimmed)
            // for the next show: idle cost one full-output buffer (8 MB at 1080p).
            let mut pool = surf.pool;
            let slots: Vec<Slot> = surf
                .slots
                .into_iter()
                .filter(|sl| pool.canvas(&sl.buffer).is_some())
                .take(1)
                .collect();
            self.spare = Some((pool, slots));
        }
        self.needs_paint = false;
    }

    fn set_size(&mut self) {
        // Scale can arrive before the first configure: wait for a size.
        let Some(surf) = self.surf.as_ref().filter(|s| s.size.0 > 0) else {
            return;
        };
        if let Some(v) = &surf.viewport {
            v.set_destination(surf.size.0 as i32, surf.size.1 as i32);
        }
        if surf.frac_scale.is_none() {
            surf.layer.wl_surface().set_buffer_scale(surf.int_scale);
        }
        let p = surf.panel();
        self.pending.push(ShellEvent::Resized {
            width: p.w,
            height: p.h,
            scale: surf.scale(),
        });
        self.needs_paint = true;
    }
}

impl CompositorHandler for State {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        factor: i32,
    ) {
        if self.top.as_ref().is_some_and(|t| t.surface() == surface) {
            self.top_scale(Some(factor), None);
            return;
        }
        let Some(surf) = self.surf.as_mut() else {
            return;
        };
        if surf.layer.wl_surface() != surface || surf.int_scale == factor {
            return;
        }
        surf.int_scale = factor.max(1);
        if surf.frac_scale.is_none() {
            self.set_size();
        }
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }

    fn frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        _: u32,
    ) {
        if self.top.as_ref().is_some_and(|t| t.surface() == surface) {
            self.top_frame();
            return;
        }
        let Some(surf) = self.surf.as_mut() else {
            return;
        };
        if surf.layer.wl_surface() != surface {
            return;
        }
        surf.frame_pending = false;
        if let Some(t) = surf.shown_at.take()
            && let Ok(mut s) = self.stats.lock()
        {
            s.show_to_frame.push(t.elapsed());
        }
    }

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl LayerShellHandler for State {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        // The compositor dropped the surface (output gone): treat as hidden.
        if self.surf.as_ref().is_some_and(|s| &s.layer == layer) {
            self.teardown();
            self.pending.push(ShellEvent::Outside);
        }
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        cfg: LayerSurfaceConfigure,
        _: u32,
    ) {
        let Some(surf) = self.surf.as_mut() else {
            return;
        };
        if &surf.layer != layer {
            return;
        }
        let size = (cfg.new_size.0.max(1), cfg.new_size.1.max(1));
        if size != surf.size {
            surf.size = size;
            // Slots of another size are dropped by `paint` (spare ones of a hidden surface
            // with the same size are kept).
            self.set_size();
        }
        self.needs_paint = true;
    }
}

impl OutputHandler for State {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl ShmHandler for State {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for State {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, smithay_client_toolkit::seat::SeatState];
}

impl Dispatch2<WpFractionalScaleManagerV1, State> for Ud {
    fn event(
        &self,
        _: &mut State,
        _: &WpFractionalScaleManagerV1,
        _: <WpFractionalScaleManagerV1 as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
    }
}

impl Dispatch2<WpFractionalScaleV1, State> for Ud {
    fn event(
        &self,
        st: &mut State,
        proxy: &WpFractionalScaleV1,
        ev: wp_fractional_scale_v1::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        let wp_fractional_scale_v1::Event::PreferredScale { scale } = ev else {
            return;
        };
        if st.top.as_ref().is_some_and(|t| t.is_fractional(proxy)) {
            st.top_scale(None, Some(scale as f64 / 120.0));
            return;
        }
        let Some(surf) = st.surf.as_mut() else {
            return;
        };
        if surf.fractional.as_ref() != Some(proxy) {
            return;
        }
        let s = scale as f64 / 120.0;
        if surf.frac_scale != Some(s) {
            surf.frac_scale = Some(s);
            st.set_size();
        }
    }
}

impl Dispatch2<WpViewporter, State> for Ud {
    fn event(
        &self,
        _: &mut State,
        _: &WpViewporter,
        _: <WpViewporter as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
    }
}

impl Dispatch2<WpViewport, State> for Ud {
    fn event(
        &self,
        _: &mut State,
        _: &WpViewport,
        _: <WpViewport as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
    }
}

delegate_registry!(State);
smithay_client_toolkit::delegate_dispatch2!(State);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_fill_when_panel_or_scale_differ() {
        let r = |w| Rect {
            x: 1,
            y: 2,
            w,
            h: 3,
        };
        assert!(needs_full_fill(None, r(10), 2.0));
        assert!(!needs_full_fill(Some((r(10), 2.0)), r(10), 2.0));
        assert!(needs_full_fill(Some((r(10), 2.0)), r(12), 2.0));
        assert!(needs_full_fill(Some((r(10), 2.0)), r(10), 1.5));
    }
}
