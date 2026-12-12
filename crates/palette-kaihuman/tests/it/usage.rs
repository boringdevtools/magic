//! Mode `u` (Claude usage) against a fake Anthropic endpoint. Owner: T4.11.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use palette_core::proto::{Item, PluginMsg, Tone};
use palette_kaihuman::modes::usage::Usage;
use serde_json::{Value, json};

use crate::harness::{Kit, Plugin};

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
    let (code, body) = {
        let mut g = st.lock().unwrap();
        g.log.push(seen);
        match path.as_str() {
            "/api/oauth/usage" => g.usage.clone(),
            "/v1/oauth/token" => g.token.clone(),
            _ => (404, "{}".into()),
        }
    };
    let _ = write!(
        s,
        "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

struct Rig {
    kit: Kit,
    fake: FakeClaude,
    plugin: Plugin,
    claude_dir: PathBuf,
    conf: PathBuf,
}

fn creds(expires_at: u64) -> Value {
    json!({"claudeAiOauth": {"accessToken": "old-a", "refreshToken": "old-r",
        "expiresAt": expires_at, "scopes": ["user:profile"]}, "other": true})
}

fn rig(write_conf: bool, expires_at: Option<u64>) -> Rig {
    let kit = Kit::new();
    let fake = FakeClaude::start();
    let claude_dir = kit.dir.path().join("claude-work");
    std::fs::create_dir_all(&claude_dir).unwrap();
    let exp = expires_at.unwrap_or(kit.clock.now() + 3_600_000);
    std::fs::write(claude_dir.join(".credentials.json"), creds(exp).to_string()).unwrap();
    let conf = kit.env.config_dir().join("claude-usage.conf");
    if write_conf {
        std::fs::create_dir_all(conf.parent().unwrap()).unwrap();
        std::fs::write(
            &conf,
            format!("# accounts\nwork = {}\n", claude_dir.display()),
        )
        .unwrap();
    }
    let mode = Usage::with(None, Some(fake.url.clone()));
    let plugin = Plugin::start(kit.setup_with(vec![("usage", Box::new(mode))]));
    plugin.hello(&[]);
    Rig {
        kit,
        fake,
        plugin,
        claude_dir,
        conf,
    }
}

fn query(r: &Rig, id: u64) -> Vec<PluginMsg> {
    r.plugin
        .ask(json!({"type":"query","id":id,"mode":"usage","text":"","main":true}))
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

fn cache_path(r: &Rig) -> PathBuf {
    r.kit.env.cache_file("claude-usage.json")
}

fn creds_doc(dir: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(dir.join(".credentials.json")).unwrap()).unwrap()
}

#[test]
fn answers_nothing_without_the_conf_file() {
    let r = rig(false, None);
    let msgs = query(&r, 1);
    assert!(last_items(&msgs).is_empty());
    assert!(matches!(
        msgs.iter().find(|m| matches!(m, PluginMsg::Items { .. })),
        Some(PluginMsg::Items {
            empty_text: Some(_),
            ..
        })
    ));
    assert!(r.fake.requests().is_empty());
}

#[test]
fn fetches_with_the_bearer_token_and_caches() {
    let r = rig(true, None);
    let items = last_items(&query(&r, 1));
    let titles: Vec<&str> = items.iter().map(|i| i.title.as_str()).collect();
    assert!(titles[0].starts_with("Usage synced"), "{titles:?}");
    assert!(titles[1].starts_with("Session (5h)"), "{titles:?}");
    assert_eq!(items[1].id, "usage:work:five_hour");
    assert_eq!(items[1].section.as_deref(), Some("work · max_5x"));
    let reqs = r.fake.requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].auth.as_deref(), Some("Bearer old-a"));
    assert!(cache_path(&r).exists());
    // Fresh cache: shown as it is, nothing fetched.
    r.kit.clock.advance(60_000);
    let items = last_items(&query(&r, 2));
    assert!(items[0].title.starts_with("Cached usage from 1 min ago"));
    assert_eq!(items[0].badge.as_ref().unwrap().tone, Tone::Ok);
    assert_eq!(r.fake.count("/api/oauth/usage"), 1);
}

#[test]
fn shows_a_stale_cache_first_then_the_synced_rows() {
    let r = rig(true, None);
    query(&r, 1);
    r.kit.clock.advance(6 * 60_000);
    let msgs = query(&r, 2);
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
    let r = rig(true, Some(0));
    let items = last_items(&query(&r, 1));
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
    let r = rig(true, Some(0));
    r.fake.st.lock().unwrap().token = (500, "{}".into());
    let before = creds_doc(&r.claude_dir);
    let items = last_items(&query(&r, 1));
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
    assert!(!cache_path(&r).exists());
}

#[test]
fn a_failed_write_back_never_deletes_the_credentials() {
    let r = rig(true, Some(0));
    // The temporary name is taken by a directory, so the write-back cannot succeed.
    std::fs::create_dir(r.claude_dir.join(".credentials.json.tmp")).unwrap();
    let before = creds_doc(&r.claude_dir);
    let items = last_items(&query(&r, 1));
    assert_eq!(creds_doc(&r.claude_dir), before);
    assert!(items.iter().any(|i| i.title.starts_with("Session (5h)")));
}

#[test]
fn an_all_failed_sync_keeps_the_cached_rows_and_says_why() {
    let r = rig(true, None);
    query(&r, 1);
    r.fake.st.lock().unwrap().usage = (401, "{}".into());
    r.kit.clock.advance(6 * 60_000);
    let items = last_items(&query(&r, 2));
    assert!(items[0].title.starts_with("Cached usage from 6 min ago"));
    assert!(
        items[0]
            .subtitle
            .as_deref()
            .unwrap()
            .starts_with("Sync failed: Claude answered 401")
    );
    assert!(items[1].title.starts_with("Session (5h)"));
}

#[test]
fn the_tick_event_syncs_a_stale_cache_in_the_background() {
    let r = rig(true, None);
    query(&r, 1);
    assert_eq!(r.fake.count("/api/oauth/usage"), 1);
    // Fresh: a tick does nothing.
    r.plugin.send(json!({"type":"event","name":"tick"}));
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(r.fake.count("/api/oauth/usage"), 1);
    r.kit.clock.advance(6 * 60_000);
    r.plugin.send(json!({"type":"event","name":"tick"}));
    let t = Instant::now();
    while r.fake.count("/api/oauth/usage") < 2 {
        assert!(t.elapsed() < Duration::from_secs(5), "no background sync");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(r.conf.exists());
}
