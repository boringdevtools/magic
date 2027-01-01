//! The one integration-test binary of this crate: a module per topic.

mod app;
mod audio;
mod common;
mod config;
mod drive;
mod drive_real;
mod drop_setup;
mod e2e;
mod edit;
mod edit_text;
mod eee;
mod exec;
mod key;
mod mcp;
mod media;
mod migrate;
mod monitors;
#[cfg(feature = "onepassword")]
mod op;
mod palette;
mod palette_market;
mod record;
mod rotate;
mod search;
mod settings;
mod slack;
mod source;
mod teach;
mod teach_market;
mod teach_new;
mod transcribe;
mod tunnel;
mod update;
mod voice;
