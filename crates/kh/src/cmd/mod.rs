//! One module per noun: `Args` (clap) + `run`. Module list frozen after T0.

use palette_kaihuman::error::KhError;

pub mod auth; // T0
pub mod bookmark; // B2
pub mod btime; // D1
pub mod business; // D1
pub mod client; // D1
pub mod command; // C2
pub mod consumption; // B1
pub mod contract; // D2
pub mod csv; // B1
pub mod dash; // B2
pub mod doc; // D2
pub mod draft; // D2
pub mod dump; // C2
pub mod event; // B1
pub mod expense; // D2
pub mod file; // C1
pub mod habit; // B1
pub mod help; // T0
pub mod idea; // C2
pub mod invoice; // D2
pub mod kb; // C2
pub mod later; // B2
pub mod log; // C2
pub mod navbar; // B2
pub mod note; // C1
pub mod offer; // D1
pub mod payment; // D1
pub mod project; // D1
pub mod prompt; // C2
pub mod repo; // T0
pub mod rss; // B2
pub mod search; // C1
pub mod settings; // B2
pub mod share;
pub mod sheet; // E3
pub mod skills; // C2
pub mod status; // T0
pub mod stocks; // B1
pub mod streams; // B2
pub mod time; // B1
pub mod todo; // A2
pub mod travel; // B2
pub mod tz; // B2
pub mod vacation; // B2
pub mod vat; // D2
pub mod wiki; // C2 // E2

/// The error of a noun whose lane has not landed yet (exit 1).
pub fn not_implemented(noun: &str) -> KhError {
    KhError::Other(format!("kh {noun}: not implemented yet"))
}
