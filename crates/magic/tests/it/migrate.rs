//! `ee migrate`: every plain file ends up encrypted.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use crate::common::*;

fn open_age(w: &World, stem: &str) -> Vec<u8> {
    let o = w.ee(&["decrypt", stem]).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    o.stdout
}

fn tree(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut v: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| {
            (
                e.file_name().to_string_lossy().into_owned(),
                fs::read(e.path()).unwrap(),
            )
        })
        .collect();
    v.sort();
    v
}

fn is_root() -> bool {
    std::os::unix::fs::MetadataExt::uid(&fs::metadata("/proc/self").unwrap()) == 0
}

#[test]
fn dry_run_changes_nothing() {
    let w = World::new();
    w.plain("a", &format!("A=1 # {MARKER}\n"));
    w.plain("b.env", "B=2\n");
    let before = tree(&w.store());
    let o = w.ee(&["migrate", "--dry-run"]).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(tree(&w.store()), before);
    assert!(err(&o).contains("would encrypt a"), "{}", err(&o));
}

#[test]
fn migrate_all() {
    let w = World::new();
    let a = format!("export A=1 # {MARKER}\n");
    w.plain("a", &a);
    w.plain("b.env", &format!("export B=2 # {MARKER}\n"));
    let o = w.ee(&["migrate"]).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(w.store().join("a.age").exists() && w.store().join("b.env.age").exists());
    assert!(!w.store().join("a").exists() && !w.store().join("b.env").exists());
    assert_eq!(open_age(&w, "a"), a.as_bytes());
    assert!(open_age(&w, "b.env").ends_with(format!("{MARKER}\n").as_bytes()));
    w.assert_no_marker();
    let e = err(&o);
    assert!(e.trim_end().ends_with("rotate them"), "{e}");
    assert!(out(&o).is_empty());
}

#[test]
fn keep_plain() {
    let w = World::new();
    w.plain("a", "A=1\n");
    let o = w.ee(&["migrate", "--keep-plain"]).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(w.store().join("a").exists() && w.store().join("a.age").exists());
}

#[test]
fn non_utf8_migrated() {
    let w = World::new();
    fs::create_dir_all(w.store()).unwrap();
    let bytes = [0xff, 0xfe, 0, b'x', 0x80];
    fs::write(w.store().join("x"), bytes).unwrap();
    let o = w.ee(&["migrate"]).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(open_age(&w, "x"), bytes);
    assert!(!w.store().join("x").exists());
}

#[test]
fn reserved_name_migrated() {
    let w = World::new();
    w.plain("ls", "export L=1\n");
    let o = w.ee(&["migrate"]).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(w.store().join("ls.age").exists());
    let o = w.ee(&["use", "ls"]).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(o.stdout, b"export L=1\n");
}

#[test]
fn age_exists_same() {
    let w = World::new();
    w.seed("x", b"X=1\n");
    let age = fs::read(w.store().join("x.age")).unwrap();
    w.plain("x", "X=1\n");
    let o = w.ee(&["migrate"]).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(!w.store().join("x").exists());
    assert_eq!(fs::read(w.store().join("x.age")).unwrap(), age);
    let names: Vec<String> = tree(&w.store()).into_iter().map(|t| t.0).collect();
    assert!(
        !names.iter().any(|n| n.starts_with("x-plain-")),
        "{names:?}"
    );
}

#[test]
fn age_exists_different() {
    let w = World::new();
    w.seed("x", b"X=old\n");
    let age = fs::read(w.store().join("x.age")).unwrap();
    w.plain("x", "X=new\n");
    let o = w.ee(&["migrate"]).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(fs::read(w.store().join("x.age")).unwrap(), age);
    assert!(!w.store().join("x").exists());
    let extra: Vec<String> = tree(&w.store())
        .into_iter()
        .map(|t| t.0)
        .filter(|n| n.starts_with("x-plain-") && n.ends_with(".age"))
        .collect();
    assert_eq!(extra.len(), 1, "{extra:?}");
    let stem = extra[0].strip_suffix(".age").unwrap();
    assert_eq!(open_age(&w, stem), b"X=new\n");
}

#[test]
fn skip_blocks_phase_2() {
    if is_root() {
        return;
    }
    let w = World::new();
    w.plain("ok", "OK=1\n");
    let bad = w.plain("bad", "BAD=1\n");
    fs::set_permissions(&bad, fs::Permissions::from_mode(0o000)).unwrap();
    let o = w.ee(&["migrate"]).output().unwrap();
    fs::set_permissions(&bad, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(w.store().join("ok.age").exists());
    assert!(w.store().join("ok").exists() && w.store().join("bad").exists());
}

#[test]
fn idempotent() {
    let w = World::new();
    w.plain("a", "A=1\n");
    assert_eq!(code(&w.ee(&["migrate"]).output().unwrap()), 0);
    let o = w.ee(&["migrate"]).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(err(&o).contains("nothing to migrate"), "{}", err(&o));
}

#[test]
fn needs_key() {
    let w = World::new();
    w.plain("a", "A=1\n");
    let before = tree(&w.store());
    let o = w
        .ee(&["migrate"])
        .env_remove("MAGIC_EE_KEY_FILE")
        .output()
        .unwrap();
    assert_eq!(code(&o), 3, "{}", err(&o));
    assert_eq!(tree(&w.store()), before);
}

#[test]
fn plain_sourced_non_interactively_warns() {
    let w = World::new();
    w.plain("p", "export P=1\n");
    let o = w.ee(&["p"]).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).starts_with("source '"), "{}", out(&o));
    assert!(err(&o).contains("not encrypted"), "{}", err(&o));
    assert!(err(&o).contains("ee migrate"), "{}", err(&o));
    assert!(w.store().join("p").exists(), "must not be rewritten");
    assert!(!w.store().join("p.age").exists());
}

#[test]
fn invalid_name_reported_others_migrated() {
    let w = World::new();
    w.plain("good", "G=1\n");
    w.plain("bad\nname", "B=1\n");
    let o = w.ee(&["migrate"]).output().unwrap();
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(
        err(&o).contains("error: cannot migrate bad\nname: invalid name, rename it"),
        "{}",
        err(&o)
    );
    assert!(w.store().join("good.age").exists());
    assert!(!w.store().join("good").exists(), "phase 2 still runs");
    assert!(w.store().join("bad\nname").exists());
}

#[test]
fn hard_link_not_zeroed() {
    let w = World::new();
    let p = w.plain("a", "A=1\n");
    let other = w.tmp.path().join("elsewhere");
    fs::hard_link(&p, &other).unwrap();
    let o = w.ee(&["migrate"]).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(!p.exists());
    assert_eq!(fs::read(&other).unwrap(), b"A=1\n");
}

#[test]
fn non_age_dot_age_file_warned() {
    let w = World::new();
    w.plain("a", "A=1\n");
    w.plain("junk.age", "X=1\n");
    let o = w.ee(&["migrate"]).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(
        err(&o).contains("junk.age is not an age file"),
        "{}",
        err(&o)
    );
}
