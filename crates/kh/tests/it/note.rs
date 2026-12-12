//! C1: `kh note` (quick notes at the top of `<app>/dump.md`).

use crate::harness::{Kh, read};

#[test]
fn add_prepends_a_dated_line() {
    let mut kh = Kh::new();
    kh.set("KH_NOW", "2026-03-04T10:00:00+00:00[UTC]");
    kh.gh.put_file(".kh/x.md", "x");
    let o = kh.run(&["note", "add", "buy", "milk"]).ok().json();
    assert_eq!(
        (o["action"].as_str(), o["path"].as_str()),
        (Some("note.add"), Some(".kh/dump.md"))
    );
    assert_eq!(
        kh.gh.file(".kh/dump.md").unwrap(),
        "- 2026-03-04 buy milk\n"
    );
    kh.set("KH_NOW", "2026-03-05T10:00:00Z");
    kh.run(&["note", "add", "second"]).ok();
    assert_eq!(
        kh.gh.file(".kh/dump.md").unwrap(),
        "- 2026-03-05 second\n- 2026-03-04 buy milk\n"
    );
    let l = kh.run(&["note", "list"]).ok().lines();
    assert_eq!(l.len(), 2);
    assert_eq!(
        (l[0]["date"].as_str(), l[0]["text"].as_str()),
        (Some("2026-03-05"), Some("second"))
    );
    assert_eq!(l[1]["line"], 2);
    assert_eq!(
        kh.run(&["note", "list", "--limit", "1"]).ok().lines().len(),
        1
    );
}

#[test]
fn empty_text_is_usage_and_legacy_folder_is_kept() {
    let kh = Kh::new();
    assert_eq!(kh.run(&["note", "add", "  "]).code, 2);
    kh.gh.put_file(".lifeos/old.md", "x");
    kh.run(&["note", "add", "hi"]).ok();
    assert!(kh.gh.file(".lifeos/dump.md").unwrap().ends_with(" hi\n"));
}

#[test]
fn local_clone() {
    let mut kh = Kh::new();
    kh.set("KH_NOW", "2026-03-04T10:00:00Z");
    let d = kh.local();
    std::fs::write(d.join(".kh/dump.md"), "- 2026-01-01 old\n").unwrap();
    kh.run(&["--dir", d.to_str().unwrap(), "note", "add", "new"])
        .ok();
    assert_eq!(
        read(&d.join(".kh/dump.md")),
        "- 2026-03-04 new\n- 2026-01-01 old\n"
    );
}
