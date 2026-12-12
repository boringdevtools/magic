//! kh T0: the GitHub store against the fake server (single PUT, multi-file git-data commit,
//! conflict retry, conflict twice).

use palette_kaihuman::gh::client::Client;
use palette_kaihuman::store::gh::GhStore;
use palette_kaihuman::store::{Base, Change, Store};

use crate::fake_github::{FakeGithub, blob_sha};

const REPO: &str = "me/notes";

fn setup() -> (FakeGithub, GhStore) {
    let gh = FakeGithub::start(REPO, "tok");
    let store = GhStore::new(Client::new(&gh.api(), "tok", REPO));
    (gh, store)
}

fn append(old: Option<&[u8]>) -> Result<Vec<u8>, palette_kaihuman::error::KhError> {
    let mut v = old.unwrap_or_default().to_vec();
    v.extend_from_slice(b"+");
    Ok(v)
}

#[test]
fn tree_and_read() {
    let (gh, s) = setup();
    assert!(s.tree().unwrap().is_empty(), "empty repo");
    gh.put_file("b/x.md", "hello");
    gh.put_file("a.md", "1");
    let t = s.tree().unwrap();
    let paths: Vec<_> = t.iter().map(|e| (e.path.as_str(), e.size)).collect();
    assert_eq!(paths, [("a.md", 1), ("b/x.md", 5)]);
    let f = s.read("b/x.md").unwrap().unwrap();
    assert_eq!(
        (f.text().unwrap(), f.sha.as_str()),
        ("hello", blob_sha("hello").as_str())
    );
    assert!(s.read("nope.md").unwrap().is_none());
}

#[test]
fn single_file_is_one_contents_put() {
    let (gh, s) = setup();
    gh.put_file("a.md", "x");
    gh.clear_log();
    let c = s.edit("a.md", "kh: test", &append).unwrap();
    assert_eq!(gh.file("a.md").unwrap(), "x+");
    assert_eq!(c.sha.as_deref(), Some(gh.head().as_str()));
    assert_eq!(gh.count("PUT", "/repos/me/notes/contents/"), 1);
    assert_eq!(gh.count("POST", "/repos/me/notes/git/"), 0);
    let put = gh
        .requests()
        .into_iter()
        .find(|r| r.method == "PUT")
        .unwrap();
    assert_eq!(put.json()["message"], "kh: test");
    assert_eq!(put.json()["sha"], blob_sha("x"));
}

#[test]
fn two_files_are_one_git_data_commit() {
    let (gh, s) = setup();
    gh.put_file("a.md", "1");
    gh.put_file("keep.md", "k");
    gh.clear_log();
    let c = s
        .edit_many(&["a.md"], "kh: file mv a.md b.md", &|f| {
            let body = f[0].as_ref().unwrap().bytes.clone();
            Ok(vec![("a.md".into(), None), ("b.md".into(), Some(body))])
        })
        .unwrap();
    assert_eq!(c.paths, ["a.md", "b.md"]);
    assert_eq!(c.sha.as_deref(), Some(gh.head().as_str()));
    let files: Vec<_> = gh.files().into_iter().collect();
    assert_eq!(
        files,
        [("b.md".into(), "1".into()), ("keep.md".into(), "k".into())]
    );
    assert_eq!(gh.count("PATCH", "/repos/me/notes/git/refs/heads/main"), 1);
    assert_eq!(gh.count("PUT", "/repos/me/notes/contents/"), 0);
    let tree = gh
        .requests()
        .into_iter()
        .find(|r| r.method == "POST" && r.path.ends_with("/git/trees"))
        .unwrap();
    assert_eq!(tree.json()["tree"][0]["sha"], serde_json::Value::Null);
    let patch = gh
        .requests()
        .into_iter()
        .find(|r| r.method == "PATCH")
        .unwrap();
    assert_eq!(patch.json()["force"], false);
}

#[test]
fn a_stale_single_put_is_retried_once_on_fresh_content() {
    let (gh, s) = setup();
    gh.put_file("a.md", "x");
    gh.fail_once("PUT", "/repos/me/notes/contents/a.md", 409);
    s.edit("a.md", "m", &append).unwrap();
    assert_eq!(gh.file("a.md").unwrap(), "x+");
    assert_eq!(gh.count("PUT", "/repos/me/notes/contents/a.md"), 2);
}

#[test]
fn conflict_twice_is_exit_4() {
    let (gh, s) = setup();
    gh.put_file("a.md", "x");
    gh.fail_once("PUT", "/repos/me/notes/contents/a.md", 409);
    gh.fail_once("PUT", "/repos/me/notes/contents/a.md", 409);
    let e = s.edit("a.md", "m", &append).unwrap_err();
    assert_eq!((e.code(), e.exit_code()), ("conflict", 4));
    assert_eq!(gh.file("a.md").unwrap(), "x");
}

#[test]
fn a_moved_branch_fails_the_ref_update_and_is_retried() {
    let (gh, s) = setup();
    gh.put_file("a.md", "1");
    gh.put_file("b.md", "2");
    gh.fail_once("PATCH", "/repos/me/notes/git/refs/heads/main", 422);
    let both = |f: &[Option<palette_kaihuman::store::File>]| {
        Ok(f.iter()
            .zip(["a.md", "b.md"])
            .map(|(f, p)| {
                let mut b = f.as_ref().unwrap().bytes.clone();
                b.push(b'!');
                (p.to_string(), Some(b))
            })
            .collect())
    };
    s.edit_many(&["a.md", "b.md"], "m", &both).unwrap();
    assert_eq!(
        (gh.file("a.md").unwrap(), gh.file("b.md").unwrap()),
        ("1!".into(), "2!".into())
    );
    assert_eq!(gh.count("PATCH", "/repos/me/notes/git/refs/heads/main"), 2);
}

#[test]
fn a_stale_base_in_a_batch_writes_nothing() {
    let (gh, s) = setup();
    gh.put_file("a.md", "1");
    let changes = [
        Change::put("a.md", "2", Base::Sha("stale".into())),
        Change::put("b.md", "3", Base::Absent),
    ];
    assert_eq!(s.commit(&changes, "m").unwrap_err().code(), "conflict");
    assert_eq!(gh.count("POST", "/repos/me/notes/git/"), 0);
    assert_eq!(gh.file("b.md"), None);
}

#[test]
fn bad_token_is_auth() {
    let gh = FakeGithub::start(REPO, "tok");
    let s = GhStore::new(Client::new(&gh.api(), "wrong", REPO));
    assert_eq!(s.tree().unwrap_err().exit_code(), 3);
    assert_eq!(s.read("a").unwrap_err().code(), "auth");
}

#[test]
fn a_batch_into_an_empty_repo_is_invalid_not_a_conflict() {
    let (_gh, s) = setup();
    let changes = [
        Change::put("a.md", "1", Base::Absent),
        Change::put("b.md", "2", Base::Absent),
    ];
    assert_eq!(s.commit(&changes, "m").unwrap_err().code(), "invalid");
}
