//! One-shot CA, leaf certificate and the TLS config (lane B).

use std::sync::Arc;

use anyhow::{Result, bail};

use super::config::Paths;

/// Create CA + leaf for `names` (DNS names or IPs) and write them to the state dir (D4).
pub fn create(_paths: &Paths, _names: &[String]) -> Result<()> {
    bail!("not built yet (lane B)")
}

/// TLS 1.3 server config from the state dir (D5).
pub fn server_config(_paths: &Paths) -> Result<Arc<rustls::ServerConfig>> {
    bail!("not built yet (lane B)")
}
