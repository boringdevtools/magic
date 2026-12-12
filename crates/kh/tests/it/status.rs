//! T0: `kh status` and the backend choice order.

use crate::harness::{Kh, REPO};

#[test]
fn github_from_palette_json() {
    let r = Kh::new().run(&["status", "--json"]).ok().json();
    assert_eq!(r["backend"], "github");
    assert_eq!(
        (r["repo"].as_str(), r["source"].as_str()),
        (Some(REPO), Some("palette.json"))
    );
    assert_eq!(r["token"], "env");
    assert_eq!(r["dry_run"], false);
}

#[test]
fn flags_beat_env_beat_cwd_beat_palette_json() {
    let mut kh = Kh::new();
    let dir = kh.local();
    kh.cwd = Some(dir.join(".kh"));
    let r = kh.run(&["status"]).ok().json();
    assert_eq!(
        (r["backend"].as_str(), r["source"].as_str()),
        (Some("local"), Some("cwd"))
    );
    assert_eq!(r["dir"], dir.display().to_string());
    assert_eq!(r["commit"], false);

    kh.set("KH_REPO", "o/env");
    let r = kh.run(&["status"]).ok().json();
    assert_eq!(
        (r["repo"].as_str(), r["source"].as_str()),
        (Some("o/env"), Some("KH_REPO"))
    );
    let r = kh.run(&["--repo", "o/flag", "status"]).ok().json();
    assert_eq!(r["source"], "--repo");

    kh.set("KH_DIR", dir.to_str().unwrap())
        .set("KH_COMMIT", "1");
    let r = kh.run(&["status"]).ok().json();
    assert_eq!(
        (r["source"].as_str(), r["commit"].as_bool()),
        (Some("KH_DIR"), Some(true))
    );
    let r = kh.run(&["--repo", "o/flag", "status"]).ok().json();
    assert_eq!(r["source"], "--repo", "a flag beats any env var");
    assert_eq!(kh.run(&["--dir", ".", "--repo", "o/n", "status"]).code, 2);
    let r = kh.run(&["--dir", ".", "status", "--dry-run"]).ok().json();
    assert_eq!(
        (r["source"].as_str(), r["dry_run"].as_bool()),
        (Some("--dir"), Some(true))
    );
}

#[test]
fn nothing_chosen_is_a_usage_error() {
    let r = Kh::bare().run(&["status"]);
    assert_eq!(r.code, 2);
    assert_eq!(r.error()["error"]["code"], "usage");
    assert_eq!(Kh::new().run(&["--repo", "bad", "status"]).code, 2);
    assert_eq!(Kh::new().run(&["--dir", "missing", "status"]).code, 2);
}

#[test]
fn plain_is_a_key_value_table() {
    let r = Kh::new().run(&["status", "--plain"]).ok();
    assert!(
        r.stdout
            .lines()
            .any(|l| l.starts_with("backend") && l.ends_with("github")),
        "{}",
        r.stdout
    );
}
