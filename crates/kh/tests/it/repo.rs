//! T0: `kh repo`.

use crate::harness::{Kh, REPO};

#[test]
fn use_current_list() {
    let kh = Kh::bare();
    assert_eq!(kh.run(&["repo", "current"]).code, 5);
    assert_eq!(kh.run(&["repo", "use", "nope"]).code, 2);
    assert_eq!(
        kh.run(&["repo", "use", "other/x"]).code,
        5,
        "token cannot see it"
    );
    let o = kh.run(&["repo", "use", REPO]).ok().json();
    assert_eq!(
        (o["action"].as_str(), o["repo"].as_str()),
        (Some("repo.use"), Some(REPO))
    );
    assert_eq!(kh.run(&["repo", "current"]).ok().json()["repo"], REPO);
    let l = kh.run(&["repo", "list"]).ok().lines();
    assert_eq!(l.len(), 1);
    assert_eq!(
        (l[0]["repo"].as_str(), l[0]["current"].as_bool()),
        (Some(REPO), Some(true))
    );
    let st = kh.run(&["status"]).ok().json();
    assert_eq!(st["source"], "palette.json");
}

#[test]
fn list_remote_adds_the_tokens_repos() {
    let kh = Kh::new();
    kh.gh
        .canned("/user/repos", 200, r#"[{"full_name":"me/other"}]"#);
    let l = kh.run(&["repo", "list", "--remote"]).ok().lines();
    let names: Vec<_> = l.iter().map(|v| v["repo"].as_str().unwrap()).collect();
    assert_eq!(names, [REPO, "me/other"]);
}
