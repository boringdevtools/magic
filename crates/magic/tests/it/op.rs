//! Feature `onepassword`: `ee key store --op` against the `op` stub in `tests/it/bin`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use crate::common::{KEY, World, code, err, out};

/// Directory of the `op` stub.
fn stub_bin() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/it/bin")
}

fn stub_dir(w: &World) -> PathBuf {
    w.tmp.path().join("op")
}

/// `ee <args>` with the stub first on `PATH`.
fn ee_op(w: &World, args: &[&str]) -> Command {
    let mut c = w.ee(args);
    let path = format!(
        "{}:{}",
        stub_bin().display(),
        std::env::var("PATH").unwrap_or_default()
    );
    c.env("PATH", path).env("OP_STUB_DIR", stub_dir(w));
    c
}

fn run(mut c: Command) -> Output {
    let o = c.output().unwrap();
    assert!(!out(&o).contains("EEK1"), "EEK1 on stdout");
    assert!(!err(&o).contains("EEK1"), "EEK1 on stderr");
    o
}

/// Documents (not metadata) in a stub vault.
fn documents(w: &World, vault: &str) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(stub_dir(w).join(vault)) else {
        return vec![];
    };
    let mut v: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_none())
        .collect();
    v.sort();
    v
}

fn argv_log(w: &World) -> String {
    fs::read_to_string(stub_dir(w).join("argv.log")).unwrap_or_default()
}

#[test]
fn key_store_op() {
    let w = World::new();
    w.seed("prod", b"A=one\n");
    let o = run(ee_op(&w, &["key", "store", "--op"]));
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(out(&o), "");

    let docs = documents(&w, "Private");
    assert_eq!(docs.len(), 1, "{docs:?}");
    assert_eq!(fs::read_to_string(&docs[0]).unwrap().trim(), KEY);
    let id = docs[0].file_name().unwrap().to_str().unwrap().to_string();

    let cfg: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(w.store().join("config.json")).unwrap()).unwrap();
    assert_eq!(
        cfg["key_cmd"],
        serde_json::json!(["op", "document", "get", id, "--vault", "Private"])
    );

    // A fresh unlock without the env key goes through key_cmd → the stub.
    let mut c = ee_op(&w, &["decrypt", "prod"]);
    c.env_remove("MAGIC_EE_KEY_FILE");
    let o = run(c);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).contains("A=one"), "{}", out(&o));

    let log = argv_log(&w);
    assert!(log.contains("document create - --title"), "{log}");
    assert!(log.contains(&format!("document get {id}")), "{log}");
    assert!(!log.contains("EEK1"), "{log}");
}

#[test]
fn key_store_op_signed_out() {
    let w = World::new();
    w.seed("prod", b"A=one\n");
    let cfg = w.store().join("config.json");
    let before = fs::read(&cfg).ok();
    let mut c = ee_op(&w, &["key", "store", "--op"]);
    c.env("OP_STUB_FAIL", "signedout");
    let o = run(c);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(err(&o).contains("signed in"), "{}", err(&o));
    assert_eq!(fs::read(&cfg).ok(), before);
    assert!(documents(&w, "Private").is_empty());
}

#[test]
fn key_store_op_missing_binary() {
    let w = World::new();
    w.seed("prod", b"A=one\n");
    let cfg = w.store().join("config.json");
    let before = fs::read(&cfg).ok();
    let mut c = w.ee(&["key", "store", "--op"]);
    c.env("PATH", w.tmp.path().join("nothing-here"));
    let o = run(c);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(err(&o).contains("op"), "{}", err(&o));
    assert_eq!(fs::read(&cfg).ok(), before);
}
