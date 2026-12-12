//! `kh dump` tests. Owner: C2.

use crate::harness::Kh;

const NOW: &str = "2026-12-12T10:00:00Z";
const MS: &str = "1797069600000";

fn kh() -> Kh {
    let mut kh = Kh::new();
    kh.set("KH_NOW", NOW);
    kh.gh
        .put_file(".kh/braindumps/100.md", "# Old dump\n\nthoughts\n");
    kh.gh.put_file(".kh/braindumps/200.md", "newer text");
    kh
}

#[test]
fn list_is_newest_first_and_show_reads_the_text() {
    let kh = kh();
    let l = kh.run(&["dump", "list"]).ok().lines();
    let ids: Vec<_> = l.iter().map(|v| v["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["200", "100"]);
    assert_eq!(
        (l[1]["title"].as_str(), l[1]["lines"].as_u64()),
        (Some("Old dump"), Some(3))
    );
    let s = kh.run(&["dump", "show", "100"]).ok().json();
    assert_eq!(s["text"], "# Old dump\n\nthoughts\n");
    assert_eq!(kh.run(&["dump", "show", "999"]).code, 5);
    assert_eq!(kh.run(&["dump", "show", "../x"]).code, 2);
}

#[test]
fn new_is_named_by_the_clock_and_rm_needs_yes() {
    let kh = kh();
    let o = kh
        .run_stdin(&["dump", "new"], Some("fresh thought\n"))
        .ok()
        .json();
    assert_eq!(
        (o["action"].as_str(), o["id"].as_str()),
        (Some("dump.new"), Some(MS))
    );
    assert_eq!(
        kh.gh.file(&format!(".kh/braindumps/{MS}.md")).unwrap(),
        "fresh thought\n"
    );
    assert_eq!(
        kh.run(&["dump", "new", "second"]).code,
        4,
        "same millisecond = conflict, never overwrites"
    );
    assert_eq!(
        kh.run(&["dump", "rm", "100"]).code,
        2,
        "needs --yes without a tty"
    );
    assert!(kh.gh.file(".kh/braindumps/100.md").is_some());
    kh.run(&["dump", "rm", "100", "--yes"]).ok();
    assert!(kh.gh.file(".kh/braindumps/100.md").is_none());
    assert_eq!(kh.run(&["dump", "rm", "100", "--yes"]).code, 5);
}

#[test]
fn promote_makes_an_idea_from_the_first_line_and_keeps_the_dump() {
    let kh = kh();
    let o = kh.run(&["dump", "promote", "100"]).ok().json();
    assert_eq!(
        (o["action"].as_str(), o["id"].as_str(), o["dump"].as_str()),
        (Some("dump.promote"), Some("old-dump"), Some("100"))
    );
    let idea = kh.gh.file(".kh/ideas/old-dump.md").unwrap();
    assert!(idea.contains("title: \"Old dump\"") && idea.contains("Promoted from a braindump."));
    assert!(idea.contains("## Braindump\n\n### Old dump"));
    assert!(kh.gh.file(".kh/braindumps/100.md").is_some());
    assert_eq!(kh.run(&["dump", "promote", "100"]).code, 4, "idea exists");
}

#[test]
fn dry_run_writes_nothing() {
    let kh = kh();
    let head = kh.gh.head();
    kh.run(&["--dry-run", "dump", "promote", "100"]).ok();
    assert_eq!(kh.gh.head(), head);
}
