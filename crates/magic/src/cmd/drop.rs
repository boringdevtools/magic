//! `magic drop`: receive files from an iPhone (iOS Shortcut) over HTTPS.
//! Design and decisions (D1..): `docs/plans/drop-plan.md`.
#![allow(dead_code)] // removed when the lanes are merged

pub mod config;
mod http;
mod multipart;
pub mod server;
mod store;
mod throttle;
pub mod tls;
