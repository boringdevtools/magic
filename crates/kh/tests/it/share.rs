//! `kh share` tests. Owner: E2. A fake share worker (`/api/files`, `/api/events`) on a loopback
//! port, `KH_SHARE_URL` pointing at it; the local backend and the fake GitHub as stores.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use crate::harness::{Kh, TOKEN, read};

const PROFILE: &str = "name: Jana Beispiel\naddress:\n  street: Musterweg 1\n  postcode: \"10115\"\n  city: Berlin\n  country: DE\nvat_id: DE123456789\ncontact:\n  name: Jana Beispiel\n  email: jana@example.com\nbank:\n  iban: DE89370400440532013000\njurisdiction: de\nvat_regime: regular\ncurrency: EUR\nlanguage: de\npayment_terms_days: 14\ndefault_vat_rate: \"19\"\n";
const YAML: &str = ".kh/business/invoices/2026/RE-2026-0001.yaml";
const PDF: &str = ".kh/business/invoices/2026/RE-2026-0001.pdf";
const LINKS: &str = ".kh/business/links.jsonl";
const EVENTS: &str = ".kh/business/events.jsonl";
const FILE_TOKEN: &str = "Tok_en-0123456789abcde";

#[derive(Clone, Debug)]
struct Req {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Req {
    fn header(&self, k: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v.as_str())
    }
}

/// Answers every request from `routes` (method + path prefix -> status, body); logs them.
struct Worker {
    url: String,
    log: Arc<Mutex<Vec<Req>>>,
}

impl Worker {
    fn start(routes: Vec<(&'static str, &'static str, u16, String)>) -> Worker {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let log = Arc::new(Mutex::new(Vec::new()));
        let seen = log.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { continue };
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut line = String::new();
                if r.read_line(&mut line).is_err() {
                    continue;
                }
                let mut parts = line.split_whitespace();
                let method = parts.next().unwrap_or("").to_string();
                let target = parts.next().unwrap_or("").to_string();
                let mut headers = Vec::new();
                loop {
                    let mut h = String::new();
                    r.read_line(&mut h).unwrap();
                    let h = h.trim_end();
                    if h.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':') {
                        headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
                    }
                }
                let len: usize = headers
                    .iter()
                    .find(|(k, _)| k == "content-length")
                    .and_then(|(_, v)| v.parse().ok())
                    .unwrap_or(0);
                let mut body = vec![0u8; len];
                r.read_exact(&mut body).unwrap();
                let req = Req {
                    method: method.clone(),
                    path: target.clone(),
                    headers,
                    body,
                };
                seen.lock().unwrap().push(req);
                let (status, text) = routes
                    .iter()
                    .find(|(m, p, _, _)| *m == method && target.starts_with(p))
                    .map(|(_, _, st, b)| (*st, b.clone()))
                    .unwrap_or((404, r#"{"error":"no route"}"#.into()));
                let _ = write!(
                    s,
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                    text.len()
                );
            }
        });
        Worker { url, log }
    }

    fn reqs(&self) -> Vec<Req> {
        self.log.lock().unwrap().clone()
    }

    fn count(&self, method: &str) -> usize {
        self.reqs().iter().filter(|r| r.method == method).count()
    }
}

