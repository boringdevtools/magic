//! `kh streams` tests. Owner: B2.

use crate::harness::Kh;

const FILE: &str = r#"{
  "version": 1,
  "updatedAt": "2026-11-02T10:00:00.000Z",
  "streams": [
    {"id":"st_a","name":"Review","createdAt":"T","items":[
      {"id":"it_1","url":"https://github.com/acme/api/pull/412","title":"Fix","addedAt":"T","labels":["api"]},
      {"id":"it_2","url":"https://x.dev/a","title":"Doc","addedAt":"T","labels":[],"doneAt":"T2"},
      {"id":"it_bad","url":"javascript:alert(1)","title":"x","addedAt":"T","labels":[]}
    ]},
    {"id":"st_b","name":"Later","createdAt":"T","items":[]}
  ]
}"#;

#[test]
fn list_and_show_on_github() {
    let kh = Kh::new();
    kh.gh.put_file(".kh/browser.streams.json", FILE);
    let l = kh.run(&["streams", "list"]).ok().lines();
    assert_eq!(l.len(), 2);
    assert_eq!(l[0]["kind"], "stream");
    assert_eq!(l[0]["path"], ".kh/browser.streams.json");
    assert_eq!(l[0]["id"], "st_a");
    assert_eq!(l[0]["items"], 2);
    assert_eq!(l[0]["open"], 1);
    assert_eq!(l[0]["invalid"], 1);

    let s = kh.run(&["streams", "show", "review"]).ok().lines();
    assert_eq!(s.len(), 2);
    assert_eq!(s[0]["kind"], "stream-item");
    assert_eq!(s[0]["ref"], "github-pr");
    assert_eq!(s[0]["key"], "acme/api#412");
    assert_eq!(s[0]["done"], false);
    assert_eq!(s[1]["done"], true);
    assert_eq!(s[1]["ref"], "link");
    let open = kh.run(&["streams", "show", "st_a", "--open"]).ok().lines();
    assert_eq!(open.len(), 1);
    assert_eq!(kh.run(&["streams", "show", "nope"]).code, 5);
}

#[test]
fn local_clone_missing_and_broken_files() {
    let mut kh = Kh::new();
    let dir = kh.local();
    kh.set("KH_DIR", dir.to_str().unwrap());
    assert!(kh.run(&["streams", "list"]).ok().lines().is_empty());
    assert_eq!(kh.run(&["streams", "show", "x"]).code, 5);

    std::fs::write(dir.join(".kh/browser.streams.json"), FILE).unwrap();
    assert_eq!(kh.run(&["streams", "list"]).ok().lines().len(), 2);

    std::fs::write(dir.join("other.json"), r#"{"version":2,"streams":[]}"#).unwrap();
    let r = kh.run(&["streams", "list", "--file", "other.json"]);
    assert_eq!(r.code, 6);
    assert!(
        r.error()["error"]["message"]
            .as_str()
            .unwrap()
            .contains("has version 2")
    );
    std::fs::write(dir.join("junk.json"), "{ nope").unwrap();
    assert_eq!(kh.run(&["streams", "list", "--file", "junk.json"]).code, 6);
}
