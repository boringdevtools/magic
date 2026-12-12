//! `kh idea` tests. Owner: C2.

use crate::harness::Kh;

const SAMPLE: &str = "---
title: Offline sync for the desktop palette
status: exploring
product: kaihuman
tags: [sync]
created: 2026-09-28T11:15+02:00
updated: 2026-10-14T09:30+02:00
---

# Offline sync for the desktop palette

Make the desktop palette work offline.

## Log

- 2026-10-14 09:30 · claude · Compared CRDTs and a queue.

## Challenges

- [x] Works offline?

## Braindump

first thought
";

fn kh() -> Kh {
    let mut kh = Kh::new();
    kh.set("KH_NOW", "2026-10-15T08:05:00+02:00[Europe/Berlin]");
    kh.gh.put_file(".kh/ideas/palette-sync.md", SAMPLE);
    kh.gh.put_file(
        ".kh/ideas/old-one.md",
        "---\ntitle: Old\nstatus: dropped\n---\n\n# Old\n",
    );
    kh
}

fn idea(kh: &Kh, slug: &str) -> String {
    kh.gh.file(&format!(".kh/ideas/{slug}.md")).unwrap()
}

#[test]
fn list_shows_open_ideas_and_all_with_the_flag() {
    let kh = kh();
    let l = kh.run(&["idea", "list"]).ok().lines();
    assert_eq!(l.len(), 1);
    assert_eq!(
        (
            l[0]["id"].as_str(),
            l[0]["status"].as_str(),
            l[0]["activity"].as_str()
        ),
        (Some("palette-sync"), Some("exploring"), Some("hot"))
    );
    assert_eq!(kh.run(&["idea", "list", "--all"]).ok().lines().len(), 2);
    assert_eq!(
        kh.run(&["idea", "list", "--status", "dropped"])
            .ok()
            .lines()[0]["id"],
        "old-one"
    );
    assert_eq!(
        kh.run(&["idea", "list", "--product", "nope"])
            .ok()
            .lines()
            .len(),
        0
    );
    assert_eq!(
        kh.run(&["idea", "list", "--sort", "title"])
            .ok()
            .lines()
            .len(),
        1
    );
    assert_eq!(kh.run(&["idea", "list", "--status", "weird"]).code, 2);
}

#[test]
fn find_and_show() {
    let kh = kh();
    assert_eq!(
        kh.run(&["idea", "find", "palette", "offline"]).ok().lines()[0]["id"],
        "palette-sync"
    );
    let s = kh.run(&["idea", "show", "palette-sync"]).ok().json();
    assert_eq!(s["log"][0]["author"], "claude");
    assert_eq!(s["challenges"][0]["done"], true);
    assert_eq!(s["braindump"], "first thought");
    assert_eq!(kh.run(&["idea", "show", "nope-nope"]).code, 5);
}

#[test]
fn new_creates_once_and_never_overwrites() {
    let kh = kh();
    let o = kh
        .run(&[
            "idea",
            "new",
            "Ideas tools",
            "--product",
            "kaihuman",
            "--tag",
            "mcp",
            "--by",
            "claude",
        ])
        .ok()
        .json();
    assert_eq!(
        (o["action"].as_str(), o["id"].as_str(), o["path"].as_str()),
        (
            Some("idea.new"),
            Some("ideas-tools"),
            Some(".kh/ideas/ideas-tools.md")
        )
    );
    let f = idea(&kh, "ideas-tools");
    assert!(
        f.contains("title: \"Ideas tools\"")
            && f.contains("product: kaihuman")
            && f.contains("tags: [mcp]")
    );
    assert!(f.contains("- 2026-10-15 08:05 · claude · Created."));
    assert_eq!(kh.run(&["idea", "new", "Ideas tools"]).code, 4);
    assert_eq!(kh.run(&["idea", "new", "x", "--id", "Bad Slug"]).code, 6);
    let multi = kh
        .run_stdin(
            &["idea", "new", "--id", "from-stdin"],
            Some("Title line\nmore thoughts\n"),
        )
        .ok()
        .json();
    assert_eq!(multi["id"], "from-stdin");
    assert!(idea(&kh, "from-stdin").contains("## Braindump\n\nTitle line\nmore thoughts"));
}

