//! `kh bookmark` tests. Owner: B2.

use crate::harness::{Kh, read};

const NOW: &str = "2026-09-23T10:30:00Z";
const ISO: &str = "2026-09-23T10:30:00.000Z";
const PATH: &str = ".kh/browser.bookmarks.json";
const FILE: &str = r#"{"updatedAt":"U","bookmarks":[
  {"id":"a","title":"Alpha","url":"https://a.example/x","tags":["dev"],"createdAt":"c","updatedAt":"u","useCount":3,"lastUsedAt":"l","pinned":false},
  {"id":"b","title":"Beta","url":"https://b.example/","tags":["news"],"createdAt":"c","updatedAt":"u","useCount":1,"lastUsedAt":"","pinned":false},
  {"id":"c","title":"Gamma","url":"https://c.example/","tags":["dev"],"createdAt":"c","updatedAt":"u","useCount":0,"lastUsedAt":"","pinned":false}
]}"#;

fn kh() -> Kh {
    let mut kh = Kh::new();
    kh.set("KH_NOW", NOW);
    kh
}

fn ids(lines: &[serde_json::Value]) -> Vec<&str> {
    lines.iter().map(|l| l["id"].as_str().unwrap()).collect()
}

#[test]
fn add_creates_the_file_and_refuses_duplicates_on_github() {
    let kh = kh();
    let r = kh
        .run(&[
            "bookmark",
            "add",
            "https://Example.com",
            "--title",
            " Ex ",
            "--tag",
            "x",
            "--tag",
            "y",
        ])
        .ok()
        .json();
    assert_eq!(r["action"], "bookmark.add");
    assert_eq!(r["path"], PATH);
    assert!(r["commit"].is_string());
    let v: serde_json::Value = serde_json::from_str(&kh.gh.file(PATH).unwrap()).unwrap();
    let b = &v["bookmarks"][0];
    assert_eq!(b["title"], "Ex");
    assert_eq!(b["url"], "https://example.com/");
    assert_eq!(b["tags"], serde_json::json!(["x", "y"]));
    assert_eq!(b["createdAt"], ISO);
    assert_eq!(v["updatedAt"], ISO);
    assert!(kh.gh.file(PATH).unwrap().ends_with("}\n"));

    let dup = kh.run(&["bookmark", "add", "https://example.com/"]);
    assert_eq!(dup.code, 6);
    assert!(
        dup.error()["error"]["message"]
            .as_str()
            .unwrap()
            .contains("already bookmarked")
    );
    assert_eq!(kh.run(&["bookmark", "add", "javascript:alert(1)"]).code, 6);
}

#[test]
fn list_find_sort_and_edit_on_a_local_clone() {
    let mut kh = kh();
    let dir = kh.local();
    kh.set("KH_DIR", dir.to_str().unwrap());
    std::fs::write(dir.join(PATH), FILE).unwrap();

    let all = kh.run(&["bookmark", "list"]).ok().lines();
    assert_eq!(all[0]["kind"], "bookmark");
    assert_eq!(ids(&all), ["a", "b", "c"]);
    assert_eq!(
        ids(&kh.run(&["bookmark", "list", "--sort", "used"]).ok().lines()),
        ["a", "b", "c"]
    );
    assert_eq!(
        ids(&kh
            .run(&["bookmark", "list", "--sort", "least"])
            .ok()
            .lines()),
        ["c", "b", "a"]
    );
    assert_eq!(
        ids(&kh.run(&["bookmark", "list", "--tag", "dev"]).ok().lines()),
        ["a", "c"]
    );
    assert_eq!(kh.run(&["bookmark", "list", "--sort", "zzz"]).code, 2);
    assert_eq!(
        ids(&kh.run(&["bookmark", "find", "BETA"]).ok().lines()),
        ["b"]
    );
    assert_eq!(
        ids(&kh.run(&["bookmark", "find", "news"]).ok().lines()),
        ["b"]
    );

    kh.run(&["bookmark", "pin", "b"]).ok();
    let b = &kh.run(&["bookmark", "list"]).ok().lines()[1];
    assert_eq!(b["pinned"], true);
    assert_eq!(b["updatedAt"], ISO);
    kh.run(&["bookmark", "unpin", "b"]).ok();

    let u = kh.run(&["bookmark", "used", "c"]).ok().json();
    assert_eq!(u["useCount"], 1);
    let c = &kh.run(&["bookmark", "list"]).ok().lines()[2];
    assert_eq!(c["lastUsedAt"], ISO);

    kh.run(&[
        "bookmark", "update", "a", "--title", "A2", "--tag", "t1", "--tag", "t2",
    ])
    .ok();
    let a = &kh.run(&["bookmark", "list"]).ok().lines()[0];
    assert_eq!(a["title"], "A2");
    assert_eq!(a["url"], "https://a.example/x");
    assert_eq!(a["tags"], serde_json::json!(["t1", "t2"]));
    assert_eq!(a["useCount"], 3);
    kh.run(&[
        "bookmark",
        "update",
        "a",
        "--no-tags",
        "--url",
        "https://z.example",
    ])
    .ok();
    let a = &kh.run(&["bookmark", "list"]).ok().lines()[0];
    assert_eq!(a["tags"], serde_json::json!([]));
    assert_eq!(a["url"], "https://z.example/");
    assert_eq!(
        kh.run(&["bookmark", "update", "a", "--url", "https://b.example"])
            .code,
        6
    );
    assert_eq!(kh.run(&["bookmark", "update", "a"]).code, 2);

    assert_eq!(kh.run(&["bookmark", "rm", "a"]).code, 2);
    kh.run(&["--yes", "bookmark", "rm", "a"]).ok();
    assert_eq!(ids(&kh.run(&["bookmark", "list"]).ok().lines()), ["b", "c"]);
    assert!(!read(&dir.join(PATH)).contains("\"Alpha\""));
}

#[test]
fn errors_and_custom_file() {
    let kh = kh();
    assert_eq!(kh.run(&["bookmark", "pin", "x"]).code, 5);
    assert!(kh.run(&["bookmark", "list"]).ok().lines().is_empty());
    kh.gh.put_file("my.bookmarks.json", FILE);
    assert_eq!(
        kh.run(&["bookmark", "used", "zzz", "--file", "my.bookmarks.json"])
            .code,
        5
    );
    assert_eq!(
        kh.run(&["bookmark", "list", "--file", "my.bookmarks.json"])
            .ok()
            .lines()
            .len(),
        3
    );
    kh.gh.put_file("bad.bookmarks.json", "{ nope");
    assert_eq!(
        kh.run(&[
            "bookmark",
            "add",
            "https://q.example",
            "--file",
            "bad.bookmarks.json"
        ])
        .code,
        6
    );
    assert_eq!(kh.run(&["bookmark", "find"]).code, 2);
}
