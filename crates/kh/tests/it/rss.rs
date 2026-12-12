//! `kh rss` tests. Owner: B2.

use std::io::{Read, Write};
use std::net::TcpListener;

use crate::harness::{Kh, read};

const FEED: &str = r#"<?xml version="1.0"?><rss><channel><title>Blog &amp; Co</title>
<item><title>One</title><link>https://x.test/1</link><guid>g-1</guid><description>d &lt;b&gt;1</description></item>
<item><title>Two</title><link>https://x.test/2</link></item></channel></rss>"#;

/// A one-feed HTTP server on 127.0.0.1; answers every request, `/bad` with 500.
fn serve() -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { break };
            let mut buf = [0u8; 2048];
            let n = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let (status, body) = if req.starts_with("GET /bad") {
                ("500 Internal Server Error", "boom")
            } else {
                ("200 OK", FEED)
            };
            let _ = write!(
                s,
                "HTTP/1.1 {status}\r\nContent-Type: application/rss+xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    format!("http://{addr}")
}

#[test]
fn add_list_read_rm_on_github() {
    let kh = Kh::new();
    kh.gh
        .put_file("n.rss.json", r#"{"feedOptions":[],"readLater":[]}"#);
    let a = kh
        .run(&["rss", "add", "n.rss.json", "https://a.test/feed"])
        .ok()
        .json();
    assert_eq!(a["action"], "rss.add");
    assert_eq!(a["added"], true);
    let id = a["id"].as_str().unwrap().to_string();
    let again = kh
        .run(&["rss", "add", "n.rss.json", "https://a.test/feed"])
        .ok()
        .json();
    assert_eq!(again["added"], false);
    assert_eq!(again["id"], id.as_str());
    assert!(again.get("commit").is_none());

    let r = kh.run(&["rss", "read", "n.rss.json", "g-1"]).ok().json();
    assert_eq!(r["changed"], true);
    assert_eq!(r["feed"], id.as_str());
    let r = kh.run(&["rss", "read", "n.rss.json", "g-1"]).ok().json();
    assert_eq!(r["changed"], false);

    let l = kh.run(&["rss", "list", "n.rss.json"]).ok().lines();
    assert_eq!(l.len(), 1);
    assert_eq!(l[0]["kind"], "rss-feed");
    assert_eq!(l[0]["read"], 1);

    assert_eq!(kh.run(&["rss", "rm", "n.rss.json", "x"]).code, 2);
    assert_eq!(
        kh.run(&["--yes", "rss", "rm", "n.rss.json", "nope"]).code,
        5
    );
    kh.run(&["--yes", "rss", "rm", "n.rss.json", "https://a.test/feed"])
        .ok();
    assert!(
        kh.run(&["rss", "list", "n.rss.json"])
            .ok()
            .lines()
            .is_empty()
    );
    assert_eq!(
        kh.run(&["rss", "add", "n.rss.json", "javascript:x"]).code,
        6
    );
}

#[test]
fn fetch_reads_a_local_fixture_server() {
    let base = serve();
    let mut kh = Kh::new();
    let dir = kh.local();
    kh.set("KH_DIR", dir.to_str().unwrap());
    kh.run(&["rss", "add", "f.rss.json", &format!("{base}/feed")])
        .ok();
    assert!(read(&dir.join("f.rss.json")).contains("feedOptions"));

    let items = kh.run(&["rss", "fetch", "f.rss.json"]).ok().lines();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["kind"], "rss-item");
    assert_eq!(items[0]["feed_title"], "Blog & Co");
    assert_eq!(items[0]["id"], "g-1");
    assert_eq!(items[0]["description"], "d 1");
    assert_eq!(items[0]["read"], false);
    assert_eq!(items[1]["id"], "https://x.test/2");

    kh.run(&["rss", "read", "f.rss.json", "g-1"]).ok();
    let unread = kh
        .run(&["rss", "fetch", "f.rss.json", "--unread"])
        .ok()
        .lines();
    assert_eq!(unread.len(), 1);
    assert_eq!(unread[0]["title"], "Two");
    let all = kh.run(&["rss", "fetch", "f.rss.json"]).ok().lines();
    assert_eq!(all[0]["read"], true);
}

#[test]
fn fetch_failures_are_reported_per_feed() {
    let base = serve();
    let mut kh = Kh::new();
    let dir = kh.local();
    kh.set("KH_DIR", dir.to_str().unwrap());
    kh.run(&["rss", "add", "f.rss.json", &format!("{base}/bad")])
        .ok();
    // every feed failing = net error (exit 1)
    let r = kh.run(&["rss", "fetch", "f.rss.json"]);
    assert_eq!(r.code, 1, "{r:?}");
    assert_eq!(r.error()["error"]["code"], "net");
    // one good, one bad: items plus an rss-error line
    kh.run(&["rss", "add", "f.rss.json", &format!("{base}/ok")])
        .ok();
    let l = kh.run(&["rss", "fetch", "f.rss.json"]).ok().lines();
    assert_eq!(l.iter().filter(|v| v["kind"] == "rss-error").count(), 1);
    assert_eq!(l.iter().filter(|v| v["kind"] == "rss-item").count(), 2);
    assert_eq!(kh.run(&["rss", "fetch", "missing.rss.json"]).code, 5);
    assert_eq!(kh.run(&["rss", "read", "f.rss.json", "k"]).code, 2);
}

#[test]
fn broken_json_is_refused_and_unknown_keys_survive() {
    let kh = Kh::new();
    kh.gh.put_file("b.rss.json", "{oops");
    for args in [
        vec!["rss", "add", "b.rss.json", "https://x.test/feed"],
        vec!["--yes", "rss", "rm", "b.rss.json", "k"],
        vec!["rss", "read", "b.rss.json", "k"],
    ] {
        assert_eq!(kh.run(&args).code, 6, "{args:?}");
    }
    assert_eq!(kh.gh.file("b.rss.json").unwrap(), "{oops");
    kh.gh.put_file(
        "k.rss.json",
        r#"{"feedOptions":[],"readLater":[],"theme":"dark"}"#,
    );
    kh.run(&["rss", "add", "k.rss.json", "https://x.test/feed"])
        .ok();
    assert!(kh.gh.file("k.rss.json").unwrap().contains("\"theme\""));
}
