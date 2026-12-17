//! Wayland capture: xdg-desktop-portal ScreenCast (window/monitor picker) -> PipeWire node,
//! frames pulled by `gst-launch-1.0 pipewiresrc` as a JPEG stream. With `--control` the
//! sources are selected on a RemoteDesktop session, so input goes to the same stream.

use super::input::{Event, Inject};
use anyhow::{Context, Result, bail};
use ashpd::desktop::{
    PersistMode, Session,
    remote_desktop::{
        DeviceType, KeyState, NotifyPointerAxisOptions, RemoteDesktop, SelectDevicesOptions,
    },
    screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType, Stream},
};
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::Arc;

/// Keeps the portal session alive while streaming.
pub struct Cast {
    pub node: u32,
    pub fd: OwnedFd,
    pub size: Option<(i32, i32)>,
    /// Set with `control`.
    pub input: Option<Input>,
    /// Read-only session (with `control` it lives in `input`).
    _session: Option<Session<Screencast>>,
    _proxy: Screencast,
    _rt: Arc<tokio::runtime::Runtime>,
}

impl Cast {
    pub fn raw_fd(&self) -> i32 {
        self.fd.as_raw_fd()
    }
}

/// RemoteDesktop input bound to the cast stream.
pub struct Input {
    rd: RemoteDesktop,
    session: Session<RemoteDesktop>,
    node: u32,
    size: (f64, f64),
    rt: Arc<tokio::runtime::Runtime>,
}

fn sources(monitor: bool, window: bool) -> SelectSourcesOptions {
    let mut types = SourceType::empty();
    if monitor {
        types |= SourceType::MONITOR;
    }
    if window {
        types |= SourceType::WINDOW;
    }
    SelectSourcesOptions::default()
        .set_cursor_mode(CursorMode::EMBEDDED)
        .set_sources(types)
        .set_multiple(false)
        .set_persist_mode(PersistMode::DoNot)
}

fn first(streams: &[Stream]) -> Result<Stream, ashpd::Error> {
    streams.first().cloned().ok_or(ashpd::Error::NoResponse)
}

/// Why a portal session failed, for the grim fallback decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// The user (or a dead picker) cancelled the request.
    Cancelled,
    /// No portal, no backend, bus error, anything else.
    Unavailable,
}

pub fn portal_failure(e: &ashpd::Error) -> Failure {
    match e {
        ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled) => Failure::Cancelled,
        _ => Failure::Unavailable,
    }
}

/// Classifies an `open` error through the anyhow chain (no text matching).
pub fn failure_of(e: &anyhow::Error) -> Failure {
    e.downcast_ref::<ashpd::Error>()
        .map_or(Failure::Unavailable, portal_failure)
}

