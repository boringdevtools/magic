//! `kh log` tests. Owner: C2.

use crate::harness::Kh;

const FILE: &str = "---\n---\n\n# Action Log\n\n- 2026-12-01 08:00:00 Ran #sport\n- 2026-12-10 09:30:00 Wrote docs #work\n";

fn kh() -> Kh {
    let mut kh = Kh::new();
    kh.set("KH_NOW", "2026-12-12T10:00:00Z");
    kh.gh.put_file("me.actionlog.md", FILE);
    kh.gh.put_file(
        ".kh/business/clients/acme/log.actionlog.md",
        "---\n---\n\n# Action Log\n\n- 2026-12-05 12:00:00 Called #call\n",
    );
    kh
}

#[test]
fn list_filters_by_tag_since_file_and_scope() {
    let kh = kh();
    assert_eq!(kh.run(&["log", "list"]).ok().lines().len(), 3);
    let tag = kh.run(&["log", "list", "--tag", "work"]).ok().lines();
    assert_eq!(
        (tag.len(), tag[0]["description"].as_str()),
        (1, Some("Wrote docs #work"))
    );
    assert_eq!(
        kh.run(&["log", "list", "--since", "2026-12-05"])
            .ok()
            .lines()
            .len(),
        2
    );
    assert_eq!(
        kh.run(&["log", "list", "--scope", "business"])
            .ok()
            .lines()
            .len(),
        1
    );
    assert_eq!(
        kh.run(&["log", "list", "--scope", "personal"])
            .ok()
            .lines()
            .len(),
        2
    );
    assert_eq!(
        kh.run(&["log", "list", "--file", "me.actionlog.md"])
            .ok()
            .lines()
            .len(),
        2
    );
    assert_eq!(kh.run(&["log", "list", "--since", "yesterday"]).code, 2);
}

#[test]
fn add_appends_a_stamped_line_with_tags() {
    let kh = kh();
    let o = kh
        .run(&["log", "add", "Read", "a", "book", "--tag", "reading"])
        .ok()
        .json();
    assert_eq!(
        (o["action"].as_str(), o["path"].as_str()),
        (Some("log.add"), Some("me.actionlog.md"))
    );
    let f = kh.gh.file("me.actionlog.md").unwrap();
    assert!(
        f.ends_with("- 2026-12-12 10:00:00 Read a book #reading"),
        "{f}"
    );
    assert!(f.contains("Wrote docs #work\n- 2026-12-12"));
}

#[test]
fn add_for_a_client_writes_the_client_log() {
    let kh = kh();
    let o = kh
        .run(&["log", "add", "Sent offer", "--client", "acme"])
        .ok()
        .json();
    assert_eq!(o["path"], ".kh/business/clients/acme/log.actionlog.md");
    assert!(
        kh.gh
            .file(".kh/business/clients/acme/log.actionlog.md")
            .unwrap()
            .contains("- 2026-12-12 10:00:00 Sent offer")
    );
    assert_eq!(
        kh.run(&[
            "log",
            "add",
            "x",
            "--client",
            "a",
            "--file",
            "b.actionlog.md"
        ])
        .code,
        2
    );
}

#[test]
fn add_creates_the_default_file_and_needs_text() {
    let kh = Kh::new();
    kh.gh.put_file("README.md", "x");
    let mut kh = kh;
    kh.set("KH_NOW", "2026-12-12T10:00:00Z");
    kh.run(&["log", "add", "First"]).ok();
    assert_eq!(
        kh.gh.file("log.actionlog.md").unwrap(),
        "---\n---\n\n# Action Log\n\n- 2026-12-12 10:00:00 First"
    );
    assert_eq!(kh.run(&["log", "add", "  "]).code, 2);
}

#[test]
fn several_personal_logs_need_a_file() {
    let kh = kh();
    kh.gh.put_file("b.actionlog.md", FILE);
    assert_eq!(kh.run(&["log", "add", "x"]).code, 2);
    kh.run(&["log", "add", "x", "--file", "b.actionlog.md"])
        .ok();
}

#[test]
fn works_on_a_local_clone() {
    let mut kh = Kh::new();
    kh.set("KH_NOW", "2026-12-12T10:00:00Z");
    let d = kh.local();
    kh.run(&["--dir", d.to_str().unwrap(), "log", "add", "Local"])
        .ok();
    assert!(
        std::fs::read_to_string(d.join("log.actionlog.md"))
            .unwrap()
            .contains("Local")
    );
}
