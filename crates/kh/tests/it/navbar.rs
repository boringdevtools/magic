//! `kh navbar` tests. Owner: B2.

use crate::harness::{Kh, read};

const CFG_PATH: &str = ".kh/.dashboard.config.json";

#[test]
fn default_navbar_without_business() {
    let kh = Kh::new();
    let o = kh.run(&["navbar", "show"]).ok().json();
    assert_eq!(
        o["items"],
        serde_json::json!(["dashboard", "files", "board", "ideas", "shortcuts"])
    );
    assert_eq!(o["default"], true);
    // `kh navbar` alone is `show`.
    assert_eq!(kh.run(&["navbar"]).ok().json()["items"], o["items"]);
}

#[test]
fn default_navbar_adds_business_when_enabled() {
    let kh = Kh::new();
    kh.gh.put_file(".kh/business/business.yaml", "name: x\n");
    let o = kh.run(&["navbar", "show"]).ok().json();
    assert_eq!(o["items"][5], "business");
    assert_eq!(o["items"].as_array().unwrap().len(), 6);
}

#[test]
fn set_writes_the_key_and_keeps_the_rest_on_github() {
    let kh = Kh::new();
    kh.gh.put_file(
        CFG_PATH,
        r#"{"version":1,"dashboards":[{"id":"a","name":"A"}],"entries":[],"files":{}}"#,
    );
    let o = kh
        .run(&["navbar", "set", "wiki", "files", "actionLog"])
        .ok()
        .json();
    assert_eq!(o["action"], "navbar.set");
    assert!(o["commit"].is_string());
    let text = kh.gh.file(CFG_PATH).unwrap();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        v["navbar"],
        serde_json::json!(["wiki", "files", "actionLog"])
    );
    assert_eq!(v["dashboards"][0]["id"], "a");
    let shown = kh.run(&["navbar", "show"]).ok().json();
    assert_eq!(shown["default"], false);
    assert_eq!(shown["items"][0], "wiki");
}

#[test]
fn set_validates_and_creates_the_file_locally() {
    let mut kh = Kh::new();
    let dir = kh.local();
    kh.set("KH_DIR", dir.to_str().unwrap());
    assert_eq!(kh.run(&["navbar", "set", "nope"]).code, 2);
    assert_eq!(kh.run(&["navbar", "set", "files", "files"]).code, 6);
    assert_eq!(kh.run(&["navbar", "set"]).code, 2);
    kh.run(&["navbar", "set", "board"]).ok();
    assert!(read(&dir.join(CFG_PATH)).contains("\"navbar\": [\n    \"board\"\n  ]"));
    std::fs::write(dir.join(CFG_PATH), "[1]").unwrap();
    assert_eq!(kh.run(&["navbar", "set", "board"]).code, 6);
}
