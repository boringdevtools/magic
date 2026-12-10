//! Slack Web API client (session A).
//!
//! Base URL: `SLACK_API_URL` (default `https://slack.com/api/`), so tests talk to a local fake.
//! Errors that must change the process exit code are a typed [`Coded`] error; `slack::run`
//! downcasts it and exits with that code (3 auth, 4 rate limited, 2 usage); anything else is exit 1.

use std::cmp::Ordering;
use std::fmt;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use serde_json::Value;

use super::types::{Message, Source};

pub const DEFAULT_BASE: &str = "https://slack.com/api/";
const MAX_RETRIES: u32 = 3;

/// An error carrying the process exit code (2 usage, 3 auth, 4 rate limited).
#[derive(Debug)]
pub struct Coded {
    pub code: i32,
    pub msg: String,
}

impl fmt::Display for Coded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.msg)
    }
}

impl std::error::Error for Coded {}

pub fn coded(code: i32, msg: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(Coded {
        code,
        msg: msg.into(),
    })
}

pub struct Client {
    pub base: String,
    pub token: String,
}

/// Compares two Slack timestamps (`secs.micros`) numerically, never as floats.
/// Unparseable input falls back to a string comparison.
pub fn cmp_ts(a: &str, b: &str) -> Ordering {
    match (split_ts(a), split_ts(b)) {
        (Some(x), Some(y)) => x.cmp(&y),
        _ => a.cmp(b),
    }
}

fn split_ts(s: &str) -> Option<(u64, u64)> {
    let (secs, frac) = s.split_once('.').unwrap_or((s, ""));
    if secs.is_empty() || !secs.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if !frac.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let mut micros = frac.chars().take(6).collect::<String>();
    while micros.len() < 6 {
        micros.push('0');
    }
    Some((secs.parse().ok()?, micros.parse().ok()?))
}

fn is_auth_error(code: &str) -> bool {
    matches!(
        code,
        "invalid_auth"
            | "not_authed"
            | "token_revoked"
            | "token_expired"
            | "account_inactive"
            | "no_permission"
            | "missing_scope"
    )
}

impl Client {
    pub fn new(base: impl Into<String>, token: impl Into<String>) -> Client {
        let mut base = base.into();
        if !base.ends_with('/') {
            base.push('/');
        }
        Client {
            base,
            token: token.into(),
        }
    }

    pub fn from_env() -> Result<Client> {
        let token = super::auth::token()?;
        let base = std::env::var("SLACK_API_URL")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_BASE.to_string());
        Ok(Client::new(base, token))
    }

    fn agent() -> ureq::Agent {
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(30)))
            .user_agent(concat!("magic/", env!("CARGO_PKG_VERSION")))
            .build()
            .into()
    }

    /// POST `method` with a form body; returns the JSON reply when `ok` is true.
    pub fn call(&self, method: &str, form: &[(&str, &str)]) -> Result<Value> {
        let url = format!("{}{}", self.base, method);
        let agent = Self::agent();
        let auth = format!("Bearer {}", self.token);
        let mut tries = 0;
        loop {
            let mut resp = agent
                .post(&url)
                .header("Authorization", &auth)
                .send_form(form.iter().copied())
                // ureq errors never include request headers, so no token leaks here.
                .map_err(|e| anyhow!("slack {method}: request failed: {e}"))?;
            let status = resp.status().as_u16();
            if status == 429 {
                if tries >= MAX_RETRIES {
                    return Err(coded(
                        4,
                        format!(
                            "slack {method}: rate limited (HTTP 429) after {MAX_RETRIES} retries"
                        ),
                    ));
                }
                tries += 1;
                let secs = resp
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.trim().parse::<u64>().ok())
                    .unwrap_or(1);
                let mut wait = Duration::from_secs(secs.min(120));
                if let Some(ms) = std::env::var("SLACK_RETRY_CAP_MS")
                    .ok()
                    .and_then(|v| v.parse::<u64>().ok())
                {
                    wait = wait.min(Duration::from_millis(ms));
                }
                std::thread::sleep(wait);
                continue;
            }
            let text = resp
                .body_mut()
                .read_to_string()
                .with_context(|| format!("slack {method}: reading reply"))?;
            let v: Value = serde_json::from_str(&text)
                .map_err(|_| anyhow!("slack {method}: HTTP {status} with a non-JSON reply"))?;
            if v["ok"].as_bool() == Some(true) {
                return Ok(v);
            }
            let code = v["error"].as_str().unwrap_or("unknown_error");
            let msg = format!("slack {method}: {code}");
            return Err(if is_auth_error(code) {
                coded(3, msg)
            } else {
                anyhow!(msg)
            });
        }
    }

    pub fn auth_test(&self) -> Result<Value> {
        self.call("auth.test", &[])
    }

    /// Posts `text` (in thread `thread_ts` if given); returns the new message ts.
    pub fn post_message(&self, ch: &str, thread_ts: Option<&str>, text: &str) -> Result<String> {
        let mut form = vec![("channel", ch), ("text", text)];
        if let Some(t) = thread_ts {
            form.push(("thread_ts", t));
        }
        let v = self.call("chat.postMessage", &form)?;
        v["ts"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| anyhow!("slack chat.postMessage: reply without ts"))
    }

    /// Adds a reaction; `:eyes:` and `eyes` are the same; `already_reacted` counts as success.
    pub fn add_reaction(&self, ch: &str, ts: &str, emoji: &str) -> Result<()> {
        let name = emoji.trim().trim_matches(':');
        match self.call(
            "reactions.add",
            &[("channel", ch), ("timestamp", ts), ("name", name)],
        ) {
            Ok(_) => Ok(()),
            Err(e) if e.to_string().ends_with(": already_reacted") => Ok(()),
            Err(e) => Err(e),
        }
    }
}

