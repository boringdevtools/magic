//! Feature `onepassword`: `ee key store --op` against the `op` stub in `tests/it/bin`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use crate::common::{KEY, MARKER, World, code, err, out};

/// Directory of the `op` stub.
fn stub_bin() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/it/bin")
}

fn stub_dir(w: &World) -> PathBuf {
    w.tmp.path().join("op")
}

/// `ee <args>` with the stub first on `PATH`.
fn ee_op(w: &World, args: &[&str]) -> Command {
    ee_op_at(w, &stub_dir(w), args)
}

/// Like [`ee_op`] with the stub's documents in `dir` (shared between worlds).
fn ee_op_at(w: &World, dir: &Path, args: &[&str]) -> Command {
    let mut c = w.ee(args);
    let path = format!(
        "{}:{}",
        stub_bin().display(),
        std::env::var("PATH").unwrap_or_default()
    );
    c.env("PATH", path).env("OP_STUB_DIR", dir);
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

// ---- ee sync ----

const VAULT: &str = "magic-ee";

fn sync_at(w: &World, dir: &Path, args: &[&str]) -> Output {
    let mut a = vec!["sync"];
    a.extend_from_slice(args);
    let o = run(ee_op_at(w, dir, &a));
    assert_eq!(out(&o), "", "sync printed on stdout");
    o
}

fn sync(w: &World) -> Output {
    sync_at(w, &stub_dir(w), &[])
}

fn ok(o: &Output) {
    assert_eq!(code(o), 0, "{}", err(o));
}

/// Decrypted content of `name` through `ee decrypt`.
fn content(w: &World, name: &str) -> String {
    let o = w.ee(&["decrypt", name]).output().unwrap();
    assert_eq!(code(&o), 0, "decrypt {name}: {}", err(&o));
    out(&o)
}

/// Replaces the encrypted file `name` with new content.
fn change(w: &World, name: &str, body: &str) {
    let o = w.ee(&["rm", name]).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    w.seed(name, body.as_bytes());
}

fn age_path(w: &World, name: &str) -> PathBuf {
    w.store().join(format!("{name}.age"))
}

fn state(w: &World) -> Option<serde_json::Value> {
    let t = fs::read_to_string(w.store().join(".ee_sync.json")).ok()?;
    Some(serde_json::from_str(&t).unwrap())
}

/// Plaintext marker anywhere in the stub's files (argv.log included).
fn assert_stub_clean(dir: &Path) {
    fn walk(dir: &Path) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p);
            } else {
                let b = fs::read(&p).unwrap();
                assert!(
                    !b.windows(MARKER.len()).any(|x| x == MARKER.as_bytes()),
                    "marker in {p:?}"
                );
                assert!(!b.windows(4).any(|x| x == b"EEK1"), "key in {p:?}");
            }
        }
    }
    walk(dir);
}

fn body(v: &str) -> String {
    format!("A={v}\nM={MARKER}\n")
}

#[test]
fn push_new() {
    let w = World::new();
    w.seed("prod", body("one").as_bytes());
    let o = sync(&w);
    ok(&o);
    let docs = documents(&w, VAULT);
    assert_eq!(docs.len(), 1, "{docs:?}");
    // the document is the local ciphertext, byte for byte
    assert_eq!(
        fs::read(&docs[0]).unwrap(),
        fs::read(age_path(&w, "prod")).unwrap()
    );
    let id = docs[0].file_name().unwrap().to_str().unwrap();
    let title = fs::read_to_string(stub_dir(&w).join(VAULT).join(format!("{id}.title"))).unwrap();
    assert_eq!(title, "ee/prod");
    let st = state(&w).unwrap();
    assert_eq!(st["vault"], VAULT);
    assert_eq!(st["files"]["prod"]["id"], id);
    // a second run changes nothing
    let before = fs::read_to_string(stub_dir(&w).join("argv.log")).unwrap();
    ok(&sync(&w));
    let log = argv_log(&w);
    assert!(!log[before.len()..].contains("document edit"), "{log}");
    assert!(!log[before.len()..].contains("document create"), "{log}");
    assert!(
        log.contains("document create - --title ee/prod --vault magic-ee"),
        "{log}"
    );
    assert_stub_clean(&stub_dir(&w));
}

