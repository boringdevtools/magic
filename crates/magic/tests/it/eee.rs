//! `eee` favorites: `--fav`, `--favs`, `--unfav`, `eee N` in a fake HOME.

use std::fs;
use std::process::{Command, Output};

use crate::common::World;

fn eee(w: &World, args: &[&str]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_magic"));
    c.arg("repo").args(args);
    c.env_clear();
    c.env("PATH", std::env::var("PATH").unwrap_or_default());
    c.env("HOME", w.home());
    c.current_dir(w.home());
    c.output().unwrap()
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[test]
fn fav_list_jump_and_unfav() {
    let w = World::new();
    let repo = w.home().join("github.com/acme/proj");
    let other = w.home().join("dev/my");
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&other).unwrap();
    let favfile = w.home().join(".config/eee/favorites");

    let o = eee(&w, &["--fav", repo.to_str().unwrap()]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    let o = eee(&w, &["--fav", other.to_str().unwrap()]);
    assert!(o.status.success());
    let stored = fs::read_to_string(&favfile).unwrap();
    assert_eq!(
        stored,
        format!(
            "acme/proj\n{}\n",
            fs::canonicalize(&other).unwrap().display()
        )
    );

    let o = eee(&w, &["--favs"]);
    assert!(o.stdout.is_empty());
    let l = text(&o.stderr);
    assert!(l.contains("1 \u{2605}  acme/proj"), "{l}");
    assert!(l.contains("2 \u{2605}  "), "{l}");

    let o = eee(&w, &["1"]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    assert_eq!(text(&o.stdout), format!("cd '{}'\n", repo.display()));
    assert!(w.home().join(".config/eee/history").exists());

    let o = eee(&w, &["3"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(o.stdout.is_empty());

    // missing dir: listed as missing, jump fails
    fs::remove_dir_all(&other).unwrap();
    assert!(text(&eee(&w, &["--favs"]).stderr).contains("(missing)"));
    assert_eq!(eee(&w, &["2"]).status.code(), Some(1));

    let o = eee(&w, &["--unfav", "1"]);
    assert!(o.status.success());
    assert_eq!(fs::read_to_string(&favfile).unwrap().lines().count(), 1);
    assert_eq!(eee(&w, &["--unfav", "9"]).status.code(), Some(1));
    assert_eq!(eee(&w, &["--bogus"]).status.code(), Some(2));
}
