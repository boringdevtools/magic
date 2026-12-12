//! `gh::client` against the fake GitHub (T4.1).

use palette_kaihuman::gh::client::{Client, Delete, Got, Put, Read, WorkFilter};

use crate::fake_github::{FakeGithub, blob_sha, query_param};
use crate::harness::{REPO, TOKEN};

fn setup() -> (FakeGithub, Client) {
    let gh = FakeGithub::start(REPO, TOKEN);
    let c = Client::new(&gh.api(), TOKEN, REPO);
    (gh, c)
}

#[test]
fn read_sends_auth_accept_and_honours_etags() {
    let (gh, c) = setup();
    let sha = gh.put_file("notes/a b#1.md", "äpple\n".repeat(30).as_str());
    let Read::Found {
        content,
        sha: got,
        etag,
    } = c.read("notes/a b#1.md", None).unwrap()
    else {
        panic!("not found")
    };
    assert_eq!(content, "äpple\n".repeat(30));
    assert_eq!(got, sha);
    let etag = etag.expect("etag");
    assert_eq!(
        c.read("notes/a b#1.md", Some(&etag)).unwrap(),
        Read::NotModified
    );
    assert_eq!(c.read("missing.md", None).unwrap(), Read::Missing);
    let r = &gh.requests()[0];
    assert_eq!(r.header("authorization"), Some("Bearer t0k"));
    assert_eq!(r.header("accept"), Some("application/vnd.github+json"));
    assert_eq!(r.header("user-agent"), Some("kaihuman-palette"));
    assert_eq!(r.path, "/repos/o/r/contents/notes/a b#1.md");
    assert_eq!(
        gh.requests()[1].header("if-none-match"),
        Some(etag.as_str())
    );
}

#[test]
fn errors_are_messages_not_panics() {
    let (gh, c) = setup();
    gh.fail_once("GET", "/repos/o/r/contents/x.md", 500);
    assert_eq!(
        c.read("x.md", None).unwrap_err(),
        "Failed to read x.md: 500"
    );
    let bad = Client::new(&gh.api(), "wrong", REPO);
    assert_eq!(
        bad.can_read_repo().unwrap_err(),
        "GitHub rejected the token"
    );
    let gone = Client::new("http://127.0.0.1:1", TOKEN, REPO);
    assert!(
        gone.read("x.md", None)
            .unwrap_err()
            .starts_with("Could not reach GitHub")
    );
}

#[test]
fn put_and_delete_follow_shas() {
    let (gh, c) = setup();
    let Put::Written { sha: s1 } = c.put("d/1.md", "one", None, "m").unwrap() else {
        panic!()
    };
    assert_eq!(s1, blob_sha("one"));
    // Creating over an existing file without a sha: rejected (422).
    assert_eq!(c.put("d/1.md", "x", None, "m").unwrap(), Put::Rejected);
    // Stale sha: rejected (409).
    assert_eq!(
        c.put("d/1.md", "x", Some("old"), "m").unwrap(),
        Put::Rejected
    );
    let Put::Written { sha: s2 } = c.put("d/1.md", "two", Some(&s1), "m").unwrap() else {
        panic!()
    };
    assert_eq!(gh.file("d/1.md").as_deref(), Some("two"));
    let put = gh
        .requests()
        .into_iter()
        .find(|r| r.method == "PUT")
        .unwrap();
    assert_eq!(put.json()["message"], "m");
    assert!(put.json().get("sha").is_none());
    assert_eq!(c.delete("d/1.md", &s1, "rm").unwrap(), Delete::Rejected);
    assert_eq!(c.delete("d/1.md", &s2, "rm").unwrap(), Delete::Deleted);
    assert_eq!(c.delete("d/1.md", &s2, "rm").unwrap(), Delete::Missing);
    assert!(gh.file("d/1.md").is_none());
}