#[test]
fn log_challenge_dump_summary_and_status_change_only_their_part() {
    let kh = kh();
    kh.run(&[
        "idea",
        "log",
        "palette-sync",
        "Tried",
        "a",
        "queue.",
        "--by",
        "gemini",
    ])
    .ok();
    kh.run(&["idea", "challenge", "palette-sync", "Battery?"])
        .ok();
    kh.run(&["idea", "dump", "palette-sync", "second thought"])
        .ok();
    kh.run(&["idea", "summary", "palette-sync", "Queue writes; no CRDT."])
        .ok();
    let o = kh
        .run(&[
            "idea",
            "status",
            "palette-sync",
            "committed",
            "--reason",
            "Small enough.",
        ])
        .ok()
        .json();
    assert_eq!(
        (o["action"].as_str(), o["status"].as_str()),
        (Some("idea.status"), Some("committed"))
    );
    let s = kh.run(&["idea", "show", "palette-sync"]).ok().json();
    assert_eq!(s["status"], "committed");
    assert_eq!(s["summary"], "Queue writes; no CRDT.");
    assert_eq!(
        s["log"][0]["text"],
        "Status exploring → committed. Small enough."
    );
    assert_eq!(s["log"][1]["text"], "Tried a queue.");
    assert_eq!(s["log"][1]["author"], "gemini");
    assert_eq!(s["challenges"][1]["text"], "Battery?");
    assert_eq!(s["braindump"], "first thought\n\nsecond thought");
    assert_eq!(
        kh.run(&["idea", "status", "palette-sync", "committed"])
            .code,
        6,
        "already committed"
    );
    assert_eq!(kh.run(&["idea", "log", "missing-idea", "x"]).code, 5);
    assert_eq!(
        kh.run(&["idea", "log", "palette-sync", "x", "--by", "Bad Name"])
            .code,
        6
    );
}

const BLOCKS: &str = "Chat summary:

```kh-idea
slug: new
title: Ideas tools in kb-mcp
product: kaihuman
tags: [mcp, ideas]
log: Compared CLI vs MCP.
challenges:
  - Who pushes?
summary: |
  Claude Desktop reads and writes ideas.
```

```kh-idea
slug: palette-sync
status: parked
log: Not now.
```
";

#[test]
fn import_creates_and_updates_from_handoff_blocks_on_stdin() {
    let kh = kh();
    let lines = kh
        .run_stdin(&["idea", "import", "--by", "claude.ai"], Some(BLOCKS))
        .ok()
        .lines();
    assert_eq!(lines.len(), 2);
    assert_eq!(
        (lines[0]["id"].as_str(), lines[0]["created"].as_bool()),
        (Some("ideas-tools-in-kb-mcp"), Some(true))
    );
    assert_eq!(
        (lines[1]["id"].as_str(), lines[1]["created"].as_bool()),
        (Some("palette-sync"), Some(false))
    );
    let new = idea(&kh, "ideas-tools-in-kb-mcp");
    assert!(new.contains("claude.ai · Compared CLI vs MCP.") && new.contains("- [ ] Who pushes?"));
    let upd = kh.run(&["idea", "show", "palette-sync"]).ok().json();
    assert_eq!(upd["status"], "parked");
    assert_eq!(upd["log"][0]["text"], "Not now.");
}

#[test]
fn import_refuses_no_block_and_a_second_new_with_the_same_title() {
    let kh = kh();
    assert_eq!(
        kh.run_stdin(&["idea", "import"], Some("no block here"))
            .code,
        6
    );
    assert_eq!(
        kh.run_stdin(&["idea", "import"], Some("```kh-idea\nstatus: done\n```"))
            .code,
        6
    );
    let block = "```kh-idea\ntitle: Same title\n```\n";
    kh.run_stdin(&["idea", "import"], Some(block)).ok();
    let again = kh.run_stdin(&["idea", "import"], Some(block));
    assert_eq!(again.code, 6, "{again:?}");
    assert!(again.stderr.contains("already exists"));
}

#[test]
fn import_works_on_a_local_clone() {
    let mut kh = Kh::new();
    kh.set("KH_NOW", "2026-10-15T08:05:00+02:00[Europe/Berlin]");
    let d = kh.local();
    let r = kh.run_stdin(
        &["--dir", d.to_str().unwrap(), "idea", "import"],
        Some(BLOCKS),
    );
    // The second block names an idea this clone does not have: it creates it from the hand-off,
    // which has no title, so that block fails and the exit code says so.
    assert_eq!(r.code, 6, "{r:?}");
    assert!(d.join(".kh/ideas/ideas-tools-in-kb-mcp.md").is_file());
}