fn next_cursor(v: &Value) -> Option<String> {
    if v["has_more"].as_bool() != Some(true) {
        return None;
    }
    v["response_metadata"]["next_cursor"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn messages(v: &Value) -> Result<Vec<Message>> {
    serde_json::from_value(v["messages"].clone()).context("slack: unexpected messages shape")
}

impl Source for Client {
    /// Newest `limit` messages with ts > `oldest` (pages are fetched until `limit` is reached),
    /// returned oldest first. Pass a large `limit` to get everything.
    fn history(&self, channel: &str, oldest: Option<&str>, limit: usize) -> Result<Vec<Message>> {
        let mut all: Vec<Message> = vec![];
        let mut cursor: Option<String> = None;
        let page = limit.clamp(1, 200).to_string();
        loop {
            let mut form = vec![
                ("channel", channel),
                ("inclusive", "false"),
                ("limit", page.as_str()),
            ];
            if let Some(o) = oldest {
                form.push(("oldest", o));
            }
            if let Some(c) = cursor.as_deref() {
                form.push(("cursor", c));
            }
            let v = self.call("conversations.history", &form)?;
            all.extend(messages(&v)?);
            cursor = next_cursor(&v);
            if cursor.is_none() || all.len() >= limit {
                break;
            }
        }
        all.sort_by(|a, b| cmp_ts(&a.ts, &b.ts));
        if all.len() > limit {
            all.drain(..all.len() - limit);
        }
        Ok(all)
    }

    /// All replies of a thread, oldest first. With `oldest`, only ts > `oldest` (so the parent
    /// is dropped); without, the parent is included.
    fn replies(
        &self,
        channel: &str,
        thread_ts: &str,
        oldest: Option<&str>,
    ) -> Result<Vec<Message>> {
        let mut all: Vec<Message> = vec![];
        let mut cursor: Option<String> = None;
        loop {
            let mut form = vec![("channel", channel), ("ts", thread_ts), ("limit", "200")];
            if let Some(c) = cursor.as_deref() {
                form.push(("cursor", c));
            }
            let v = self.call("conversations.replies", &form)?;
            all.extend(messages(&v)?);
            cursor = next_cursor(&v);
            if cursor.is_none() {
                break;
            }
        }
        if let Some(o) = oldest {
            all.retain(|m| cmp_ts(&m.ts, o) == Ordering::Greater);
        }
        all.sort_by(|a, b| cmp_ts(&a.ts, &b.ts));
        Ok(all)
    }
}

/// Percent-encodes everything but unreserved characters (form/URL safe).
pub fn urlencode(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cmp_ts_is_numeric_not_float() {
        assert_eq!(
            cmp_ts("1700000000.000001", "1700000000.000002"),
            Ordering::Less
        );
        assert_eq!(
            cmp_ts("1700000000.123456", "1700000000.123456"),
            Ordering::Equal
        );
        assert_eq!(
            cmp_ts("1700000001.000000", "1700000000.999999"),
            Ordering::Greater
        );
        assert_eq!(cmp_ts("999999999.5", "1700000000.1"), Ordering::Less);
    }

    #[test]
    fn urlencode_escapes() {
        assert_eq!(urlencode("a b{\"x\":1}"), "a%20b%7B%22x%22%3A1%7D");
    }
}
