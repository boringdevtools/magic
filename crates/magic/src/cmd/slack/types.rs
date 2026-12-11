//! Shared contract between the API client (session A) and the watch engine (session B).
#![allow(dead_code)]

use anyhow::Result;
use serde::{Deserialize, Serialize};

/// One Slack message as returned by conversations.history / conversations.replies.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub ts: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_ts: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtype: Option<String>,
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_count: Option<u32>,
}

/// What `watch`/`read` operate on: a channel, or one thread in it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Target {
    pub channel: String,
    pub thread_ts: Option<String>,
}

/// Read side of the Slack API; the real client implements it, tests use a fake.
/// Both return messages oldest first, only those with ts > `oldest` (all pages).
pub trait Source {
    fn history(&self, channel: &str, oldest: Option<&str>, limit: usize) -> Result<Vec<Message>>;
    fn replies(&self, channel: &str, thread_ts: &str, oldest: Option<&str>)
    -> Result<Vec<Message>>;
}