pub fn open(monitor: bool, window: bool, control: bool) -> Result<Cast> {
    let rt = Arc::new(
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?,
    );
    let cast = if control {
        let (proxy, rd, session, stream, fd) = rt
            .block_on(async {
                let rd = RemoteDesktop::new().await?;
                let proxy = Screencast::new().await?;
                let session = rd.create_session(Default::default()).await?;
                rd.select_devices(
                    &session,
                    SelectDevicesOptions::default()
                        .set_devices(DeviceType::KEYBOARD | DeviceType::POINTER),
                )
                .await?;
                proxy
                    .select_sources(&session, sources(monitor, window))
                    .await?;
                let resp = rd
                    .start(&session, None, Default::default())
                    .await?
                    .response()?;
                let stream = first(resp.streams())?;
                let fd = proxy
                    .open_pipe_wire_remote(&session, Default::default())
                    .await?;
                Ok::<_, ashpd::Error>((proxy, rd, session, stream, fd))
            })
            .context(
                "xdg-desktop-portal RemoteDesktop failed (cancelled, or the portal backend \
                 has no RemoteDesktop, e.g. wlroots)",
            )?;
        let size = stream.size();
        let node = stream.pipe_wire_node_id();
        let Some((w, h)) = size.filter(|&(w, h)| w > 0 && h > 0) else {
            bail!("portal did not report the stream size; cannot map pointer coordinates");
        };
        Cast {
            node,
            fd,
            size,
            input: Some(Input {
                rd,
                session,
                node,
                size: (f64::from(w), f64::from(h)),
                rt: rt.clone(),
            }),
            _session: None,
            _proxy: proxy,
            _rt: rt,
        }
    } else {
        let (proxy, session, stream, fd) = rt
            .block_on(async {
                let proxy = Screencast::new().await?;
                let session = proxy.create_session(Default::default()).await?;
                proxy
                    .select_sources(&session, sources(monitor, window))
                    .await?;
                let resp = proxy
                    .start(&session, None, Default::default())
                    .await?
                    .response()?;
                let stream = first(resp.streams())?;
                let fd = proxy
                    .open_pipe_wire_remote(&session, Default::default())
                    .await?;
                Ok::<_, ashpd::Error>((proxy, session, stream, fd))
            })
            .context("xdg-desktop-portal ScreenCast failed (cancelled, or no portal backend?)")?;
        Cast {
            node: stream.pipe_wire_node_id(),
            size: stream.size(),
            fd,
            input: None,
            _session: Some(session),
            _proxy: proxy,
            _rt: rt,
        }
    };
    // The fd must survive exec into gst-launch-1.0.
    nix::fcntl::fcntl(
        &cast.fd,
        nix::fcntl::FcntlArg::F_SETFD(nix::fcntl::FdFlag::empty()),
    )
    .context("clear CLOEXEC on PipeWire fd")?;
    Ok(cast)
}

fn state(down: bool) -> KeyState {
    if down {
        KeyState::Pressed
    } else {
        KeyState::Released
    }
}

impl Inject for Input {
    fn inject(&mut self, evs: &[Event]) -> Result<()> {
        let (rd, s, node, (w, h)) = (&self.rd, &self.session, self.node, self.size);
        self.rt
            .block_on(async {
                let mv = |x: f64, y: f64| {
                    rd.notify_pointer_motion_absolute(s, node, x * w, y * h, Default::default())
                };
                for e in evs {
                    match *e {
                        Event::Move { x, y } => mv(x, y).await?,
                        Event::Button { b, down, x, y } => {
                            mv(x, y).await?;
                            rd.notify_pointer_button(s, b.evdev(), state(down), Default::default())
                                .await?;
                        }
                        Event::Wheel { dx, dy } => {
                            rd.notify_pointer_axis(
                                s,
                                dx,
                                dy,
                                NotifyPointerAxisOptions::default().set_finish(true),
                            )
                            .await?;
                        }
                        Event::Key { sym, down } => {
                            rd.notify_keyboard_keysym(
                                s,
                                sym as i32,
                                state(down),
                                Default::default(),
                            )
                            .await?;
                        }
                    }
                }
                Ok::<_, ashpd::Error>(())
            })
            .context("RemoteDesktop input")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ashpd::desktop::ResponseError;

    #[test]
    fn failures() {
        assert_eq!(
            portal_failure(&ashpd::Error::Response(ResponseError::Cancelled)),
            Failure::Cancelled
        );
        for e in [
            ashpd::Error::Response(ResponseError::Other),
            ashpd::Error::NoResponse,
            ashpd::Error::Zbus(zbus_err()),
        ] {
            assert_eq!(portal_failure(&e), Failure::Unavailable);
        }
        let chained = anyhow::Error::new(ashpd::Error::Response(ResponseError::Cancelled))
            .context("ScreenCast failed");
        assert_eq!(failure_of(&chained), Failure::Cancelled);
        assert_eq!(failure_of(&anyhow::anyhow!("other")), Failure::Unavailable);
    }

    fn zbus_err() -> ashpd::zbus::Error {
        ashpd::zbus::Error::Failure("no bus".into())
    }
}