#[test]
fn pull_new() {
    let w1 = World::new();
    let w2 = World::new();
    let dir = stub_dir(&w1);
    w1.seed("prod", body("one").as_bytes());
    ok(&sync(&w1));
    let o = sync_at(&w2, &dir, &[]);
    ok(&o);
    assert!(err(&o).contains("pull prod"), "{}", err(&o));
    assert_eq!(content(&w2, "prod"), body("one"));
    assert!(state(&w2).unwrap()["files"]["prod"].is_object());
    assert_stub_clean(&dir);
}

#[test]
fn push_changed() {
    let w = World::new();
    w.seed("prod", body("one").as_bytes());
    ok(&sync(&w));
    change(&w, "prod", &body("two"));
    let o = sync(&w);
    ok(&o);
    assert!(err(&o).contains("push prod"), "{}", err(&o));
    let docs = documents(&w, VAULT);
    assert_eq!(docs.len(), 1);
    assert_eq!(
        fs::read(&docs[0]).unwrap(),
        fs::read(age_path(&w, "prod")).unwrap()
    );
    let log = argv_log(&w);
    assert!(log.contains("document edit stubid"), "{log}");
    assert_stub_clean(&stub_dir(&w));
}

#[test]
fn pull_changed() {
    let w1 = World::new();
    let w2 = World::new();
    let dir = stub_dir(&w1);
    w1.seed("prod", body("one").as_bytes());
    ok(&sync(&w1));
    ok(&sync_at(&w2, &dir, &[]));
    change(&w1, "prod", &body("two"));
    ok(&sync(&w1));
    let o = sync_at(&w2, &dir, &[]);
    ok(&o);
    assert!(err(&o).contains("pull prod"), "{}", err(&o));
    assert_eq!(content(&w2, "prod"), body("two"));
}

#[test]
fn conflict_keeps_both() {
    let w1 = World::new();
    let w2 = World::new();
    let dir = stub_dir(&w1);
    w1.seed("prod", body("one").as_bytes());
    ok(&sync(&w1));
    ok(&sync_at(&w2, &dir, &[]));
    change(&w1, "prod", &body("remote"));
    ok(&sync(&w1));
    change(&w2, "prod", &body("local"));
    let local_before = fs::read(age_path(&w2, "prod")).unwrap();
    let o = sync_at(&w2, &dir, &[]);
    ok(&o);
    assert!(err(&o).contains("conflict prod"), "{}", err(&o));
    assert_eq!(fs::read(age_path(&w2, "prod")).unwrap(), local_before);
    let conflicts: Vec<String> = fs::read_dir(w2.store())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().into_string().unwrap())
        .filter(|n| n.starts_with("prod-conflict-") && n.ends_with(".age"))
        .collect();
    assert_eq!(conflicts.len(), 1, "{conflicts:?}");
    let cname = conflicts[0].strip_suffix(".age").unwrap();
    assert_eq!(content(&w2, cname), body("remote"));
    assert_eq!(content(&w2, "prod"), body("local"));
    assert_stub_clean(&dir);
}

#[test]
fn local_delete_archives_remote() {
    let w = World::new();
    w.seed("prod", body("one").as_bytes());
    ok(&sync(&w));
    let o = w.ee(&["rm", "prod"]).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    let o = sync(&w);
    ok(&o);
    assert!(documents(&w, VAULT).is_empty());
    let archived: Vec<_> = fs::read_dir(stub_dir(&w).join(VAULT).join(".archive"))
        .unwrap()
        .collect();
    assert!(!archived.is_empty());
    assert!(argv_log(&w).contains("--archive"));
    assert!(state(&w).unwrap()["files"].get("prod").is_none());
}

