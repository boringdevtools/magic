//! The one integration-test binary of this crate: a module per topic.

mod common;
mod e2e;
mod edit;
mod exec;
mod key;
mod migrate;
#[cfg(feature = "onepassword")]
mod op;
mod rotate;
mod slack;
mod source;
mod teach;
mod teach_docs;
mod teach_market;
mod teach_new;