fn worker(events: &str) -> Worker {
    Worker::start(vec![
        (
            "POST",
            "/api/files",
            200,
            format!(
                r#"{{"token":"{FILE_TOKEN}","created":"2026-12-12T10:00:00.000Z","expires":null}}"#
            ),
        ),
        ("DELETE", "/api/files/", 204, String::new()),
        (
            "GET",
            "/api/events",
            200,
            format!(r#"{{"events":{events}}}"#),
        ),
        (
            "GET",
            "/api/files",
            200,
            r#"{"files":[],"used":12,"quota":100}"#.to_string(),
        ),
    ])
}

fn local(kh: &mut Kh, w: &Worker) -> std::path::PathBuf {
    let d = kh.local();
    std::fs::create_dir_all(d.join(".kh/business/invoices/2026")).unwrap();
    std::fs::write(d.join(".kh/business/business.yaml"), PROFILE).unwrap();
    std::fs::write(d.join(YAML), "number: RE-2026-0001\n").unwrap();
    std::fs::write(d.join(PDF), b"%PDF-1.7 hello").unwrap();
    kh.cwd = Some(d.clone());
    kh.set("KH_SHARE_URL", &w.url)
        .set("KH_NOW", "2026-12-12T10:00:00Z");
    d
}

fn decrypt(blob: &[u8], key: &str) -> Vec<u8> {
    palette_kaihuman::formats::share_crypto::decrypt_share_blob(blob, key).unwrap()
}

#[test]
fn create_list_revoke_sync_on_a_local_clone() {
    let w = worker(&format!(
        r#"[{{"id":"01M9MV3X806YF7VC8HRZ3TDBE1","token":"{FILE_TOKEN}","label":"RE-2026-0001","at":"2026-12-12T11:00:00.000Z","client":"browser"}}]"#
    ));
    let mut kh = Kh::new();
    let d = local(&mut kh, &w);

    let o = kh
        .run(&["share", "create", "RE-2026-0001", "--expires", "2026-12-31"])
        .ok()
        .json();
    assert_eq!(o["action"], "share.create");
    let url = o["url"].as_str().unwrap();
    let (prefix, key) = url.split_once('#').unwrap();
    assert_eq!(prefix, format!("{}/d/{FILE_TOKEN}", w.url));
    let up = &w.reqs()[0];
    assert_eq!(
        up.header("authorization"),
        Some(&*format!("Bearer {TOKEN}"))
    );
    assert_eq!(up.header("x-kh-label"), Some("RE-2026-0001"));
    assert_eq!(up.header("x-kh-business"), Some("Jana%20Beispiel"));
    assert_eq!(up.header("x-kh-expires"), Some("2026-12-31"));
    assert_eq!(decrypt(&up.body, key), b"%PDF-1.7 hello");
    assert!(!String::from_utf8_lossy(&up.body).contains("PDF"));
    let links = read(&d.join(LINKS));
    assert!(links.contains(url) && links.contains("\"expires\":\"2026-12-31T23:59:59Z\""));

    let l = kh.run(&["share", "list"]).ok().lines();
    assert_eq!((l.len(), l[0]["state"].as_str()), (1, Some("active")));
    let id = l[0]["id"].as_str().unwrap().to_string();

    let s = kh.run(&["share", "sync"]).ok().json();
    assert_eq!(s["added"], 1);
    assert!(read(&d.join(EVENTS)).contains("\"type\":\"downloaded\",\"note\":\"browser\""));
    assert_eq!(kh.run(&["share", "sync"]).ok().json()["added"], 0);

    assert_eq!(kh.run(&["share", "revoke", &id]).code, 2, "needs --yes");
    let r = kh.run(&["share", "revoke", &id, "--yes"]).ok().json();
    assert_eq!(r["revoked"], serde_json::json!([id]));
    assert!(
        w.reqs()
            .iter()
            .any(|q| q.method == "DELETE" && q.path == format!("/api/files/{FILE_TOKEN}"))
    );
    assert_eq!(
        kh.run(&["share", "list"]).ok().lines()[0]["state"],
        "revoked"
    );

    let rem = kh.run(&["share", "list", "--remote"]).ok();
    assert_eq!(rem.stdout, "");
}

#[test]
fn upload_then_failed_commit_revokes_on_github() {
    let w = worker("[]");
    let mut kh = Kh::new();
    kh.set("KH_SHARE_URL", &w.url)
        .set("KH_NOW", "2026-12-12T10:00:00Z");
    kh.gh.put_file(".kh/business/business.yaml", PROFILE);
    kh.gh.put_file(YAML, "number: RE-2026-0001\n");
    kh.gh.put_file(PDF, "%PDF-1.7 hello");
    kh.gh.put_file(LINKS, "");
    for _ in 0..2 {
        kh.gh
            .fail_once("PUT", &format!("/repos/me/notes/contents/{LINKS}"), 409);
    }
    let r = kh.run(&["share", "create", "RE-2026-0001"]);
    assert_eq!(r.code, 4, "{r:?}");
    assert!(
        r.error()["error"]["message"]
            .as_str()
            .unwrap()
            .contains("removed again")
    );
    assert_eq!(w.count("POST"), 1);
    assert_eq!(w.count("DELETE"), 1);
    assert_eq!(kh.gh.file(LINKS).as_deref(), Some(""));

    // the same on a working GitHub: one commit with the link line
    let o = kh.run(&["share", "create", "RE-2026-0001"]).ok().json();
    assert!(
        kh.gh
            .file(LINKS)
            .unwrap()
            .contains(o["url"].as_str().unwrap())
    );
    assert_eq!(w.count("DELETE"), 1);
}

#[test]
fn refusals() {
    let w = worker("[]");
    let mut kh = Kh::new();
    local(&mut kh, &w);
    assert_eq!(kh.run(&["share", "create", "RE-2026-0009"]).code, 5);
    assert_eq!(
        kh.run(&["share", "create", "RE-2026-0001", "--dry-run"])
            .code,
        2
    );
    assert_eq!(kh.run(&["share", "revoke"]).code, 2);
    kh.set("KH_SHARE_URL", "http://example.com");
    assert_eq!(kh.run(&["share", "create", "RE-2026-0001"]).code, 2);
    assert_eq!(w.count("POST"), 0);
}
