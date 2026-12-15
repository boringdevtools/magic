//! Mode `usage` (`u`) against a fake Anthropic endpoint (moved from palette-kaihuman).

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use palette_base::claude::usage::Usage;
use palette_core::modes::{Mode, Query, Sink, meta};
use palette_core::proto::{Item, PluginMsg, Tone};
use serde_json::{Value, json};

#[derive(Clone, Debug)]
struct Seen {
    method: String,
    path: String,
    auth: Option<String>,
    body: String,
}

struct State {
    usage: (u16, String),
    token: (u16, String),
    /// Held before the usage answer, so a second query can arrive mid-sync.
    delay_ms: u64,
    retry_after: Option<String>,
    log: Vec<Seen>,
}

/// Fake `api.anthropic.com` + `platform.claude.com` on one port.
#[derive(Clone)]
struct FakeClaude {
    url: String,
    st: Arc<Mutex<State>>,
}

impl FakeClaude {
    fn start() -> Self {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let st = Arc::new(Mutex::new(State {
            usage: (
                200,
                json!({
                    "rate_limit_tier": "max_5x",
                    "five_hour": {"utilization": 40, "resets_at": "2030-01-01T00:00:00Z"},
                })
                .to_string(),
            ),
            token: (
                200,
                json!({"access_token": "new-a", "refresh_token": "new-r", "expires_in": 3600})
                    .to_string(),
            ),
            delay_ms: 0,
            retry_after: None,
            log: vec![],
        }));
        let s2 = st.clone();
        std::thread::spawn(move || {
            for c in l.incoming() {
                let Ok(c) = c else { return };
                let s = s2.clone();
                std::thread::spawn(move || serve(c, &s));
            }
        });
        FakeClaude { url, st }
    }
    fn requests(&self) -> Vec<Seen> {
        self.st.lock().unwrap().log.clone()
    }
    fn count(&self, path: &str) -> usize {
        self.requests().iter().filter(|r| r.path == path).count()
    }
}

fn serve(mut s: TcpStream, st: &Arc<Mutex<State>>) {
    let mut buf = vec![];
    let mut b = [0u8; 4096];
    let (head_end, len) = loop {
        let Ok(n) = s.read(&mut b) else { return };
        if n == 0 {
            return;
        }
        buf.extend_from_slice(&b[..n]);
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..p]).to_lowercase();
            let len = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(0usize);
            break (p + 4, len);
        }
    };
    while buf.len() < head_end + len {
        match s.read(&mut b) {
            Ok(n) if n > 0 => buf.extend_from_slice(&b[..n]),
            _ => break,
        }
    }
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut first = head.lines().next().unwrap_or("").split_whitespace();
    let (method, path) = (
        first.next().unwrap_or("").to_string(),
        first.next().unwrap_or("").to_string(),
    );
    let auth = head.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.eq_ignore_ascii_case("authorization")
            .then(|| v.trim().to_string())
    });
    let seen = Seen {
        method,
        path: path.clone(),
        auth,
        body: String::from_utf8_lossy(&buf[head_end..]).into_owned(),
    };
    let (code, body, delay, retry_after) = {
        let mut g = st.lock().unwrap();
        g.log.push(seen);
        let (c, b) = match path.as_str() {
            "/api/oauth/usage" => g.usage.clone(),
            "/v1/oauth/token" => g.token.clone(),
            _ => (404, "{}".into()),
        };
        (c, b, g.delay_ms, g.retry_after.clone())
    };
    std::thread::sleep(Duration::from_millis(delay));
    let extra = retry_after.map_or_else(String::new, |v| format!("Retry-After: {v}\r\n"));
    let _ = write!(
        s,
        "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

struct Rig {
    _dir: tempfile::TempDir,
    fake: FakeClaude,
    mode: Usage,
    clock: Arc<AtomicU64>,
    claude_dir: PathBuf,
    cache: PathBuf,
}

const T0: u64 = 1_790_000_000_000;

fn creds(expires_at: u64) -> Value {
    json!({"claudeAiOauth": {"accessToken": "old-a", "refreshToken": "old-r",
        "expiresAt": expires_at, "scopes": ["user:profile"]}, "other": true})
}

fn rig(write_conf: bool, expires_at: Option<u64>) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeClaude::start();
    let claude_dir = dir.path().join("claude-work");
    std::fs::create_dir_all(&claude_dir).unwrap();
    let exp = expires_at.unwrap_or(T0 + 3_600_000);
    std::fs::write(claude_dir.join(".credentials.json"), creds(exp).to_string()).unwrap();
    let conf = dir.path().join("config/magic/palette/claude-usage.conf");
    if write_conf {
        std::fs::create_dir_all(conf.parent().unwrap()).unwrap();
        std::fs::write(
            &conf,
            format!("# accounts\nwork = {}\n", claude_dir.display()),
        )
        .unwrap();
    }
    let clock = Arc::new(AtomicU64::new(T0));
    let c2 = clock.clone();
    let cache = dir.path().join("cache/claude-usage.json");
    let mode = Usage::with(
        meta("usage", "u", "Claude usage", ""),
        vec![conf],
        Some(fake.url.clone()),
        cache.clone(),
        dir.path().to_path_buf(),
        Box::new(move || c2.load(Ordering::Relaxed)),
    );
    Rig {
        _dir: dir,
        fake,
        mode,
        clock,
        claude_dir,
        cache,
    }
}

