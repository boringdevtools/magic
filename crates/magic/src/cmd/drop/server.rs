//! HTTPS receiver (lane A).

use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Result, bail};

/// Everything the receiver needs; `run` builds it from config and state.
#[derive(Debug, Clone)]
pub struct Ctx {
    /// Existing target dir, absolute.
    pub dir: PathBuf,
    /// Per request.
    pub max_bytes: u64,
    /// `Paths::auth()`; read for every request (D6).
    pub auth_file: PathBuf,
    /// Served as `/ca.crt`.
    pub ca_der: Vec<u8>,
    /// Desktop notification after an upload.
    pub notify: bool,
}

/// Accept connections until the listener fails.
pub fn serve(_listener: TcpListener, _tls: Arc<rustls::ServerConfig>, _ctx: Ctx) -> Result<()> {
    bail!("not built yet (lane A)")
}
