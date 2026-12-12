//! `kh wiki` tests. Owner: C2.

use crate::harness::Kh;

fn kh() -> Kh {
    let kh = Kh::new();
    kh.gh.put_file(
        ".kh/wiki/spaced-repetition.md",
        "---\ntitle: Spaced Repetition\ntype: concept\ntags: [learning]\n---\nBody",
    );
    kh.gh.put_file(
        ".kh/wiki/anki.md",
        "---\ntitle: Anki\ntype: entity\n---\nUses [[Spaced Repetition]] and [[Missing]].",
    );
    kh.gh
        .put_file(".kh/wiki/memory.md", "Related: [[spaced-repetition|SRS]]");
    kh.gh.put_file(".kh/wiki/self.md", "[[Spaced Repetition]]");
    kh
}

fn paths(lines: Vec<serde_json::Value>) -> Vec<String> {
    lines
        .iter()
        .map(|v| v["path"].as_str().unwrap_or("-").to_string())
        .collect()
}

#[test]
fn backlinks_lists_the_pages_linking_to_a_page() {
    let kh = kh();
    let l = kh
        .run(&["wiki", "backlinks", "Spaced Repetition"])
        .ok()
        .lines();
    assert_eq!(
        paths(l),
        [".kh/wiki/anki.md", ".kh/wiki/memory.md", ".kh/wiki/self.md"]
    );
    assert_eq!(kh.run(&["wiki", "backlinks", "x"]).code, 5);
}

#[test]
fn links_resolve_or_report_null() {
    let kh = kh();
    let l = kh.run(&["wiki", "links", "anki"]).ok().lines();
    assert_eq!(l.len(), 2);
    assert_eq!(l[0]["path"], ".kh/wiki/spaced-repetition.md");
    assert!(l[1]["path"].is_null());
    assert_eq!(l[1]["target"], "Missing");
}

#[test]
fn list_filters_by_tag_and_type() {
    let kh = kh();
    assert_eq!(paths(kh.run(&["wiki", "list"]).ok().lines()).len(), 4);
    assert_eq!(
        paths(kh.run(&["wiki", "list", "--tag", "learning"]).ok().lines()),
        [".kh/wiki/spaced-repetition.md"]
    );
    assert_eq!(
        paths(kh.run(&["wiki", "list", "--type", "entity"]).ok().lines()),
        [".kh/wiki/anki.md"]
    );
    let first = kh.run(&["wiki", "list", "--type", "concept"]).ok().json();
    assert_eq!(
        (first["title"].as_str(), first["id"].as_str()),
        (Some("Spaced Repetition"), Some("spaced-repetition"))
    );
}

#[test]
fn show_and_resolve() {
    let kh = kh();
    let o = kh.run(&["wiki", "show", "anki"]).ok().json();
    assert!(
        o["content"]
            .as_str()
            .unwrap()
            .contains("Uses [[Spaced Repetition]]")
    );
    let r = kh
        .run(&["wiki", "resolve", "Memory", "--from", ".kh/wiki/anki.md"])
        .ok()
        .json();
    assert_eq!(r["path"], ".kh/wiki/memory.md");
    assert_eq!(kh.run(&["wiki", "resolve", "Nowhere"]).code, 5);
    assert_eq!(kh.run(&["wiki", "show", "Nowhere"]).code, 5);
}

#[test]
fn works_on_a_local_clone() {
    let kh = Kh::new();
    let d = kh.local();
    std::fs::create_dir_all(d.join(".kh/wiki")).unwrap();
    std::fs::write(d.join(".kh/wiki/a.md"), "see [[B]]").unwrap();
    std::fs::write(d.join(".kh/wiki/b.md"), "x").unwrap();
    let l = kh
        .run(&["--dir", d.to_str().unwrap(), "wiki", "backlinks", "b"])
        .ok()
        .lines();
    assert_eq!(paths(l), [".kh/wiki/a.md"]);
}
