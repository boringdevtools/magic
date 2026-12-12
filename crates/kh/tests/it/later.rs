//! `kh later` tests. Owner: B2.

use crate::harness::{Kh, read};

const NOW: &str = "2026-09-23T10:30:00Z";
const NOW_MS: i64 = 1_790_159_400_000;
const LIST: &str = r#"{"items":[
  {"id":"a","url":"https://a.example","name":"A","status":"new","tags":[],"createdAt":1},
  {"id":"b","url":"https://b.example","name":"B","status":"read","tags":[],"createdAt":2}
]}"#;

fn kh() -> Kh {
    let mut kh = Kh::new();
    kh.set("KH_NOW", NOW);
    kh
}

#[test]
fn add_creates_the_file_and_dedupes_by_url_on_github() {
    let kh = kh();
    let r = kh
        .run(&["later", "add", "https://d.example", "--title", " D "])
        .ok()
        .json();
    assert_eq!(r["action"], "later.add");
    assert_eq!(r["path"], ".readitlater.json");
    assert_eq!(r["added"], true);
    assert!(r["commit"].is_string());
    let v: serde_json::Value =
        serde_json::from_str(&kh.gh.file(".readitlater.json").unwrap()).unwrap();
    assert_eq!(v["items"][0]["name"], "D");
    assert_eq!(v["items"][0]["status"], "new");
    assert_eq!(v["items"][0]["createdAt"], NOW_MS);

    let again = kh
        .run(&["later", "add", "https://d.example", "--title", "other"])
        .ok()
        .json();
    assert_eq!(again["added"], false);
    assert_eq!(again["id"], r["id"]);
    assert!(again.get("commit").is_none());
    let v: serde_json::Value =
        serde_json::from_str(&kh.gh.file(".readitlater.json").unwrap()).unwrap();
    assert_eq!(v["items"].as_array().unwrap().len(), 1);
}

#[test]
fn list_read_unread_rm_clear_on_a_local_clone() {
    let mut kh = kh();
    let dir = kh.local();
    kh.set("KH_DIR", dir.to_str().unwrap());
    std::fs::write(dir.join("later.readitlater.json"), LIST).unwrap();

    let all = kh.run(&["later", "list"]).ok().lines();
    assert_eq!(all.len(), 2);
    assert_eq!(all[0]["kind"], "later");
    assert_eq!(all[0]["path"], "later.readitlater.json");
    assert_eq!(all[0]["id"], "a");
    let unread = kh.run(&["later", "list", "--unread"]).ok().lines();
    assert_eq!(unread.len(), 1);

    let r = kh.run(&["later", "read", "a"]).ok().json();
    assert_eq!(r["action"], "later.read");
    assert_eq!(kh.run(&["later", "list", "--unread"]).ok().lines().len(), 0);
    let text = read(&dir.join("later.readitlater.json"));
    assert!(text.contains(&format!("\"updatedAt\": {NOW_MS}")), "{text}");

    kh.run(&["later", "unread", "b"]).ok();
    assert_eq!(kh.run(&["later", "list", "--unread"]).ok().lines().len(), 1);

    kh.run(&["later", "read", "b"]).ok();
    // destructive: needs --yes off a tty
    assert_eq!(kh.run(&["later", "clear", "--read"]).code, 2);
    let c = kh.run(&["--yes", "later", "clear", "--read"]).ok().json();
    assert_eq!(c["removed"], 2);
    assert_eq!(kh.run(&["later", "list"]).ok().lines().len(), 0);
    assert_eq!(kh.run(&["--yes", "later", "rm", "zzz"]).code, 5);
}

#[test]
fn rm_and_clear_all_and_errors() {
    let kh = kh();
    kh.gh.put_file("x.readitlater.json", LIST);
    let r = kh.run(&["--yes", "later", "rm", "a"]).ok().json();
    assert_eq!(r["action"], "later.rm");
    let v: serde_json::Value =
        serde_json::from_str(&kh.gh.file("x.readitlater.json").unwrap()).unwrap();
    assert_eq!(v["items"].as_array().unwrap().len(), 1);
    kh.run(&["--yes", "later", "clear"]).ok();
    let v: serde_json::Value =
        serde_json::from_str(&kh.gh.file("x.readitlater.json").unwrap()).unwrap();
    assert_eq!(v["items"].as_array().unwrap().len(), 0);

    assert_eq!(kh.run(&["later", "add", "javascript:alert(1)"]).code, 6);
    kh.gh.put_file("y.readitlater.json", "{ broken");
    // two files: ambiguous
    assert_eq!(kh.run(&["later", "list"]).code, 2);
    assert_eq!(
        kh.run(&[
            "later",
            "add",
            "https://z.example",
            "--file",
            "y.readitlater.json"
        ])
        .code,
        6
    );
    assert_eq!(kh.run(&["later", "read"]).code, 2);
}