#[test]
fn remote_delete_moves_to_trash() {
    let w = World::new();
    w.seed("prod", body("one").as_bytes());
    ok(&sync(&w));
    let local = fs::read(age_path(&w, "prod")).unwrap();
    for d in documents(&w, VAULT) {
        fs::remove_file(&d).unwrap();
        fs::remove_file(d.with_extension("title")).unwrap();
        fs::remove_file(d.with_extension("version")).unwrap();
    }
    let o = sync(&w);
    ok(&o);
    assert!(!age_path(&w, "prod").exists());
    let trash: Vec<PathBuf> = fs::read_dir(w.store().join(".trash"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect();
    assert_eq!(trash.len(), 1, "{trash:?}");
    assert_eq!(fs::read(&trash[0]).unwrap(), local);
    assert!(state(&w).unwrap()["files"].get("prod").is_none());
}

#[test]
fn bad_remote_never_installed() {
    let w = World::new();
    w.seed("prod", body("one").as_bytes());
    w.seed("other", body("x").as_bytes());
    ok(&sync(&w));
    let local = fs::read(age_path(&w, "prod")).unwrap();
    let st = state(&w).unwrap();
    let id = st["files"]["prod"]["id"].as_str().unwrap().to_string();
    let doc = stub_dir(&w).join(VAULT).join(&id);
    fs::write(&doc, b"garbage, not an age file\n").unwrap();
    fs::write(doc.with_extension("version"), "9\n").unwrap();
    let o = sync(&w);
    assert_eq!(code(&o), 4, "{}", err(&o));
    assert!(err(&o).contains("prod"), "{}", err(&o));
    assert_eq!(fs::read(age_path(&w, "prod")).unwrap(), local);
    assert_eq!(state(&w).unwrap()["files"]["prod"], st["files"]["prod"]);
    // a remote file sealed for another name is refused as well
    let other = fs::read(age_path(&w, "other")).unwrap();
    fs::write(&doc, other).unwrap();
    let o = sync(&w);
    assert_eq!(code(&o), 4, "{}", err(&o));
    assert_eq!(fs::read(age_path(&w, "prod")).unwrap(), local);
}

#[test]
fn dry_run_changes_nothing() {
    let w1 = World::new();
    let w2 = World::new();
    let dir = stub_dir(&w1);
    w1.seed("remote", body("r").as_bytes());
    ok(&sync(&w1));
    w2.seed("local", body("l").as_bytes());
    let docs_before = documents(&w1, VAULT);
    let o = sync_at(&w2, &dir, &["--dry-run"]);
    ok(&o);
    assert!(err(&o).contains("upload local"), "{}", err(&o));
    assert!(err(&o).contains("pull remote"), "{}", err(&o));
    assert_eq!(documents(&w1, VAULT), docs_before);
    assert!(!age_path(&w2, "remote").exists());
    assert!(state(&w2).is_none());
    let log = fs::read_to_string(dir.join("argv.log")).unwrap();
    let last = log.lines().last().unwrap();
    assert!(last.starts_with("document list"), "{log}");
}

#[test]
fn op_missing() {
    let w = World::new();
    w.seed("prod", body("one").as_bytes());
    let before = fs::read(age_path(&w, "prod")).unwrap();
    let mut c = w.ee(&["sync"]);
    c.env("PATH", w.tmp.path().join("nothing-here"));
    let o = run(c);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(err(&o).contains("op"), "{}", err(&o));
    assert_eq!(fs::read(age_path(&w, "prod")).unwrap(), before);
    assert!(state(&w).is_none());
}

#[test]
fn signed_out_changes_nothing() {
    let w = World::new();
    w.seed("prod", body("one").as_bytes());
    let mut c = ee_op(&w, &["sync"]);
    c.env("OP_STUB_FAIL", "signedout");
    let o = run(c);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(err(&o).contains("signed in"), "{}", err(&o));
    assert!(state(&w).is_none());
}

#[test]
fn plain_files_reported_never_uploaded() {
    let w = World::new();
    w.seed("prod", body("one").as_bytes());
    let plain = w.plain("legacy", &body("plain"));
    let o = sync(&w);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(
        err(&o).contains("legacy: plain, run `ee migrate`"),
        "{}",
        err(&o)
    );
    // the encrypted one still syncs, the plain one stays as it was
    assert_eq!(documents(&w, VAULT).len(), 1);
    assert!(!argv_log(&w).contains("legacy"));
    assert_eq!(fs::read_to_string(&plain).unwrap(), body("plain"));
    assert!(!age_path(&w, "legacy").exists());
    assert_stub_clean(&stub_dir(&w));
}

/// `ee sync` while someone edits the item between our list and our version check.
fn sync_racing(w: &World) -> Output {
    let mut c = ee_op(w, &["sync"]);
    c.env("OP_STUB_BUMP_ON_ITEM", "1");
    let o = run(c);
    assert_eq!(out(&o), "");
    o
}

fn remove_remote(w: &World) {
    for d in documents(w, VAULT) {
        fs::remove_file(&d).unwrap();
        fs::remove_file(d.with_extension("title")).unwrap();
        fs::remove_file(d.with_extension("version")).unwrap();
    }
}

#[test]
fn trash_never_replaces_a_trashed_file() {
    let w = World::new();
    let mut trashed = vec![];
    for v in ["one", "two"] {
        w.seed("prod", body(v).as_bytes());
        ok(&sync(&w));
        trashed.push(fs::read(age_path(&w, "prod")).unwrap());
        remove_remote(&w);
        ok(&sync(&w));
        assert!(!age_path(&w, "prod").exists());
    }
    let mut got: Vec<Vec<u8>> = fs::read_dir(w.store().join(".trash"))
        .unwrap()
        .flatten()
        .map(|e| fs::read(e.path()).unwrap())
        .collect();
    got.sort();
    trashed.sort();
    assert_eq!(got, trashed);
}

#[test]
fn push_race_becomes_conflict() {
    let w = World::new();
    w.seed("prod", body("one").as_bytes());
    ok(&sync(&w));
    let remote_before = fs::read(&documents(&w, VAULT)[0]).unwrap();
    change(&w, "prod", &body("two"));
    let local = fs::read(age_path(&w, "prod")).unwrap();
    let o = sync_racing(&w);
    ok(&o);
    assert!(!argv_log(&w).contains("document edit"), "{}", argv_log(&w));
    assert_eq!(fs::read(&documents(&w, VAULT)[0]).unwrap(), remote_before);
    assert_eq!(fs::read(age_path(&w, "prod")).unwrap(), local);
    let conflicts: Vec<String> = fs::read_dir(w.store())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().into_string().unwrap())
        .filter(|n| n.starts_with("prod-conflict-") && n.ends_with(".age"))
        .collect();
    assert_eq!(conflicts.len(), 1, "{}", err(&o));
    let cname = conflicts[0].strip_suffix(".age").unwrap();
    assert_eq!(content(&w, cname), body("one"));
}

#[test]
fn archive_race_pulls_instead() {
    let w = World::new();
    w.seed("prod", body("one").as_bytes());
    ok(&sync(&w));
    let o = w.ee(&["rm", "prod"]).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    let o = sync_racing(&w);
    ok(&o);
    assert!(!argv_log(&w).contains("--archive"), "{}", argv_log(&w));
    assert_eq!(documents(&w, VAULT).len(), 1);
    assert_eq!(content(&w, "prod"), body("one"));
}

// ---- ee op setup / status / off ----

fn cfg(w: &World) -> serde_json::Value {
    serde_json::from_str(&fs::read_to_string(w.store().join("config.json")).unwrap()).unwrap()
}

fn assert_cfg_private(w: &World) {
    use std::os::unix::fs::PermissionsExt;
    let m = fs::metadata(w.store().join("config.json")).unwrap();
    assert_eq!(m.permissions().mode() & 0o777, 0o600);
}

fn op_cmd(w: &World, args: &[&str]) -> Output {
    let mut a = vec!["op"];
    a.extend_from_slice(args);
    let o = run(ee_op(w, &a));
    assert_eq!(out(&o), "", "ee op printed on stdout");
    o
}

#[test]
fn op_setup_creates_vault_config_key_and_syncs() {
    let w = World::new();
    w.seed("prod", body("one").as_bytes());
    let o = op_cmd(&w, &["setup"]);
    ok(&o);
    assert!(
        argv_log(&w).contains("vault create magic-ee"),
        "{}",
        argv_log(&w)
    );
    let c = cfg(&w);
    assert_eq!(c["op"]["auto_sync"], true);
    assert_eq!(c["op"]["vault"], "magic-ee");
    assert_cfg_private(&w);
    assert!(c["key_cmd"].is_array(), "{c}");
    assert_eq!(documents(&w, "Private").len(), 1);
    assert_eq!(documents(&w, VAULT).len(), 1);
    assert!(state(&w).is_some());
    assert_stub_clean(&stub_dir(&w).join(VAULT));
    assert!(!argv_log(&w).contains("EEK1"));
}

#[test]
fn op_setup_no_key_and_custom_vault() {
    let w = World::new();
    w.seed("prod", body("one").as_bytes());
    let o = op_cmd(
        &w,
        &["setup", "--no-key", "--vault", "mine", "--account", "acc"],
    );
    ok(&o);
    let c = cfg(&w);
    assert_eq!(c["op"]["vault"], "mine");
    assert_eq!(c["op"]["account"], "acc");
    assert!(c.get("key_cmd").is_none(), "{c}");
    assert!(documents(&w, "Private").is_empty());
    assert_eq!(documents(&w, "mine").len(), 1);
    assert!(argv_log(&w).contains("vault create mine --format json --account acc"));
}

#[test]
fn op_setup_is_idempotent() {
    let w = World::new();
    w.seed("prod", body("one").as_bytes());
    ok(&op_cmd(&w, &["setup", "--no-key"]));
    let before = argv_log(&w).matches("vault create").count();
    assert_eq!(before, 1);
    ok(&op_cmd(&w, &["setup", "--no-key"]));
    let log = argv_log(&w);
    assert_eq!(log.matches("vault create").count(), 1, "{log}");
    assert_eq!(log.matches("vault get").count(), 2, "{log}");
    assert_eq!(documents(&w, VAULT).len(), 1);
}

#[test]
fn op_setup_keeps_other_config_keys() {
    let w = World::new();
    w.seed("prod", body("one").as_bytes());
    fs::write(
        w.store().join("config.json"),
        r#"{"cache_ttl_min": 480, "op": {"key_vault": "K", "bin": "op"}}"#,
    )
    .unwrap();
    ok(&op_cmd(&w, &["setup", "--no-key"]));
    let c = cfg(&w);
    assert_eq!(c["op"]["key_vault"], "K");
    assert_eq!(c["op"]["bin"], "op");
    assert_eq!(c["op"]["auto_sync"], true);
}

#[test]
fn op_setup_signed_out() {
    let w = World::new();
    w.seed("prod", body("one").as_bytes());
    let cfgp = w.store().join("config.json");
    let before = fs::read(&cfgp).ok();
    let mut c = ee_op(&w, &["op", "setup"]);
    c.env("OP_STUB_FAIL", "signedout");
    let o = run(c);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(err(&o).contains("signed in"), "{}", err(&o));
    assert_eq!(fs::read(&cfgp).ok(), before);
}

#[test]
fn op_setup_missing_binary() {
    let w = World::new();
    let mut c = w.ee(&["op", "setup"]);
    c.env("PATH", w.tmp.path().join("nothing-here"));
    let o = run(c);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(
        err(&o).contains("`op` not found; install it"),
        "{}",
        err(&o)
    );
}

#[test]
fn op_status_counts_and_off() {
    let w = World::new();
    // not set up
    let o = op_cmd(&w, &["status"]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("ee op setup"), "{}", err(&o));

    w.seed("a", body("one").as_bytes());
    w.seed("b", body("two").as_bytes());
    ok(&op_cmd(&w, &["setup", "--no-key"]));
    let o = op_cmd(&w, &["status"]);
    ok(&o);
    let e = err(&o);
    assert!(e.contains("auto_sync: true"), "{e}");
    assert!(e.contains("vault reachable: yes"), "{e}");
    assert!(e.contains("2 synced, 0 pending, 0 conflicts"), "{e}");

    change(&w, "b", &body("three"));
    w.seed("c-conflict-5", body("x").as_bytes());
    w.seed("d-conflict-y", body("y").as_bytes());
    let e = err(&op_cmd(&w, &["status"]));
    assert!(e.contains("1 synced, 2 pending, 1 conflicts"), "{e}");
    assert!(!e.contains("plain (not synced"), "{e}");
    w.plain("legacy", &body("plain"));
    let e = err(&op_cmd(&w, &["status"]));
    assert!(e.contains("plain (not synced, run ee migrate): 1"), "{e}");

    // unreachable vault: error exit
    fs::remove_dir_all(stub_dir(&w).join(VAULT)).unwrap();
    let o = op_cmd(&w, &["status"]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("vault reachable: no"), "{}", err(&o));

    ok(&op_cmd(&w, &["off"]));
    assert_cfg_private(&w);
    let c = cfg(&w);
    assert_eq!(c["op"]["auto_sync"], false);
    assert_eq!(c["op"]["vault"], "magic-ee");
}