#[test]
fn write_and_add_lines() {
    let (gh, c) = setup();
    c.add_lines("t.todos.md", "- a", true).unwrap();
    c.add_lines("t.todos.md", "- b", true).unwrap();
    c.add_lines("t.todos.md", "- z", false).unwrap();
    assert_eq!(gh.file("t.todos.md").as_deref(), Some("- b\n\n- a\n\n- z"));
    assert_eq!(
        c.write("t.todos.md", "x", Some("stale"), "m").unwrap_err(),
        "t.todos.md changed since it was read: try again"
    );
    assert_eq!(
        c.write("t.todos.md", "x", None, "m").unwrap_err(),
        "t.todos.md already exists"
    );
}

#[test]
fn folder_tree_and_repo() {
    let (gh, c) = setup();
    assert!(c.tree().unwrap().is_empty(), "empty repo has no HEAD");
    assert!(c.folder(".kh/ideas").unwrap().is_empty());
    gh.put_file(".kh/ideas/ab.md", "A");
    gh.put_file(".kh/ideas/old/x.md", "X");
    gh.put_file("README.md", "r");
    let f = c.folder(".kh/ideas").unwrap();
    let names: Vec<_> = f
        .iter()
        .map(|e| (e.name.as_str(), e.kind.as_str()))
        .collect();
    assert_eq!(names, [("ab.md", "file"), ("old", "dir")]);
    assert_eq!(f[0].sha, blob_sha("A"));
    let blobs: Vec<_> = c
        .tree()
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == "blob")
        .map(|e| e.path)
        .collect();
    assert_eq!(
        blobs,
        [".kh/ideas/ab.md", ".kh/ideas/old/x.md", "README.md"]
    );
    c.can_read_repo().unwrap();
    let other = Client::new(&gh.api(), TOKEN, "o/other");
    assert_eq!(
        other.can_read_repo().unwrap_err(),
        "o/other does not exist or the token cannot see it"
    );
}

#[test]
fn searches_and_user_repos() {
    let (gh, c) = setup();
    gh.canned(
        "/search/code",
        200,
        r#"{"items":[{"path":"notes/a b.md","name":"a b.md"}]}"#,
    );
    let hits = c.search("needle x").unwrap();
    assert_eq!(hits[0].path, "notes/a b.md");
    assert_eq!(
        hits[0].url,
        "https://app.kaihuman.com/files/notes/a%20b.md?repo=o%2Fr"
    );
    let r = gh.requests().pop().unwrap();
    assert_eq!(
        query_param(&r.query, "q").as_deref(),
        Some("needle x repo:o/r")
    );
    assert_eq!(query_param(&r.query, "per_page").as_deref(), Some("10"));

    gh.canned(
        "/search/issues",
        200,
        r#"{"items":[{"number":7,"title":"T","html_url":"https://github.com/o/r/pull/7",
            "repository_url":"https://api.github.com/repos/o/r","updated_at":"2026-01-01T00:00:00Z",
            "pull_request":{}}]}"#,
    );
    let w = c.work(WorkFilter::ReviewRequested).unwrap();
    assert_eq!(
        (w[0].repo.as_str(), w[0].number, w[0].pull_request),
        ("o/r", 7, true)
    );
    let r = gh.requests().pop().unwrap();
    assert_eq!(
        query_param(&r.query, "q").as_deref(),
        Some(WorkFilter::ReviewRequested.query())
    );
    assert_eq!(query_param(&r.query, "sort").as_deref(), Some("updated"));

    gh.canned("/search/code", 403, "{}");
    assert!(c.search("x").unwrap_err().contains("rate limited"));

    gh.canned(
        "/user/repos",
        200,
        r#"[{"full_name":"o/r","description":"d"},{"full_name":"o/s"}]"#,
    );
    let repos = c.user_repos().unwrap();
    assert_eq!(repos[1].full_name, "o/s");
    let r = gh.requests().pop().unwrap();
    assert_eq!(query_param(&r.query, "sort").as_deref(), Some("pushed"));
}

#[test]
fn generic_get_with_etag() {
    let (gh, c) = setup();
    gh.canned("/user", 200, r#"{"login":"me"}"#);
    let Got::Found { body, .. } = c.get("/user", None).unwrap() else {
        panic!()
    };
    assert!(body.contains("me"));
    assert_eq!(c.get("/nope", None).unwrap(), Got::Missing);
}
