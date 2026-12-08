//! `ee key rotate`.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};

use crate::common::{MARKER, World, code, err, out};

const PASS: &str = "correct horse test only";

/// `ee <args>` with `key_file` as the only env key (none when `None`); no
/// `EEK1` may reach stdout or stderr.
fn run(w: &World, args: &[&str], stdin: &str, key_file: Option<&Path>) -> Output {
    let mut c = w.ee(args);
    c.env_remove("MAGIC_EE_KEY_FILE");
    if let Some(k) = key_file {
        c.env("MAGIC_EE_KEY_FILE", k);
    }
    let mut child = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
    let o = child.wait_with_output().unwrap();
    assert!(!out(&o).contains("EEK1"), "EEK1 on stdout of {args:?}");
    assert!(!err(&o).contains("EEK1"), "EEK1 on stderr of {args:?}");
    o
}

fn export(w: &World, file: &str) -> PathBuf {
    let f = w.tmp.path().join(file);
    let o = run(
        w,
        &[
            "key",
            "export",
            "--out",
            f.to_str().unwrap(),
            "--passphrase-stdin",
        ],
        &format!("{PASS}\n"),
        None,
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    f
}

fn keyid(w: &World) -> String {
    fs::read_to_string(w.store().join(".ee_keyid"))
        .unwrap()
        .trim()
        .to_string()
}

#[test]
fn rotate_end_to_end() {
    let w = World::new();
    let o = run(
        &w,
        &["key", "init", "--passphrase-stdin", "--no-keyring"],
        &format!("{PASS}\n"),
        None,
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    let old = export(&w, "old");
    let old_id = keyid(&w);
    let names = ["a", "b.env", "c d"];
    for n in names {
        let o = run(
            &w,
            &["new", n, "--from", "-"],
            &format!("{MARKER}_{n}=1\n"),
            Some(&old),
        );
        assert_eq!(code(&o), 0, "{}", err(&o));
    }
    w.plain("p", "X=1\n");

    let o = run(
        &w,
        &["key", "rotate", "--passphrase-stdin"],
        &format!("{PASS}\n"),
        None,
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(out(&o), "");
    assert!(err(&o).contains("p: plain, run ee migrate"), "{}", err(&o));
    assert_eq!(fs::read_to_string(w.store().join("p")).unwrap(), "X=1\n");

    let new_id = keyid(&w);
    assert_ne!(new_id, old_id);
    let cfg = fs::read_to_string(w.store().join("config.json")).unwrap();
    assert!(cfg.contains(&new_id), "{cfg}");
    assert!(!cfg.contains(&old_id), "{cfg}");

    // The slot now holds only the new key.
    let new = export(&w, "new");
    let text = fs::read_to_string(&new).unwrap();
    assert_eq!(text.lines().count(), 1);
    assert_ne!(text, fs::read_to_string(&old).unwrap());

    for n in names {
        let o = run(&w, &["decrypt", n], "", Some(&new));
        assert_eq!(code(&o), 0, "{}", err(&o));
        assert_eq!(out(&o), format!("{MARKER}_{n}=1\n"));
        let o = run(&w, &["decrypt", n], "", Some(&old));
        assert_eq!(code(&o), 4, "{}", err(&o));
        assert_eq!(out(&o), "");
    }
    w.assert_no_marker();

    // Restartable: a second run rotates again and leaves everything readable.
    let o = run(
        &w,
        &["key", "rotate", "--passphrase-stdin"],
        &format!("{PASS}\n"),
        None,
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_ne!(keyid(&w), new_id);
    let newer = export(&w, "newer");
    for n in names {
        let o = run(&w, &["decrypt", n], "", Some(&newer));
        assert_eq!(out(&o), format!("{MARKER}_{n}=1\n"), "{}", err(&o));
    }
}

#[test]
fn rotate_wrong_passphrase_changes_nothing() {
    let w = World::new();
    let o = run(
        &w,
        &["key", "init", "--passphrase-stdin", "--no-keyring"],
        &format!("{PASS}\n"),
        None,
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    let old = export(&w, "old");
    let o = run(&w, &["new", "a", "--from", "-"], "A=1\n", Some(&old));
    assert_eq!(code(&o), 0, "{}", err(&o));
    let before = fs::read(w.store().join("a.age")).unwrap();
    let slot = fs::read(w.data().join("magic/ee/key.age")).unwrap();
    let o = run(
        &w,
        &["key", "rotate", "--passphrase-stdin"],
        "not the passphrase\n",
        None,
    );
    assert_eq!(code(&o), 3, "{}", err(&o));
    assert_eq!(fs::read(w.store().join("a.age")).unwrap(), before);
    assert_eq!(fs::read(w.data().join("magic/ee/key.age")).unwrap(), slot);
}

#[test]
fn rotate_refused_with_env_key_only() {
    let w = World::new();
    w.seed("a", b"A=1\n");
    let before = fs::read(w.store().join("a.age")).unwrap();
    let o = w.ee(&["key", "rotate"]).output().unwrap();
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(err(&o).contains("no slot to update"), "{}", err(&o));
    assert_eq!(fs::read(w.store().join("a.age")).unwrap(), before);
}
