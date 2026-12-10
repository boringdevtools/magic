//! `magic slack` against a std-only fake Slack server (never the real one).

use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;

use tempfile::TempDir;

use crate::common::{code, err, out};

struct Req {
    path: String,
    auth: String,
    body: String,
}

/// Serves the canned `(status, extra headers, body)` responses in order, one per request.
struct Fake {
    url: String,
    reqs: Arc<Mutex<Vec<Req>>>,
}

fn fake(resps: Vec<(u16, &'static str, String)>) -> Fake {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/api/", l.local_addr().unwrap());
    let reqs = Arc::new(Mutex::new(vec![]));
    let r2 = reqs.clone();
    thread::spawn(move || {
        for (status, hdr, body) in resps {
            let Ok((mut s, _)) = l.accept() else { return };
            let mut buf = vec![];
            let mut b = [0u8; 4096];
            let (head_end, len) = loop {
                let n = s.read(&mut b).unwrap_or(0);
                if n == 0 {
                    break (buf.len(), 0);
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
                let n = s.read(&mut b).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&b[..n]);
            }
            let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
            let path = head
                .split_whitespace()
                .nth(1)
                .unwrap_or_default()
                .to_string();
            let auth = head
                .lines()
                .find(|l| l.to_lowercase().starts_with("authorization:"))
                .map(|l| l.split_once(':').unwrap().1.trim().to_string())
                .unwrap_or_default();
            let body_s = String::from_utf8_lossy(&buf[head_end..]).into_owned();
            r2.lock().unwrap().push(Req {
                path,
                auth,
                body: body_s,
            });
            let _ = write!(
                s,
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{hdr}\r\n{body}",
                body.len()
            );
        }
    });
    Fake { url, reqs }
}

fn ok(body: &str) -> (u16, &'static str, String) {
    (200, "", body.to_string())
}

struct Env {
    tmp: TempDir,
}

impl Env {
    fn new() -> Env {
        Env {
            tmp: tempfile::tempdir().unwrap(),
        }
    }
    fn cmd(&self, url: &str, token: Option<&str>, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_magic"));
        c.arg("slack")
            .args(args)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", self.tmp.path())
            .env("XDG_CONFIG_HOME", self.tmp.path().join("cfg"))
            .env("XDG_STATE_HOME", self.tmp.path().join("state"))
            .env("SLACK_API_URL", url)
            .env("SLACK_RETRY_CAP_MS", "10")
            .stdin(Stdio::null());
        if let Some(t) = token {
            c.env("SLACK_USER_TOKEN", t);
        }
        c
    }
    fn run(&self, f: &Fake, args: &[&str]) -> Output {
        self.cmd(&f.url, Some("xoxp-test"), args).output().unwrap()
    }
}

#[test]
fn reply_posts_form_and_prints_ts() {
    let f = fake(vec![ok(r#"{"ok":true,"ts":"1700000001.000100"}"#)]);
    let o = Env::new().run(
        &f,
        &["reply", "C123:1700000000.123456", "--text", "hi there"],
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    let v: serde_json::Value = serde_json::from_str(out(&o).trim()).unwrap();
    assert_eq!(v["channel"], "C123");
    assert_eq!(v["ts"], "1700000001.000100");
    let r = f.reqs.lock().unwrap();
    assert_eq!(r[0].path, "/api/chat.postMessage");
    assert_eq!(r[0].auth, "Bearer xoxp-test");
    assert!(r[0].body.contains("channel=C123"), "{}", r[0].body);
    assert!(
        r[0].body.contains("thread_ts=1700000000.123456"),
        "{}",
        r[0].body
    );
    assert!(r[0].body.contains("text=hi+there") || r[0].body.contains("text=hi%20there"));
}

#[test]
fn reply_text_from_stdin_and_permalink() {
    let f = fake(vec![ok(r#"{"ok":true,"ts":"1.2"}"#)]);
    let e = Env::new();
    let mut c = e.cmd(
        &f.url,
        Some("xoxp-test"),
        &[
            "reply",
            "https://x.slack.com/archives/C9/p1700000000123456",
            "-",
        ],
    );
    let mut ch = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    ch.stdin.take().unwrap().write_all(b"from stdin\n").unwrap();
    let o = ch.wait_with_output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    let r = f.reqs.lock().unwrap();
    assert!(r[0].body.contains("channel=C9"));
    assert!(r[0].body.contains("thread_ts=1700000000.123456"));
    assert!(r[0].body.contains("from+stdin") || r[0].body.contains("from%20stdin"));
}

#[test]
fn reply_text_dash_reads_stdin() {
    let f = fake(vec![ok(r#"{"ok":true,"ts":"1.2"}"#)]);
    let e = Env::new();
    let mut c = e.cmd(
        &f.url,
        Some("xoxp-test"),
        &["reply", "C9:1.1", "--text", "-"],
    );
    let mut ch = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    ch.stdin.take().unwrap().write_all(b"piped\n").unwrap();
    let o = ch.wait_with_output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    let r = f.reqs.lock().unwrap();
    assert!(r[0].body.contains("text=piped"), "{}", r[0].body);
}

#[test]
fn reply_without_thread_is_usage_error() {
    let f = fake(vec![]);
    let o = Env::new().run(&f, &["reply", "C123", "--text", "x"]);
    assert_eq!(code(&o), 2, "{}", err(&o));
}

#[test]
fn react_strips_colons_and_tolerates_already_reacted() {
    let f = fake(vec![
        ok(r#"{"ok":true}"#),
        ok(r#"{"ok":false,"error":"already_reacted"}"#),
    ]);
    let e = Env::new();
    let o = e.run(&f, &["react", "C123:1700000000.123456", ":eyes:"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let o = e.run(&f, &["react", "C123:1700000000.123456", "eyes"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let r = f.reqs.lock().unwrap();
    assert_eq!(r[0].path, "/api/reactions.add");
    assert!(r[0].body.contains("name=eyes"), "{}", r[0].body);
    assert!(r[0].body.contains("timestamp=1700000000.123456"));
}

#[test]
fn read_channel_two_pages_oldest_first() {
    let f = fake(vec![
        // Slack returns newest first
        ok(
            r#"{"ok":true,"has_more":true,"messages":[{"ts":"1700000003.000000","text":"c"},{"ts":"1700000002.000000","text":"b"}],"response_metadata":{"next_cursor":"CUR2"}}"#,
        ),
        ok(
            r#"{"ok":true,"has_more":false,"messages":[{"ts":"1700000001.000000","text":"a"}],"response_metadata":{"next_cursor":""}}"#,
        ),
    ]);
    let o = Env::new().run(&f, &["read", "C123", "--format", "jsonl"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let texts: Vec<String> = out(&o)
        .lines()
        .map(|l| {
            serde_json::from_str::<serde_json::Value>(l).unwrap()["text"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    assert_eq!(texts, ["a", "b", "c"]);
    let r = f.reqs.lock().unwrap();
    assert_eq!(r.len(), 2);
    assert_eq!(r[0].path, "/api/conversations.history");
    assert!(r[1].body.contains("cursor=CUR2"), "{}", r[1].body);
}

#[test]
fn read_thread_uses_replies_and_limit() {
    let f = fake(vec![ok(
        r#"{"ok":true,"has_more":false,"messages":[{"ts":"1700000000.123456","text":"parent"},{"ts":"1700000001.000000","text":"r1"},{"ts":"1700000002.000000","text":"r2"}]}"#,
    )]);
    let o = Env::new().run(&f, &["read", "C123:1700000000.123456", "--limit", "2"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let n = out(&o).lines().count();
    assert_eq!(n, 2, "{}", out(&o));
    assert!(
        !out(&o).contains("parent") && out(&o).contains("r2"),
        "{}",
        out(&o)
    );
    let r = f.reqs.lock().unwrap();
    assert_eq!(r[0].path, "/api/conversations.replies");
    assert!(r[0].body.contains("ts=1700000000.123456"));
}

#[test]
fn rate_limit_retries_then_succeeds() {
    let f = fake(vec![
        (429, "Retry-After: 1\r\n", "{}".into()),
        ok(r#"{"ok":true,"ts":"5.5"}"#),
    ]);
    let o = Env::new().run(&f, &["reply", "C1:1.1", "--text", "x"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(f.reqs.lock().unwrap().len(), 2);
}

#[test]
fn rate_limit_exhausted_exits_4() {
    let f = fake(vec![
        (429, "Retry-After: 1\r\n", "{}".into()),
        (429, "Retry-After: 1\r\n", "{}".into()),
        (429, "Retry-After: 1\r\n", "{}".into()),
        (429, "Retry-After: 1\r\n", "{}".into()),
    ]);
    let o = Env::new().run(&f, &["reply", "C1:1.1", "--text", "x"]);
    assert_eq!(code(&o), 4, "{}", err(&o));
    assert_eq!(f.reqs.lock().unwrap().len(), 4);
}

#[test]
fn ok_false_reports_slack_error_not_token() {
    let f = fake(vec![ok(r#"{"ok":false,"error":"channel_not_found"}"#)]);
    let o = Env::new().run(&f, &["reply", "C1:1.1", "--text", "x"]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("channel_not_found"), "{}", err(&o));
    assert!(!err(&o).contains("xoxp-test"));
}

#[test]
fn no_token_exits_3() {
    let f = fake(vec![]);
    let o = Env::new()
        .cmd(&f.url, None, &["reply", "C1:1.1", "--text", "x"])
        .output()
        .unwrap();
    assert_eq!(code(&o), 3, "{}", err(&o));
    let o = Env::new()
        .cmd(&f.url, None, &["auth", "status"])
        .output()
        .unwrap();
    assert_eq!(code(&o), 3, "{}", err(&o));
}

#[test]
fn bad_token_prefix_exits_3() {
    let f = fake(vec![]);
    let o = Env::new()
        .cmd(&f.url, Some("xoxb-nope"), &["auth", "status"])
        .output()
        .unwrap();
    assert_eq!(code(&o), 3, "{}", err(&o));
    assert!(!err(&o).contains("xoxb-nope"));
}

#[test]
fn auth_status_prints_json() {
    let f = fake(vec![ok(
        r#"{"ok":true,"user_id":"U1","team_id":"T1","team":"Acme","user":"me"}"#,
    )]);
    let o = Env::new().run(&f, &["auth", "status"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let v: serde_json::Value = serde_json::from_str(out(&o).trim()).unwrap();
    assert_eq!(v["user_id"], "U1");
    assert_eq!(v["team"], "Acme");
    assert!(!out(&o).contains("xoxp-test"));
}

#[test]
fn auth_manifest_lists_scopes() {
    let f = fake(vec![]);
    let o = Env::new().run(&f, &["auth", "manifest"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let v: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
    let s = v.to_string();
    for sc in [
        "chat:write",
        "reactions:write",
        "mpim:history",
        "users:read",
    ] {
        assert!(s.contains(sc), "{sc} missing in {s}");
    }
}

#[test]
fn auth_manifest_is_complete_and_named() {
    let f = fake(vec![]);
    let o = Env::new().run(&f, &["auth", "manifest", "--name", "Ada CLI"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let v: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
    assert_eq!(v["_metadata"]["major_version"], 1);
    assert_eq!(v["display_information"]["name"], "Ada CLI");
    assert!(v["display_information"]["background_color"].is_string());
    assert!(
        v["oauth_config"]["scopes"]["bot"].is_null(),
        "user token only"
    );
    assert_eq!(v["settings"]["is_hosted"], false);

    let o = Env::new().run(&f, &["auth", "manifest", "--link"]);
    let l = out(&o);
    assert!(
        l.trim()
            .starts_with("https://api.slack.com/apps?new_app=1&manifest_json=%7B"),
        "{l}"
    );

    let long = "x".repeat(36);
    let o = Env::new().run(&f, &["auth", "manifest", "--name", &long]);
    assert_eq!(code(&o), 2, "{}", err(&o));
}

#[test]
fn login_stores_token_and_config_then_logout() {
    let f = fake(vec![ok(
        r#"{"ok":true,"user_id":"U7","team_id":"T7","team":"Acme"}"#,
    )]);
    let e = Env::new();
    let mut ch = e
        .cmd(&f.url, None, &["auth", "login"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    ch.stdin
        .take()
        .unwrap()
        .write_all(b"xoxp-pasted\n")
        .unwrap();
    let o = ch.wait_with_output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    let tok = e.tmp.path().join("cfg/magic/slack/token");
    assert_eq!(std::fs::read_to_string(&tok).unwrap().trim(), "xoxp-pasted");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(&tok).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let cfg = std::fs::read_to_string(e.tmp.path().join("cfg/magic/slack.toml")).unwrap();
    assert!(cfg.contains("U7") && cfg.contains("T7"), "{cfg}");
    let o = e.cmd(&f.url, None, &["auth", "logout"]).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(!tok.exists());
}
