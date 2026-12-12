//! C1: `kh search` on the fake GitHub and a temp clone.

use crate::harness::Kh;

fn seeded() -> Kh {
    let kh = Kh::new();
    kh.gh.put_file(
        "work.todos.md",
        "- [ ] write foo report #urgent\n::id:: abc12345\n- [ ] other\n",
    );
    kh.gh
        .put_file("notes/foo.md", "# Heading\nnothing here\nthe Foo bar\n");
    kh.gh.put_file("notes/bar.md", "bar only\n");
    kh.gh.put_file("foobar.enc", "foo secret");
    kh.gh.put_file("pic.png", "foo\0binary");
    kh
}

#[test]
fn kind_filter_json() {
    let kh = seeded();
    let l = kh
        .run(&["search", "foo", "--kind", "todo", "--json"])
        .ok()
        .lines();
    assert_eq!(l.len(), 1, "{l:?}");
    let h = &l[0];
    assert_eq!(
        (h["kind"].as_str(), h["path"].as_str()),
        (Some("todo"), Some("work.todos.md"))
    );
    assert_eq!(h["line"], 1);
    assert_eq!(h["id"], "abc12345");
    assert!(h["text"].as_str().unwrap().contains("foo report"));
    assert!(h["score"].as_u64().unwrap() > 0);
}

#[test]
fn names_and_contents_rank_filename_first_and_skip_binaries() {
    let kh = seeded();
    let l = kh.run(&["search", "foo"]).ok().lines();
    let paths: Vec<_> = l
        .iter()
        .map(|h| (h["path"].as_str().unwrap(), h["matched"].as_str().unwrap()))
        .collect();
    assert_eq!(paths[0], ("notes/foo.md", "name"), "{paths:?}");
    assert!(paths.contains(&("notes/foo.md", "content")));
    assert!(paths.contains(&("work.todos.md", "content")));
    assert!(!paths.iter().any(|(p, _)| *p == "pic.png"));
    assert!(
        !paths
            .iter()
            .any(|(p, m)| *p == "foobar.enc" && *m == "content")
    );
    // case-insensitive content hit with its line
    let c = l
        .iter()
        .find(|h| h["path"] == "notes/foo.md" && h["matched"] == "content")
        .unwrap();
    assert_eq!(c["line"], 3);
}

#[test]
fn name_only_regex_and_limit() {
    let kh = seeded();
    let l = kh.run(&["search", "bar", "--name"]).ok().lines();
    assert!(l.iter().all(|h| h["matched"] == "name"));
    assert_eq!(l.len(), 2, "{l:?}");
    let l = kh
        .run(&["search", r"fo+\s+report", "--regex", "--kind", "todo"])
        .ok()
        .lines();
    assert_eq!(l.len(), 1);
    assert_eq!(kh.run(&["search", "(", "--regex"]).code, 2);
    assert_eq!(
        kh.run(&["search", "foo", "--limit", "1"])
            .ok()
            .lines()
            .len(),
        1
    );
    assert_eq!(kh.run(&["search", "zzzz"]).ok().lines().len(), 0);
}

#[test]
fn blobs_are_fetched_once() {
    let kh = seeded();
    kh.run(&["search", "foo"]).ok();
    let first = kh.gh.count("GET", "/repos/me/notes/contents/");
    assert!(first > 0);
    kh.gh.clear_log();
    kh.run(&["search", "foo"]).ok();
    assert_eq!(
        kh.gh.count("GET", "/repos/me/notes/contents/"),
        0,
        "{:?}",
        kh.gh.requests()
    );
    assert!(kh.home.path().join("cache/kaihuman/kh/blobs").is_dir());
}

#[test]
fn remote_uses_code_search() {
    let kh = seeded();
    kh.gh.canned(
        "/search/code",
        200,
        r#"{"items":[{"path":"notes/foo.md","name":"foo.md"}]}"#,
    );
    kh.gh.clear_log();
    let l = kh.run(&["search", "foo", "--remote"]).ok().lines();
    assert_eq!(l.len(), 1);
    assert_eq!(l[0]["path"], "notes/foo.md");
    assert_eq!(kh.gh.count("GET", "/repos/me/notes/contents/"), 0);
}

#[test]
fn local_clone() {
    let kh = Kh::new();
    let d = kh.local();
    std::fs::write(d.join("a.ideas.md"), "x").unwrap();
    std::fs::create_dir_all(d.join(".kh/ideas")).unwrap();
    std::fs::write(
        d.join(".kh/ideas/zebra-idea.md"),
        "---\ntitle: Zebra crossing\nstatus: new\ntags: [animals]\n---\n\nSummary about stripes\n",
    )
    .unwrap();
    let l = kh
        .run(&["--dir", d.to_str().unwrap(), "search", "zebra"])
        .ok()
        .lines();
    assert!(
        l.iter()
            .any(|h| h["kind"] == "idea" && h["path"] == ".kh/ideas/zebra-idea.md"),
        "{l:?}"
    );
    assert_eq!(kh.gh.requests().len(), 0);
}
