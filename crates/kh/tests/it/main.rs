//! The one integration-test binary of kh: a module per noun, all declared by T0 so lanes
//! never edit this file. Each lane fills its own `<noun>.rs`.

#[path = "../../../palette-kaihuman/tests/it/fake_github.rs"]
mod fake_github;
mod harness;

mod auth; // T0
mod bookmark; // B2
mod btime; // D1
mod business; // D1
mod cli; // T0: help, usage, stubs
mod client; // D1
mod command; // C2
mod consumption; // B1
mod contract; // D2
mod csv; // B1
mod dash; // B2
mod doc; // D2
mod draft; // D2
mod dump; // C2
mod event; // B1
mod expense; // D2
mod file; // C1
mod habit; // B1
mod idea; // C2
mod invoice; // D2
mod kb; // C2
mod later; // B2
mod log; // C2
mod navbar; // B2
mod note; // C1
mod offer; // D1
mod payment; // D1
mod project; // D1
mod prompt; // C2
mod repo; // T0
mod rss; // B2
mod search; // C1
mod settings; // B2
mod share;
mod sheet; // E3
mod skills; // C2
mod status; // T0
mod stocks; // B1
mod streams; // B2
mod time; // B1
mod todo; // A2
mod travel; // B2
mod tz; // B2
mod vacation; // B2
mod vat; // D2
mod wiki; // C2 // E2