impl Rig {
    fn advance(&self, ms: u64) {
        self.clock.fetch_add(ms, Ordering::Relaxed);
    }
}

/// Every answer to one query, up to and including the terminal one.
fn query(r: &mut Rig, id: u64) -> Vec<PluginMsg> {
    let (sink, rx) = Sink::pair(id, "usage");
    r.mode.query(
        &Query {
            id,
            main: true,
            ..Query::default()
        },
        sink,
    );
    let mut out = vec![];
    while let Ok(a) = rx.recv_timeout(Duration::from_secs(10)) {
        let last = !matches!(&a.msg, PluginMsg::Items { more: true, .. });
        out.push(a.msg);
        if last {
            break;
        }
    }
    out
}

fn last_items(msgs: &[PluginMsg]) -> Vec<Item> {
    msgs.iter()
        .rev()
        .find_map(|m| match m {
            PluginMsg::Items { items, .. } => Some(items.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

fn creds_doc(dir: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(dir.join(".credentials.json")).unwrap()).unwrap()
}

#[test]
fn without_the_conf_file_one_row_names_the_setup_command() {
    let mut r = rig(false, None);
    let msgs = query(&mut r, 1);
    let items = last_items(&msgs);
    assert_eq!(items.len(), 1);
    assert!(
        items[0].title.contains("magic palette usage setup"),
        "{:?}",
        items[0]
    );
    assert_eq!(items[0].copy.as_deref(), Some("magic palette usage setup"));
    assert!(items[0].host_enter());
    assert!(r.fake.requests().is_empty());
}

#[test]
fn fetches_with_the_bearer_token_and_caches() {
    let mut r = rig(true, None);
    let items = last_items(&query(&mut r, 1));
    let titles: Vec<&str> = items.iter().map(|i| i.title.as_str()).collect();
    assert!(titles[0].starts_with("Usage synced"), "{titles:?}");
    assert!(titles[1].starts_with("Session (5h)"), "{titles:?}");
    assert_eq!(items[1].id, "usage:work:five_hour");
    assert_eq!(items[1].section.as_deref(), Some("work · max_5x"));
    let reqs = r.fake.requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].auth.as_deref(), Some("Bearer old-a"));
    assert!(r.cache.exists());
    // Fresh cache: shown as it is, nothing fetched.
    r.advance(60_000);
    let items = last_items(&query(&mut r, 2));
    assert!(items[0].title.starts_with("Cached usage from 1 min ago"));
    assert_eq!(items[0].badge.as_ref().unwrap().tone, Tone::Ok);
    assert_eq!(r.fake.count("/api/oauth/usage"), 1);
}

#[test]
fn shows_a_stale_cache_first_then_the_synced_rows() {
    let mut r = rig(true, None);
    query(&mut r, 1);
    r.advance(6 * 60_000);
    let msgs = query(&mut r, 2);
    let steps: Vec<(bool, bool, String)> = msgs
        .iter()
        .filter_map(|m| match m {
            PluginMsg::Items {
                items,
                more,
                replace,
                ..
            } => Some((*more, *replace, items[0].title.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(steps.len(), 2, "{steps:?}");
    assert!(steps[0].0 && steps[0].2.starts_with("Cached usage from 6 min ago"));
    assert!(!steps[1].0 && steps[1].1 && steps[1].2.starts_with("Usage synced just now"));
    assert_eq!(r.fake.count("/api/oauth/usage"), 2);
}

#[test]
fn refreshes_an_expired_token_and_writes_it_back_0600() {
    let mut r = rig(true, Some(0));
    let items = last_items(&query(&mut r, 1));
    assert!(items[1].title.starts_with("Session (5h)"));
    let reqs = r.fake.requests();
    assert_eq!(
        (reqs[0].method.as_str(), reqs[0].path.as_str()),
        ("POST", "/v1/oauth/token")
    );
    let sent: Value = serde_json::from_str(&reqs[0].body).unwrap();
    assert_eq!(sent["grant_type"], "refresh_token");
    assert_eq!(sent["refresh_token"], "old-r");
    assert_eq!(reqs[1].auth.as_deref(), Some("Bearer new-a"));
    let doc = creds_doc(&r.claude_dir);
    assert_eq!(doc["claudeAiOauth"]["accessToken"], "new-a");
    assert_eq!(doc["claudeAiOauth"]["refreshToken"], "new-r");
    assert_eq!(doc["claudeAiOauth"]["scopes"], json!(["user:profile"]));
    assert_eq!(doc["other"], true);
    let mode = std::fs::metadata(r.claude_dir.join(".credentials.json"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn a_failed_refresh_leaves_the_credentials_and_shows_the_error() {
    let mut r = rig(true, Some(0));
    r.fake.st.lock().unwrap().token = (500, "{}".into());
    let before = creds_doc(&r.claude_dir);
    let items = last_items(&query(&mut r, 1));
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].title, "Could not load usage");
    assert!(
        items[0]
            .subtitle
            .as_deref()
            .unwrap()
            .contains("Refreshing the token failed (500"),
        "{items:?}"
    );
    assert_eq!(creds_doc(&r.claude_dir), before);
    // The attempt is cached (no usage in it) so the next keystroke does not fetch again.
    let cache: Value = serde_json::from_str(&std::fs::read_to_string(&r.cache).unwrap()).unwrap();
    assert!(cache["accounts"][0].get("usage").is_none());
}

#[test]
fn a_failed_write_back_never_deletes_the_credentials() {
    let mut r = rig(true, Some(0));
    // Every temporary name (`.<file>.<pid>.<n>.tmp`) is taken by a directory, so the write-back
    // cannot succeed.
    for n in 0..512 {
        let name = format!("..credentials.json.{}.{n}.tmp", std::process::id());
        std::fs::create_dir(r.claude_dir.join(name)).unwrap();
    }
    let before = creds_doc(&r.claude_dir);
    let items = last_items(&query(&mut r, 1));
    assert_eq!(creds_doc(&r.claude_dir), before);
    assert!(items.iter().any(|i| i.title.starts_with("Session (5h)")));
}

#[test]
fn an_all_failed_sync_keeps_the_cached_rows_and_says_why() {
    let mut r = rig(true, None);
    query(&mut r, 1);
    r.fake.st.lock().unwrap().usage = (401, "{}".into());
    r.advance(6 * 60_000);
    let items = last_items(&query(&mut r, 2));
    assert!(items[0].title.starts_with("Cached usage from 6 min ago"));
    assert!(
        items[0]
            .subtitle
            .as_deref()
            .unwrap()
            .starts_with("Sync failed: Claude answered 401")
    );
    assert!(items[1].title.starts_with("Stale: Claude answered 401"));
    assert!(items[2].title.starts_with("Session (5h)"));
}

fn send(r: &mut Rig, id: u64) -> std::sync::mpsc::Receiver<palette_core::modes::Answer> {
    let (sink, rx) = Sink::pair(id, "usage");
    r.mode.query(
        &Query {
            id,
            main: true,
            ..Query::default()
        },
        sink,
    );
    rx
}

fn final_items(rx: &std::sync::mpsc::Receiver<palette_core::modes::Answer>) -> Vec<Item> {
    loop {
        let a = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        if let PluginMsg::Items {
            items, more: false, ..
        } = a.msg
        {
            return items;
        }
    }
}

fn cache_json(r: &Rig) -> Value {
    serde_json::from_str(&std::fs::read_to_string(&r.cache).unwrap()).unwrap()
}

#[test]
fn a_query_during_a_sync_does_not_fetch_again() {
    let mut r = rig(true, None);
    r.fake.st.lock().unwrap().delay_ms = 400;
    let first = send(&mut r, 1);
    let second = send(&mut r, 2);
    let third = send(&mut r, 3);
    assert_eq!(final_items(&second)[0].title, "Syncing Claude usage…");
    assert_eq!(final_items(&third)[0].title, "Syncing Claude usage…");
    // The sync that did start still answers its own sink.
    assert!(final_items(&first)[0].title.starts_with("Usage synced"));
    assert_eq!(r.fake.count("/api/oauth/usage"), 1);
    // The guard is released afterwards.
    r.advance(6 * 60_000);
    r.fake.st.lock().unwrap().delay_ms = 0;
    assert!(
        final_items(&send(&mut r, 4))[0]
            .title
            .starts_with("Usage synced")
    );
    assert_eq!(r.fake.count("/api/oauth/usage"), 2);
}

#[test]
fn a_failed_account_keeps_its_last_usage_with_a_stale_note() {
    let mut r = rig(true, None);
    query(&mut r, 1);
    r.fake.st.lock().unwrap().usage = (
        500,
        json!({"error": {"type": "api_error", "message": "boom"}}).to_string(),
    );
    r.advance(6 * 60_000);
    let items = last_items(&query(&mut r, 2));
    assert!(items[0].subtitle.as_deref().unwrap().contains("boom"));
    assert_eq!(
        items[1].title,
        "Stale: Claude answered 500 (api_error: boom)"
    );
    assert_eq!(
        items[1].subtitle.as_deref(),
        Some("Numbers below are from 6 min ago")
    );
    assert!(items[2].title.starts_with("Session (5h)"));
    let c = cache_json(&r);
    assert_eq!(c["accounts"][0]["usage"]["five_hour"]["utilization"], 40);
    assert_eq!(c["accounts"][0]["fetchedAt"], T0);
    // The old numbers stay on the next, fresh-cache view too.
    r.advance(60_000);
    let items = last_items(&query(&mut r, 3));
    assert!(items[0].title.starts_with("Cached usage from 7 min ago"));
    assert!(items[1].title.starts_with("Stale: "));
}

#[test]
fn a_429_backs_off_honouring_retry_after_and_doubles() {
    let mut r = rig(true, None);
    {
        let mut g = r.fake.st.lock().unwrap();
        g.usage = (429, json!({"error": {"message": "slow down"}}).to_string());
        g.retry_after = Some("600".into());
    }
    let items = last_items(&query(&mut r, 1));
    assert_eq!(items[0].title, "Could not load usage");
    assert!(
        items[0]
            .subtitle
            .as_deref()
            .unwrap()
            .starts_with("rate limited by Claude, next try in"),
        "{items:?}"
    );
    let c = cache_json(&r);
    assert_eq!(c["accounts"][0]["retryAt"], T0 + 600_000);
    assert_eq!(c["accounts"][0]["rl429"], 1);
    let err = c["accounts"][0]["error"].as_str().unwrap();
    assert!(err.starts_with("Claude answered 429 (slow down)"), "{err}");
    assert!(!err.contains("sign in"));
    // Sync is due after 6 min, but the account is in backoff until 10: no request, no refresh.
    r.advance(6 * 60_000);
    let items = last_items(&query(&mut r, 2));
    assert_eq!(r.fake.count("/api/oauth/usage"), 1);
    assert_eq!(
        items[0].subtitle.as_deref(),
        Some("rate limited by Claude, next try in 4m")
    );
    // Past it: one more call, a second 429 doubles the wait (no Retry-After now).
    r.advance(5 * 60_000);
    r.fake.st.lock().unwrap().retry_after = None;
    query(&mut r, 3);
    assert_eq!(r.fake.count("/api/oauth/usage"), 2);
    let c = cache_json(&r);
    assert_eq!(c["accounts"][0]["rl429"], 2);
    assert_eq!(c["accounts"][0]["retryAt"], T0 + 11 * 60_000 + 600_000);
    // A success clears the backoff.
    r.advance(11 * 60_000);
    r.fake.st.lock().unwrap().usage = (
        200,
        json!({"five_hour": {"utilization": 5, "resets_at": "2030-01-01T00:00:00Z"}}).to_string(),
    );
    let items = last_items(&query(&mut r, 4));
    assert!(items[0].title.starts_with("Usage synced"));
    let c = cache_json(&r);
    assert!(c["accounts"][0].get("retryAt").is_none());
    assert!(c["accounts"][0].get("error").is_none());
}

#[test]
fn an_old_cache_file_still_loads() {
    let mut r = rig(true, None);
    std::fs::create_dir_all(r.cache.parent().unwrap()).unwrap();
    std::fs::write(
        &r.cache,
        json!({"accounts": [{"name": "work", "usage": {"five_hour": {"utilization": 7}}}],
            "fetchedAt": T0 - 60_000})
        .to_string(),
    )
    .unwrap();
    let items = last_items(&query(&mut r, 1));
    assert!(items[0].title.starts_with("Cached usage from 1 min ago"));
    assert!(items[1].title.starts_with("Session (5h)"));
    assert!(r.fake.requests().is_empty());
}
