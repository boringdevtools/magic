//! `kh settings` tests. Owner: B2.

use crate::harness::{Kh, read};

const PATH: &str = ".kh/command-palette.settings.json";
const FILE: &str = r#"{"searchEngines":[{"name":"Mine","url":"https://m.test/?q={query}","params":[]}],"tools":[{"prefix":"j","name":"Kibana","url":"https://k.test/?q={query}","params":[]}]}"#;

fn github() -> Kh {
    let kh = Kh::new();
    kh.gh.put_file(PATH, FILE);
    kh
}

fn saved(kh: &Kh) -> serde_json::Value {
    serde_json::from_str(&kh.gh.file(PATH).unwrap()).unwrap()
}

#[test]
fn show_reads_the_file_and_defaults_without_one() {
    let o = github().run(&["settings", "show"]).ok().json();
    assert_eq!(o["exists"], true);
    assert_eq!(o["searchEngines"][0]["name"], "Mine");
    assert!(o["assistants"].is_null());
    assert_eq!(o["problems"].as_array().unwrap().len(), 0);
    let none = Kh::new().run(&["settings", "show"]).ok().json();
    assert_eq!(none["exists"], false);
    assert_eq!(none["tools"][0]["prefix"], "l");
}

#[test]
fn engine_add_move_rm_keep_other_lists_absent() {
    let kh = github();
    let o = kh
        .run(&[
            "settings",
            "engine",
            "add",
            "Two",
            "https://t.test/?q={query}",
            "--param",
            "a=b",
        ])
        .ok()
        .json();
    assert_eq!(o["action"], "settings.engine.add");
    assert!(o["commit"].is_string());
    kh.run(&["settings", "engine", "move", "two", "0"]).ok();
    let v = saved(&kh);
    assert_eq!(v["searchEngines"][0]["name"], "Two");
    assert_eq!(v["searchEngines"][0]["params"][0]["key"], "a");
    assert!(v.get("assistants").is_none());
    kh.run(&["settings", "engine", "rm", "Mine"]).ok();
    assert_eq!(saved(&kh)["searchEngines"].as_array().unwrap().len(), 1);
    assert_eq!(kh.run(&["settings", "engine", "rm", "Mine"]).code, 5);
    assert_eq!(kh.run(&["settings", "assistant", "rm", "x"]).code, 5);
}

#[test]
fn assistant_add_creates_the_list() {
    let kh = github();
    kh.run(&[
        "settings",
        "assistant",
        "add",
        "Ask",
        "https://a.test/?q={query}",
    ])
    .ok();
    assert_eq!(saved(&kh)["assistants"][0]["name"], "Ask");
    assert_eq!(
        kh.run(&["settings", "assistant", "add", "Bad", "ftp://x"])
            .code,
        6
    );
}

#[test]
fn tools_add_move_rm_and_validation() {
    let kh = github();
    kh.run(&[
        "settings",
        "tool",
        "add",
        "z",
        "Kibana 2",
        "https://k2.test/{query}",
        "--description",
        "d",
    ])
    .ok();
    kh.run(&["settings", "tool", "move", "z", "0"]).ok();
    let v = saved(&kh);
    assert_eq!(v["tools"][0]["prefix"], "z");
    assert_eq!(v["tools"][0]["description"], "d");
    assert_eq!(
        kh.run(&["settings", "tool", "add", "j", "Dup", "https://x.test"])
            .code,
        6
    );
    assert_eq!(
        kh.run(&["settings", "tool", "add", "t", "Own", "https://x.test"])
            .code,
        6
    );
    kh.run(&["settings", "tool", "rm", "j"]).ok();
    assert_eq!(saved(&kh)["tools"].as_array().unwrap().len(), 1);
    assert_eq!(kh.run(&["settings", "tool", "rm", "zz"]).code, 5);
    assert_eq!(kh.run(&["settings", "tool", "move", "z"]).code, 2);
}

#[test]
fn check_exits_6_on_problems() {
    let kh = Kh::new();
    kh.gh.put_file(
        PATH,
        r#"{"tools":[{"prefix":"t","name":"Own","url":"https://x.test","params":[]},{"prefix":"j","name":"Ok","url":"https://x.test","params":[]}]}"#,
    );
    let r = kh.run(&["settings", "check"]);
    assert_eq!(r.code, 6);
    let o: serde_json::Value = serde_json::from_str(r.stdout.lines().next().unwrap()).unwrap();
    assert_eq!(o["ok"], false);
    assert_eq!(
        o["problems"][0],
        "Own: >t is one of the palette’s own prefixes"
    );
    assert_eq!(github().run(&["settings", "check"]).ok().json()["ok"], true);
    assert_eq!(
        Kh::new().run(&["settings", "check"]).ok().json()["ok"],
        true
    );
}

#[test]
fn local_creates_the_file_and_refuses_broken_json() {
    let mut kh = Kh::new();
    let dir = kh.local();
    kh.set("KH_DIR", dir.to_str().unwrap());
    kh.run(&[
        "settings",
        "tool",
        "add",
        "z",
        "K",
        "https://k.test/{query}",
    ])
    .ok();
    let text = read(&dir.join(PATH));
    assert!(text.ends_with("}\n"));
    assert!(text.contains("\"prefix\": \"l\"") && text.contains("\"prefix\": \"z\""));
    assert!(!text.contains("searchEngines"));
    kh.run(&["--dry-run", "settings", "tool", "rm", "z"]).ok();
    assert_eq!(read(&dir.join(PATH)), text);
    std::fs::write(dir.join(PATH), "{nope").unwrap();
    assert_eq!(kh.run(&["settings", "tool", "rm", "l"]).code, 6);
    assert_eq!(read(&dir.join(PATH)), "{nope");
    assert_eq!(kh.run(&["settings", "check"]).code, 6);
}

#[test]
fn non_object_json_is_refused_and_unknown_keys_survive() {
    let kh = Kh::new();
    kh.gh.put_file(PATH, "[1]");
    assert_eq!(kh.run(&["settings", "tool", "rm", "l"]).code, 6);
    assert_eq!(kh.gh.file(PATH).unwrap(), "[1]");
    kh.gh.put_file(PATH, r#"{"theme":"x","tools":[]}"#);
    kh.run(&[
        "settings",
        "tool",
        "add",
        "z",
        "K",
        "https://k.test/{query}",
    ])
    .ok();
    assert_eq!(saved(&kh)["theme"], "x");
}
