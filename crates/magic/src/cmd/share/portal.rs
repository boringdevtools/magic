//! Wayland capture: xdg-desktop-portal ScreenCast (window/monitor picker) -> PipeWire node,
//! frames pulled by `gst-launch-1.0 pipewiresrc` as a JPEG stream.

use anyhow::{Context, Result};
use ashpd::desktop::{
    PersistMode, Session,
    screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType},
};
use std::os::fd::{AsRawFd, OwnedFd};

/// Keeps the portal session alive while streaming.
pub struct Cast {
    pub node: u32,
    pub fd: OwnedFd,
    pub size: Option<(i32, i32)>,
    _session: Session<Screencast>,
    _proxy: Screencast,
    _rt: tokio::runtime::Runtime,
}

impl Cast {
    pub fn raw_fd(&self) -> i32 {
        self.fd.as_raw_fd()
    }
}

/// `want`: MONITOR=1, WINDOW=2 bits.
pub fn open(monitor: bool, window: bool) -> Result<Cast> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut types = SourceType::empty();
    if monitor {
        types |= SourceType::MONITOR;
    }
    if window {
        types |= SourceType::WINDOW;
    }
    let (proxy, session, stream, fd) = rt
        .block_on(async {
            let proxy = Screencast::new().await?;
            let session = proxy.create_session(Default::default()).await?;
            proxy
                .select_sources(
                    &session,
                    SelectSourcesOptions::default()
                        .set_cursor_mode(CursorMode::EMBEDDED)
                        .set_sources(types)
                        .set_multiple(false)
                        .set_persist_mode(PersistMode::DoNot),
                )
                .await?;
            let resp = proxy
                .start(&session, None, Default::default())
                .await?
                .response()?;
            let stream = resp
                .streams()
                .first()
                .cloned()
                .ok_or(ashpd::Error::NoResponse)?;
            let fd = proxy
                .open_pipe_wire_remote(&session, Default::default())
                .await?;
            Ok::<_, ashpd::Error>((proxy, session, stream, fd))
        })
        .context("xdg-desktop-portal ScreenCast failed (cancelled, or no portal backend?)")?;
    // The fd must survive exec into gst-launch-1.0.
    nix::fcntl::fcntl(
        &fd,
        nix::fcntl::FcntlArg::F_SETFD(nix::fcntl::FdFlag::empty()),
    )
    .context("clear CLOEXEC on PipeWire fd")?;
    Ok(Cast {
        node: stream.pipe_wire_node_id(),
        size: stream.size(),
        fd,
        _session: session,
        _proxy: proxy,
        _rt: rt,
    })
}
