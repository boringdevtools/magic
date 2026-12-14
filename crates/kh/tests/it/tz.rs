//! `kh tz` tests. Owner: B2.

use crate::harness::{Kh, read};

const NOW: &str = "2026-09-23T10:30:00Z";

fn kh() -> Kh {
    let mut kh = Kh::new();
    kh.set("KH_NOW", NOW);
    kh
}

#[test]
fn add_list_rm_on_github() {
    let kh = kh();
    kh.gh.put_file("w.timezones.json", "[]");
    let a = kh
        .run(&["tz", "add", "w.timezones.json", "Asia/Kolkata"])
        .ok()
        .json();
    assert_eq!(a["action"], "tz.add");
    assert_eq!(a["added"], true);
    let id = a["id"].as_str().unwrap().to_string();
    assert_eq!(id.len(), 36);

    let again = kh
        .run(&["tz", "add", "w.timezones.json", "asia/kolkata"])
        .ok()
        .json();
    assert_eq!(again["added"], false);
    assert_eq!(again["id"], id.as_str());

    kh.run(&[
        "tz",
        "add",
        "w.timezones.json",
        "Europe/Zurich",
        "--label",
        "Bern",
    ])
    .ok();
    let list = kh.run(&["tz", "list", "w.timezones.json"]).ok().lines();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0]["kind"], "timezone");
    assert_eq!(list[0]["offset"], "+05:30");
    assert_eq!(list[0]["cities"][0], "Mumbai");
    assert_eq!(list[1]["offset"], "+02:00");
    assert_eq!(list[1]["cities"][0], "Bern");

    let r = kh
        .run(&["--yes", "tz", "rm", "w.timezones.json", "Europe/Zurich"])
        .ok()
        .json();
    assert_eq!(r["action"], "tz.rm");
    assert_eq!(
        kh.run(&["tz", "list", "w.timezones.json"])
            .ok()
            .lines()
            .len(),
        1
    );
    assert_eq!(
        kh.run(&["--yes", "tz", "rm", "w.timezones.json", "nope"])
            .code,
        5
    );
}

#[test]
fn now_and_errors_on_a_local_clone() {
    let mut kh = kh();
    let dir = kh.local();
    kh.set("KH_DIR", dir.to_str().unwrap());
    // the file is created by add
    kh.run(&["tz", "add", "new.timezones.json", "America/New_York"])
        .ok();
    assert!(read(&dir.join("new.timezones.json")).contains("\"America/New_York\""));

    let now = kh
        .run(&["tz", "now", "--file", "new.timezones.json", "UTC"])
        .ok()
        .lines();
    assert_eq!(now.len(), 2);
    assert_eq!(now[0]["name"], "UTC");
    assert_eq!(now[0]["time"], "10:30");
    assert_eq!(now[1]["time"], "06:30");
    assert_eq!(now[1]["offset"], "-04:00");
    assert_eq!(now[1]["date"], "Wednesday, Sep 23");
    assert_eq!(now[1]["week"], 39);

    assert_eq!(
        kh.run(&["tz", "add", "new.timezones.json", "Mars/Base"])
            .code,
        6
    );
    assert_eq!(kh.run(&["tz", "list", "missing.timezones.json"]).code, 5);
    assert_eq!(kh.run(&["tz", "now"]).code, 2);
    assert_eq!(kh.run(&["tz", "list"]).code, 2);
}

#[test]
fn broken_json_is_refused_and_bad_entries_do_not_empty_the_list() {
    let kh = kh();
    kh.gh.put_file("b.timezones.json", "{oops");
    assert_eq!(
        kh.run(&["tz", "add", "b.timezones.json", "Asia/Kolkata"])
            .code,
        6
    );
    assert_eq!(
        kh.run(&["--yes", "tz", "rm", "b.timezones.json", "x"]).code,
        6
    );
    assert_eq!(kh.gh.file("b.timezones.json").unwrap(), "{oops");
    let mixed = r#"{"timezones":[{"id":"a","name":"UTC"},{"id":5,"name":[]}]}"#;
    kh.gh.put_file("m.timezones.json", mixed);
    assert_eq!(
        kh.run(&["tz", "list", "m.timezones.json"])
            .ok()
            .lines()
            .len(),
        1
    );
    assert_eq!(
        kh.run(&["tz", "add", "m.timezones.json", "Asia/Kolkata"])
            .code,
        6
    );
    assert_eq!(kh.gh.file("m.timezones.json").unwrap(), mixed);
}
