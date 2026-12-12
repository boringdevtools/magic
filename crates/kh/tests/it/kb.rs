//! `kh kb` tests. Owner: C2.

use crate::harness::{Kh, REPO};

const NOW: &str = "2026-12-12T10:00:00Z";
const MS: &str = "1797069600000";

fn kh() -> Kh {
    let mut kh = Kh::new();
    kh.set("KH_NOW", NOW);
    kh.gh.put_file("README.md", "# notes\n");
    kh
}

#[test]
fn setup_check_exits_6_when_files_are_missing_and_writes_nothing() {
    let kh = kh();
    let head = kh.gh.head();
    let r = kh.run(&["kb", "setup", "--check"]);
    assert_eq!(r.code, 6, "{r:?}");
    let o = r.json();
    assert_eq!(o["action"], "kb.check");
    assert_eq!(o["status"], "outdated");
    let files: Vec<&str> = o["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f.as_str().unwrap())
        .collect();
    assert!(files.contains(&".kh/schema.md"));
    assert!(files.contains(&".claude/commands/kb-ingest.md"));
    assert!(files.contains(&".agents/skills/kh-ideas/SKILL.md"));
    assert!(files.contains(&"CLAUDE.md"));
    assert_eq!(kh.gh.head(), head, "check must not write");
    assert_eq!(r.error()["error"]["code"], "invalid");
}

#[test]
fn setup_writes_everything_in_one_commit_then_is_current() {
    let kh = kh();
    let o = kh.run(&["kb", "setup"]).ok().json();
    assert_eq!(o["action"], "kb.setup");
    assert_eq!(
        kh.gh.count("POST", &format!("/repos/{REPO}/git/commits")),
        1
    );
    let files = kh.gh.files();
    assert_eq!(files[".kh/.skill-version"], "1.9.0");
    assert!(files[".kh/schema.md"].starts_with("# Knowledge Base Schema"));
    assert!(files["CLAUDE.md"].contains("<!-- kaihuman:start"));
    assert_eq!(files["AGENTS.md"], files["CLAUDE.md"]);
    assert!(files[".claude/skills/kh-ideas/SKILL.md"].starts_with("---\nname: kh-ideas\n"));
    let c = kh.run(&["kb", "setup", "--check"]).ok().json();
    assert_eq!(c["status"], "current");
    let again = kh.run(&["kb", "setup"]).ok().json();
    assert_eq!(again["files"].as_array().unwrap().len(), 0);
    assert!(again.get("commit").is_none());
}

#[test]
fn setup_keeps_the_users_notes_and_text_around_the_section() {
    let kh = kh();
    kh.gh.put_file("CLAUDE.md", "# Mine\n\nUse pnpm.\n");
    kh.gh.put_file(".kh/schema.md", "my schema");
    kh.run(&["kb", "setup"]).ok();
    let files = kh.gh.files();
    assert_eq!(files[".kh/schema.md"], "my schema");
    assert!(files["CLAUDE.md"].starts_with("# Mine\n\nUse pnpm.\n\n<!-- kaihuman:start"));
}

#[test]
fn setup_works_on_a_local_clone() {
    let kh = kh();
    let d = kh.local();
    let dir = d.to_str().unwrap();
    assert_eq!(kh.run(&["--dir", dir, "kb", "setup", "--check"]).code, 6);
    kh.run(&["--dir", dir, "kb", "setup"]).ok();
    assert!(d.join(".kh/index.kb.md").is_file());
    assert!(d.join(".claude/commands/kb-digest.md").is_file());
    kh.run(&["--dir", dir, "kb", "setup", "--check"]).ok();
}

#[test]
fn add_writes_a_raw_note_named_by_the_clock() {
    let kh = kh();
    let o = kh
        .run_stdin(
            &[
                "kb",
                "add",
                "--title",
                "Spaced Repetition",
                "--tag",
                "learning",
                "Body line.",
            ],
            None,
        )
        .ok()
        .json();
    let path = format!(".kh/raw/{MS}-spaced-repetition.md");
    assert_eq!(
        (o["action"].as_str(), o["path"].as_str()),
        (Some("kb.add"), Some(path.as_str()))
    );
    let f = kh.gh.file(&path).unwrap();
    assert!(f.starts_with("---\ntitle: \"Spaced Repetition\"\nurl: ''\ndate: 2026-12-12\nprocessed: false\ntags: [learning]\n---\n\nBody line."));
}

#[test]
fn add_reads_stdin_and_takes_the_title_from_the_first_line() {
    let d = kh();
    let dir = d.local();
    let r = d
        .run_stdin(
            &["--dir", dir.to_str().unwrap(), "kb", "add"],
            Some("A quote\nsecond line\n"),
        )
        .ok()
        .json();
    assert_eq!(r["title"], "A quote");
    let f = std::fs::read_to_string(dir.join(format!(".kh/raw/{MS}-a-quote.md"))).unwrap();
    assert!(f.contains("title: \"A quote\"") && f.ends_with("A quote\nsecond line\n"));
    assert_eq!(
        d.run_stdin(&["--dir", dir.to_str().unwrap(), "kb", "add"], Some("  \n"))
            .code,
        2
    );
}

#[test]
fn lists_the_four_folders() {
    let kh = kh();
    kh.gh.put_file(".kh/raw/1-a.md", "a");
    kh.gh.put_file(".kh/raw/.gitkeep", "");
    kh.gh.put_file(".kh/raw/processed/2-b.md", "b");
    kh.gh.put_file(".kh/wiki/page.md", "w");
    kh.gh.put_file(".kh/journal/2026-12.md", "j");
    let paths = |d: &str| -> Vec<String> {
        kh.run(&["kb", "list", d])
            .ok()
            .lines()
            .iter()
            .map(|v| v["path"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(paths("raw"), [".kh/raw/1-a.md"]);
    assert_eq!(paths("processed"), [".kh/raw/processed/2-b.md"]);
    assert_eq!(paths("wiki"), [".kh/wiki/page.md"]);
    assert_eq!(paths("journal"), [".kh/journal/2026-12.md"]);
    assert_eq!(kh.run(&["kb", "list", "nope"]).code, 2);
}

#[test]
fn cat_finds_a_page_by_name() {
    let kh = kh();
    kh.gh.put_file(".kh/wiki/anki.md", "# Anki");
    let o = kh.run(&["kb", "cat", "anki"]).ok().json();
    assert_eq!(
        (o["path"].as_str(), o["content"].as_str()),
        (Some(".kh/wiki/anki.md"), Some("# Anki"))
    );
    assert_eq!(kh.run(&["kb", "cat", "nope"]).code, 5);
}

#[test]
fn find_reads_the_index_and_falls_back_to_a_scan() {
    let kh = kh();
    kh.gh.put_file(
        ".kh/wiki/react-hooks.md",
        "---\ntitle: React Hooks\ntype: concept\n---\nuseState",
    );
    kh.gh.put_file(".kh/wiki/other.md", "nothing here");
    let scan = kh.run(&["kb", "find", "hooks"]).ok().lines();
    assert_eq!(
        (
            scan.len(),
            scan[0]["source"].as_str(),
            scan[0]["title"].as_str()
        ),
        (1, Some("scan"), Some("React Hooks"))
    );
    kh.gh.put_file(
        ".kh/search.kb.json",
        r#"{"version":"1","pages":{"react-hooks.md":{"title":"React Hooks","type":"concept","tags":[]}},"index":{"usestate":["react-hooks.md"]}}"#,
    );
    let hits = kh.run(&["kb", "find", "useState"]).ok().lines();
    assert_eq!(hits.len(), 1);
    assert_eq!(
        (hits[0]["source"].as_str(), hits[0]["path"].as_str()),
        (Some("index"), Some(".kh/wiki/react-hooks.md"))
    );
}
