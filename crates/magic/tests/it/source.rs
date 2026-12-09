//! Sourcing path: `ee <name>`, `ee use`, `ls`, `decrypt`, stale wrappers.

use std::fs;
use std::os::unix::fs::PermissionsExt;

use crate::common::*;

const STALE_PREFIX: &str = "echo 'ee: this shell has an old ee wrapper";

fn content() -> String {
    format!("export A='x y'\n# {MARKER}\nexport B=\"q'q\"\n")
}

#[test]
fn use_prints_exact_content() {
    let w = World::new();
    w.seed("prod", content().as_bytes());
    let o = w.ee(&["prod"]).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(o.stdout, content().as_bytes());
    assert!(err(&o).contains("sourced prod"), "{}", err(&o));
    let o = w.ee(&["use", "prod"]).output().unwrap();
    assert_eq!(o.stdout, content().as_bytes());
}

#[test]
fn stale_wrapper_fails_closed() {
    let w = World::new();
    w.seed("prod", content().as_bytes());
    let o = w
        .ee(&["prod"])
        .env_remove("MAGIC_EE_WRAP")
        .output()
        .unwrap();
    assert_eq!(code(&o), 0);
    let so = out(&o);
    assert!(
        so.starts_with(STALE_PREFIX) && so.ends_with("; false\n"),
        "{so}"
    );
    assert_eq!(so.matches('\n').count(), 1);
    let o2 = w
        .ee(&["prod"])
        .env_remove("MAGIC_EE_WRAP")
        .env("MAGIC_EE_KEY_FILE", w.tmp.path().join("missing"))
        .output()
        .unwrap();
    assert_eq!(o2.stdout, o.stdout);
    assert_eq!(code(&o2), 0);
}

#[test]
fn locked_is_exit_3() {
    let w = World::new();
    w.seed("prod", content().as_bytes());
    let o = w
        .ee(&["prod"])
        .env_remove("MAGIC_EE_KEY_FILE")
        .output()
        .unwrap();
    assert_eq!(code(&o), 3, "{}", err(&o));
    assert!(o.stdout.is_empty());
    let e = err(&o);
    assert!(
        e.contains("no master key found") && e.contains("passphrase"),
        "{e}"
    );
}

#[test]
fn wrong_key_is_exit_4() {
    let w = World::new();
    w.seed("prod", content().as_bytes());
    let k2 = w.write_key_file("key2", KEY2);
    let o = w
        .ee(&["prod"])
        .env("MAGIC_EE_KEY_FILE", k2)
        .output()
        .unwrap();
    assert_eq!(code(&o), 4, "{}", err(&o));
    assert!(o.stdout.is_empty());
    let e = err(&o);
    assert!(e.contains(KEY_ID) && e.contains(KEY2_ID), "{e}");
    assert!(!e.contains("EEK1"));
}

#[test]
fn tampered_is_exit_4() {
    let w = World::new();
    w.seed("prod", content().as_bytes());
    let p = w.store().join("prod.age");
    let mut b = fs::read(&p).unwrap();
    *b.last_mut().unwrap() ^= 1;
    fs::write(&p, b).unwrap();
    let o = w.ee(&["prod"]).output().unwrap();
    assert_eq!(code(&o), 4, "{}", err(&o));
    assert!(o.stdout.is_empty());
}

#[test]
fn swapped_is_exit_4() {
    let w = World::new();
    w.seed("a", b"export A=1\n");
    w.seed("b", b"export B=1\n");
    fs::copy(w.store().join("a.age"), w.store().join("b.age")).unwrap();
    let o = w.ee(&["b"]).output().unwrap();
    assert_eq!(code(&o), 4, "{}", err(&o));
    assert!(o.stdout.is_empty());
}

#[test]
fn unknown_name_and_bad_usage() {
    let w = World::new();
    w.seed("prod", b"export A=1\n");
    let o = w.ee(&["nope"]).output().unwrap();
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(o.stdout.is_empty());
    let o = w.ee(&["new"]).output().unwrap();
    assert_eq!(code(&o), 2, "{}", err(&o));
    assert!(o.stdout.is_empty());
}

#[test]
fn plain_noninteractive_warns() {
    let w = World::new();
    for name in ["prod", "bad name"] {
        let p = w.plain(name, &format!("export A=1 # {MARKER}\n"));
        let before = fs::read(&p).unwrap();
        let o = w.ee(&[name]).output().unwrap();
        assert_eq!(code(&o), 0, "{}", err(&o));
        assert_eq!(out(&o), format!("source '{}'\n", p.display()));
        let e = err(&o);
        assert!(e.contains("warning") && e.contains("ee migrate"), "{e}");
        assert_eq!(fs::read(&p).unwrap(), before);
    }
}

#[test]
fn ls_goes_to_stderr() {
    let w = World::new();
    w.seed("prod", b"export A=1\n");
    let p = w.plain("old", "export B=1\n");
    let o = w.ee(&["ls"]).output().unwrap();
    assert_eq!(code(&o), 1);
    assert!(o.stdout.is_empty());
    let e = err(&o);
    assert!(e.contains("old") && e.contains("plain"), "{e}");
    assert!(e.contains("error: plain file old (run ee migrate)"), "{e}");
    fs::remove_file(p).unwrap();
    let o = w.ee(&["ls"]).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(o.stdout.is_empty());
    assert!(err(&o).contains("prod"));
}

#[test]
fn binary_not_sourced() {
    let w = World::new();
    w.seed("bin", b"a\0b\xff\xfe");
    let o = w.ee(&["bin"]).output().unwrap();
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(o.stdout.is_empty());
    assert!(
        err(&o).contains("not shell text; use ee decrypt bin"),
        "{}",
        err(&o)
    );
}

#[test]
fn decrypt_to_pipe() {
    let w = World::new();
    w.seed("bin", b"a\0b\xff\xfe");
    let o = w
        .ee(&["decrypt", "bin"])
        .env_remove("MAGIC_EE_WRAP")
        .output()
        .unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(o.stdout, b"a\0b\xff\xfe");
}

#[test]
fn new_existing_refused_and_no_marker() {
    let w = World::new();
    w.seed("prod", content().as_bytes());
    let o = w.ee(&["new", "prod", "--from", "-"]).output().unwrap();
    assert_eq!(code(&o), 1, "{}", err(&o));
    w.assert_no_marker();
}

#[test]
fn history_uses_display_name() {
    let w = World::new();
    w.seed("prod", b"export A=1\n");
    let o = w.ee(&["prod"]).output().unwrap();
    assert_eq!(code(&o), 0);
    let h = w.store().join(".ee_history");
    assert_eq!(fs::read_to_string(&h).unwrap().trim(), "prod");
    assert_eq!(
        fs::metadata(&h).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn loose_key_file_is_refused() {
    let w = World::new();
    w.seed("prod", content().as_bytes());
    let k = w.write_key_file("loose", KEY);
    fs::set_permissions(&k, fs::Permissions::from_mode(0o644)).unwrap();
    let o = w
        .ee(&["prod"])
        .env("MAGIC_EE_KEY_FILE", &k)
        .output()
        .unwrap();
    assert_ne!(code(&o), 0);
    let e = err(&o);
    assert!(e.contains("0644") && e.contains("chmod 600"), "{e}");
    assert!(o.stdout.is_empty());
}
