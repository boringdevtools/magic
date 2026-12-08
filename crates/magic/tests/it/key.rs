//! `ee key` commands: init, status, export, import, passwd, lock.

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Output, Stdio};

use crate::common::{World, code, err, out};

const PASS: &str = "correct horse test only";
const PASS2: &str = "battery staple second one";

/// Runs `ee <args>` without a key file, feeding `stdin`; no `EEK1` may reach
/// stdout or stderr.
fn run(w: &World, args: &[&str], stdin: &str) -> Output {
    run_with(w, args, stdin, None)
}

fn run_with(w: &World, args: &[&str], stdin: &str, key_file: Option<&Path>) -> Output {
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
    // The command may exit without reading stdin.
    let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
    let o = child.wait_with_output().unwrap();
    assert!(!out(&o).contains("EEK1"), "EEK1 on stdout of {args:?}");
    assert!(!err(&o).contains("EEK1"), "EEK1 on stderr of {args:?}");
    o
}

fn init(w: &World) {
    let o = run(
        w,
        &["key", "init", "--passphrase-stdin"],
        &format!("{PASS}\n"),
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
}

fn mode(p: &Path) -> u32 {
    fs::metadata(p).unwrap().permissions().mode() & 0o777
}

#[test]
fn init_writes_slot_and_config() {
    let w = World::new();
    let o = run(
        &w,
        &["key", "init", "--passphrase-stdin", "--no-keyring"],
        &format!("{PASS}\n"),
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(out(&o), "");
    let slot = w.data().join("magic/ee/key.age");
    assert_eq!(mode(&slot), 0o600);
    assert!(
        fs::read(&slot)
            .unwrap()
            .starts_with(b"age-encryption.org/v1")
    );
    let cfg = fs::read_to_string(w.store().join("config.json")).unwrap();
    let id = fs::read_to_string(w.store().join(".ee_keyid")).unwrap();
    assert_eq!(id.trim().len(), 8);
    assert!(cfg.contains(id.trim()), "{cfg}");
    assert!(err(&o).contains("key.age"), "{}", err(&o));
}

#[test]
fn init_twice_refused() {
    let w = World::new();
    init(&w);
    let o = run(
        &w,
        &["key", "init", "--passphrase-stdin"],
        &format!("{PASS}\n"),
    );
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("already"), "{}", err(&o));
}

#[test]
fn init_short_passphrase() {
    let w = World::new();
    let o = run(&w, &["key", "init", "--passphrase-stdin"], "123456789\n");
    assert_eq!(code(&o), 2, "{}", err(&o));
    assert!(!w.data().join("magic/ee/key.age").exists());
}

#[test]
fn new_without_key_says_init() {
    let w = World::new();
    let o = run(&w, &["new", "x", "--from", "-"], "A=1\n");
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("run `ee key init`"), "{}", err(&o));
}

#[test]
fn status_prints_no_key() {
    let w = World::new();
    init(&w);
    let o = run(&w, &["key", "status"], "");
    assert_eq!(code(&o), 0, "{}", err(&o));
    let id = fs::read_to_string(w.store().join(".ee_keyid")).unwrap();
    let e = err(&o);
    assert!(e.contains(id.trim()), "{e}");
    assert!(e.contains("key.age"), "{e}");
}

#[test]
fn export_out_file() {
    let w = World::new();
    init(&w);
    let f = w.tmp.path().join("exported");
    let o = run(
        &w,
        &[
            "key",
            "export",
            "--out",
            f.to_str().unwrap(),
            "--passphrase-stdin",
        ],
        &format!("{PASS}\n"),
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(mode(&f), 0o600);
    let text = fs::read_to_string(&f).unwrap();
    assert_eq!(text.lines().count(), 1);
    assert!(text.starts_with("EEK1"));
    // refuses to overwrite
    let o = run(
        &w,
        &[
            "key",
            "export",
            "--out",
            f.to_str().unwrap(),
            "--passphrase-stdin",
        ],
        &format!("{PASS}\n"),
    );
    assert_eq!(code(&o), 1);
}

#[test]
fn export_without_tty_fails() {
    let w = World::new();
    init(&w);
    let o = run(
        &w,
        &["key", "export", "--passphrase-stdin"],
        &format!("{PASS}\n"),
    );
    assert_eq!(code(&o), 1);
    assert_eq!(out(&o), "");
}

#[test]
fn import_rebuilds() {
    let a = World::new();
    init(&a);
    let f = a.tmp.path().join("exported");
    let o = run(
        &a,
        &[
            "key",
            "export",
            "--out",
            f.to_str().unwrap(),
            "--passphrase-stdin",
        ],
        &format!("{PASS}\n"),
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    let o = run_with(
        &a,
        &["new", "x", "--from", "-"],
        "EE_TEST_PLAINTEXT_MARKER=1\n",
        Some(&f),
    );
    assert_eq!(code(&o), 0, "{}", err(&o));

    let b = World::new();
    fs::create_dir_all(b.store()).unwrap();
    fs::copy(a.store().join("x.age"), b.store().join("x.age")).unwrap();
    let o = run(
        &b,
        &[
            "key",
            "import",
            "--from",
            f.to_str().unwrap(),
            "--passphrase-stdin",
        ],
        &format!("{PASS2}\n"),
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(b.data().join("magic/ee/key.age").exists());
    assert_eq!(
        fs::read_to_string(b.store().join(".ee_keyid")).unwrap(),
        fs::read_to_string(a.store().join(".ee_keyid")).unwrap()
    );
    // the new slot opens the file sealed in the first world
    let g = b.tmp.path().join("again");
    let o = run(
        &b,
        &[
            "key",
            "export",
            "--out",
            g.to_str().unwrap(),
            "--passphrase-stdin",
        ],
        &format!("{PASS2}\n"),
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(fs::read(&f).unwrap(), fs::read(&g).unwrap());
    let o = run_with(&b, &["decrypt", "x"], "", Some(&g));
    assert_eq!(out(&o), "EE_TEST_PLAINTEXT_MARKER=1\n");
}

#[test]
fn passwd_changes_slot() {
    let w = World::new();
    init(&w);
    let f = w.tmp.path().join("k");
    let o = run(
        &w,
        &[
            "key",
            "export",
            "--out",
            f.to_str().unwrap(),
            "--passphrase-stdin",
        ],
        &format!("{PASS}\n"),
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    let o = run_with(&w, &["new", "x", "--from", "-"], "A=1\n", Some(&f));
    assert_eq!(code(&o), 0, "{}", err(&o));
    let before = fs::read(w.store().join("x.age")).unwrap();

    let o = run(
        &w,
        &["key", "passwd", "--passphrase-stdin"],
        &format!("{PASS}\n{PASS2}\n"),
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    let g = w.tmp.path().join("g");
    let o = run(
        &w,
        &[
            "key",
            "export",
            "--out",
            g.to_str().unwrap(),
            "--passphrase-stdin",
        ],
        &format!("{PASS}\n"),
    );
    assert_ne!(code(&o), 0);
    assert!(!g.exists());
    let o = run(
        &w,
        &[
            "key",
            "export",
            "--out",
            g.to_str().unwrap(),
            "--passphrase-stdin",
        ],
        &format!("{PASS2}\n"),
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(fs::read(&f).unwrap(), fs::read(&g).unwrap());
    assert_eq!(before, fs::read(w.store().join("x.age")).unwrap());
}

#[test]
fn lock_ok_without_cache() {
    let w = World::new();
    let o = run(&w, &["lock"], "");
    assert_eq!(code(&o), 0, "{}", err(&o));
}
