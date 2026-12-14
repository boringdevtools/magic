//! `kh prompt` tests. Owner: C2.

use crate::harness::Kh;

const FILE: &str =
    "# Prompts\n\n## Review code #dev #review\n\nLook for bugs.\n\n## Summarise\n\nShort please.\n";

fn kh() -> Kh {
    let kh = Kh::new();
    kh.gh.put_file("ai/useful.prompts.md", FILE);
    kh
}

#[test]
fn list_and_show() {
    let kh = kh();
    let l = kh.run(&["prompt", "list"]).ok().lines();
    assert_eq!(l.len(), 2);
    assert_eq!(
        (l[0]["title"].as_str(), l[0]["path"].as_str()),
        (Some("Review code"), Some("ai/useful.prompts.md"))
    );
    assert_eq!(
        kh.run(&["prompt", "list", "--tag", "review"])
            .ok()
            .lines()
            .len(),
        1
    );
    assert_eq!(
        kh.run(&["prompt", "list", "--file", "other.prompts.md"])
            .ok()
            .lines()
            .len(),
        0
    );
    let s = kh.run(&["prompt", "show", "review CODE"]).ok().json();
    assert_eq!(s["body"], "Look for bugs.");
    assert_eq!(kh.run(&["prompt", "show", "nope"]).code, 5);
}

#[test]
fn add_appends_to_the_only_file_and_refuses_a_duplicate() {
    let kh = kh();
    let o = kh
        .run(&[
            "prompt", "add", "Explain", "Explain", "simply.", "--tag", "teach",
        ])
        .ok()
        .json();
    assert_eq!(
        (o["action"].as_str(), o["path"].as_str()),
        (Some("prompt.add"), Some("ai/useful.prompts.md"))
    );
    let f = kh.gh.file("ai/useful.prompts.md").unwrap();
    assert!(f.contains("## Explain #teach\n\nExplain simply.\n"));
    assert!(f.contains("## Review code #dev #review"));
    assert_eq!(kh.run(&["prompt", "add", "explain", "again"]).code, 4);
    let s = kh
        .run_stdin(
            &["prompt", "add", "From stdin"],
            Some("line one\nline two\n"),
        )
        .ok()
        .json();
    assert_eq!(s["id"], "From stdin");
    assert!(
        kh.gh
            .file("ai/useful.prompts.md")
            .unwrap()
            .contains("line one\nline two")
    );
}

#[test]
fn add_creates_the_default_file_when_there_is_none_and_asks_when_there_are_several() {
    let kh = Kh::new();
    kh.gh.put_file("README.md", "x");
    kh.run(&["prompt", "add", "First", "body"]).ok();
    assert_eq!(
        kh.gh.file("prompts.prompts.md").unwrap(),
        "# Prompts\n\n## First\n\nbody\n"
    );
    kh.gh.put_file("b.prompts.md", "# Prompts\n");
    assert_eq!(kh.run(&["prompt", "add", "Second", "body"]).code, 2);
    kh.run(&["prompt", "add", "Second", "body", "--file", "b.prompts.md"])
        .ok();
}

#[test]
fn rm_removes_one_prompt_after_confirmation() {
    let kh = kh();
    assert_eq!(kh.run(&["prompt", "rm", "Summarise"]).code, 2);
    let o = kh.run(&["prompt", "rm", "summarise", "--yes"]).ok().json();
    assert_eq!(
        (o["action"].as_str(), o["id"].as_str()),
        (Some("prompt.rm"), Some("Summarise"))
    );
    let f = kh.gh.file("ai/useful.prompts.md").unwrap();
    assert!(f.contains("Review code") && !f.contains("Summarise"));
    assert_eq!(kh.run(&["prompt", "rm", "Summarise", "--yes"]).code, 5);
}

#[test]
fn works_on_a_local_clone() {
    let kh = Kh::new();
    let d = kh.local();
    let dir = d.to_str().unwrap();
    kh.run(&["--dir", dir, "prompt", "add", "Local", "text"])
        .ok();
    assert!(
        std::fs::read_to_string(d.join("prompts.prompts.md"))
            .unwrap()
            .contains("## Local")
    );
    assert_eq!(
        kh.run(&["--dir", dir, "prompt", "list"]).ok().lines().len(),
        1
    );
}
