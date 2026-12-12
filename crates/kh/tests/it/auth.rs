//! T0: `kh auth` with the fake GitHub and a secrets file (never the real keyring).

use crate::harness::{Kh, REPO, TOKEN};

#[test]
fn paste_login_checks_the_repo_and_stores_the_token() {
    let mut kh = Kh::bare();
    kh.token = None;
    let r = kh.run(&["auth", "status"]);
    assert_eq!(r.code, 3);
    assert_eq!(r.lines()[0]["logged_in"], false);

    let r = kh.run_stdin(
        &["auth", "login", "--paste", "--repo", REPO],
        Some("wrong\n"),
    );
    assert_eq!(
        (r.code, r.error()["error"]["code"].as_str()),
        (3, Some("auth"))
    );

    let r = kh.run_stdin(
        &["auth", "login", "--paste", "--repo", REPO],
        Some(&format!("{TOKEN}\n")),
    );
    let o = r.ok().json();
    assert_eq!(
        (o["action"].as_str(), o["repo"].as_str()),
        (Some("auth.login"), Some(REPO))
    );
    assert!(crate::harness::read(&kh.secrets_file()).contains(TOKEN));

    let s = kh.run(&["auth", "status"]).ok().json();
    assert_eq!(
        (s["source"].as_str(), s["repo_access"].as_bool()),
        (Some("keyring"), Some(true))
    );
    let st = kh.run(&["status"]).ok().json();
    assert_eq!(st["token"], "keyring");

    kh.run(&["auth", "logout"]).ok();
    assert_eq!(kh.run(&["auth", "status"]).code, 3);
}

#[test]
fn a_repo_the_token_cannot_see_is_exit_3() {
    let kh = Kh::new();
    let r = kh.run(&["--repo", "other/repo", "auth", "status"]);
    assert_eq!(r.code, 3);
    assert_eq!(r.lines()[0]["repo_access"], false);
}

#[test]
fn empty_paste_is_usage() {
    let kh = Kh::bare();
    assert_eq!(
        kh.run_stdin(&["auth", "login", "--paste"], Some("\n")).code,
        2
    );
}
