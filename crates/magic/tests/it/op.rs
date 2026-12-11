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

/// Marks op sync as configured (`ee rm`/`ee mv` then record tombstones).
fn enable_op(w: &World) {
    fs::create_dir_all(w.store()).unwrap();
    let p = w.store().join("config.json");
    let mut c: serde_json::Value = fs::read_to_string(&p)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    c["op"] = serde_json::json!({});
    fs::write(&p, serde_json::to_string(&c).unwrap()).unwrap();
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
fn manual_delete_without_tombstone_restores() {
    let w = World::new();
    enable_op(&w);
    w.seed("prod", body("one").as_bytes());
    ok(&sync(&w));
    fs::remove_file(age_path(&w, "prod")).unwrap();
    ok(&sync_at(&w, &stub_dir(&w), &["--yes"]));
    assert_eq!(documents(&w, VAULT).len(), 1);
    assert_eq!(content(&w, "prod"), body("one"));
    assert!(!argv_log(&w).contains("--archive"));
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

// ---- auto-sync ----

fn auto_world() -> World {
    let w = World::new();
    ok(&op_cmd(&w, &["setup", "--no-key", "--vault", VAULT]));
    w
}

/// `ee new <name> --from -` with the stub on PATH.
fn new_auto(w: &World, name: &str, text: &str, fail: Option<&str>) -> Output {
    use std::io::Write;
    use std::process::Stdio;
    let mut c = ee_op(w, &["new", name, "--from", "-"]);
    if let Some(f) = fail {
        c.env("OP_STUB_FAIL", f);
    }
    let mut ch = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    ch.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
    let o = ch.wait_with_output().unwrap();
    assert_eq!(out(&o), "");
    o
}

fn titles(w: &World) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(stub_dir(w).join(VAULT))
        .unwrap()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "title"))
        .map(|e| fs::read_to_string(e.path()).unwrap())
        .collect();
    v.sort();
    v
}

fn pending(w: &World) -> Vec<String> {
    state(w)
        .and_then(|s| s.get("pending").cloned())
        .map(|p| serde_json::from_value(p).unwrap())
        .unwrap_or_default()
}

#[test]
fn auto_sync_new_edit_rm_mv() {
    let w = auto_world();
    let o = new_auto(&w, "prod", &body("one"), None);
    ok(&o);
    assert_eq!(titles(&w), ["ee/prod"]);
    assert_eq!(err(&o).matches("warning").count(), 0, "{}", err(&o));

    let o = ee_op(&w, &["mv", "prod", "dev"]).output().unwrap();
    ok(&o);
    assert_eq!(titles(&w), ["ee/dev"]);
    assert!(
        stub_dir(&w).join(VAULT).join(".archive").is_dir(),
        "old item archived"
    );

    let o = ee_op(&w, &["rm", "dev"]).output().unwrap();
    ok(&o);
    assert!(titles(&w).is_empty());
    assert!(pending(&w).is_empty());
}

#[test]
fn auto_sync_edit_pushes_the_change() {
    let w = auto_world();
    ok(&new_auto(&w, "prod", &body("one"), None));
    let before = documents(&w, VAULT);
    assert_eq!(before.len(), 1);
    let bytes = fs::read(&before[0]).unwrap();
    // a fake editor that rewrites the file
    let ed = w.tmp.path().join("ed.sh");
    fs::write(
        &ed,
        format!("#!/bin/sh\nprintf 'A=two\\nM={MARKER}\\n' > \"$1\"\n"),
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&ed, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let o = ee_op(&w, &["edit", "prod"])
        .env("EDITOR", &ed)
        .env("VISUAL", &ed)
        .output()
        .unwrap();
    ok(&o);
    assert_eq!(err(&o).matches("warning").count(), 0, "{}", err(&o));
    assert_eq!(content(&w, "prod"), body("two"));
    assert_eq!(titles(&w), ["ee/prod"]);
    assert_ne!(fs::read(&documents(&w, VAULT)[0]).unwrap(), bytes);
}

#[test]
fn auto_sync_failure_warns_records_pending_and_sync_clears() {
    let w = auto_world();
    let o = new_auto(&w, "prod", &body("one"), Some("signedout"));
    ok(&o);
    let e = err(&o);
    assert_eq!(
        e.matches("warning: 1Password sync failed").count(),
        1,
        "{e}"
    );
    assert!(e.contains("run `ee sync`"), "{e}");
    assert_eq!(pending(&w), ["prod"]);
    assert!(titles(&w).is_empty());
    let o = op_cmd(&w, &["status"]);
    assert!(err(&o).contains("0 synced, 1 pending"), "{}", err(&o));

    ok(&sync(&w));
    assert_eq!(titles(&w), ["ee/prod"]);
    assert!(pending(&w).is_empty());
}

#[test]
fn auto_sync_off_never_calls_op() {
    let w = World::new();
    // no op config at all
    ok(&run(ee_op(&w, &["ls"])));
    new_then_clean(&w);
    // configured but off
    ok(&op_cmd(&w, &["setup", "--no-key"]));
    ok(&op_cmd(&w, &["off"]));
    let _ = fs::remove_file(stub_dir(&w).join("argv.log"));
    let o = new_auto(&w, "x", &body("x"), None);
    ok(&o);
    assert_eq!(argv_log(&w), "");
    ok(&run(ee_op(&w, &["rm", "x"])));
    assert_eq!(argv_log(&w), "");
}

fn new_then_clean(w: &World) {
    let o = new_auto(w, "n", &body("n"), None);
    ok(&o);
    assert_eq!(argv_log(w), "");
    ok(&run(ee_op(w, &["rm", "n"])));
    assert_eq!(argv_log(w), "");
}

#[test]
fn sourcing_never_calls_op() {
    let w = auto_world();
    ok(&new_auto(&w, "prod", &body("one"), None));
    let _ = fs::remove_file(stub_dir(&w).join("argv.log"));
    for args in [
        vec!["prod"],
        vec!["use", "prod"],
        vec!["ls"],
        vec!["decrypt", "prod"],
        vec!["exec", "prod", "--", "true"],
    ] {
        let o = ee_op(&w, &args).output().unwrap();
        assert_eq!(code(&o), 0, "{args:?}: {}", err(&o));
        assert_eq!(argv_log(&w), "", "{args:?}");
    }
}

#[test]
fn auto_sync_failed_command_never_calls_op() {
    let w = auto_world();
    let _ = fs::remove_file(stub_dir(&w).join("argv.log"));
    let o = ee_op(&w, &["rm", "missing"]).output().unwrap();
    assert_ne!(code(&o), 0);
    assert_eq!(argv_log(&w), "");
}

#[test]
fn auto_sync_migrate_uploads_the_new_files() {
    let w = auto_world();
    w.plain("legacy", &body("plain"));
    let o = ee_op(&w, &["migrate"]).output().unwrap();
    ok(&o);
    assert_eq!(titles(&w), ["ee/legacy"], "{}", err(&o));
    assert_eq!(err(&o).matches("warning: 1Password").count(), 0);
    assert_stub_clean(&stub_dir(&w).join(VAULT));
}

#[test]
fn auto_sync_two_failing_names_warn_once() {
    let w = auto_world();
    w.plain("one", &body("1"));
    w.plain("two", &body("2"));
    let mut cmd = ee_op(&w, &["migrate"]);
    cmd.env("OP_STUB_FAIL", "signedout");
    let o = cmd.output().unwrap();
    ok(&o);
    let e = err(&o);
    assert_eq!(
        e.matches("warning: 1Password sync failed").count(),
        1,
        "{e}"
    );
    assert_eq!(pending(&w), ["one", "two"]);
    ok(&sync(&w));
    assert_eq!(titles(&w), ["ee/one", "ee/two"]);
    assert!(pending(&w).is_empty());
}

/// `ee <args>` with the stub, `key` as the only key source and `stdin` fed.
fn with_key(w: &World, args: &[&str], stdin: &str, key: Option<&Path>) -> Output {
    use std::io::Write;
    use std::process::Stdio;
    let mut cmd = ee_op(w, args);
    cmd.env_remove("MAGIC_EE_KEY_FILE");
    if let Some(k) = key {
        cmd.env("MAGIC_EE_KEY_FILE", k);
    }
    let mut ch = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let _ = ch.stdin.take().unwrap().write_all(stdin.as_bytes());
    let o = ch.wait_with_output().unwrap();
    assert!(!err(&o).contains("EEK1"), "{}", err(&o));
    o
}

#[test]
fn auto_sync_after_rotate_with_locked_key_warns_and_keeps_pending() {
    const PASS: &str = "correct horse test only";
    let w = World::new();
    let pw = format!("{PASS}\n");
    let export = |name: &str| {
        let f = w.tmp.path().join(name);
        let o = with_key(
            &w,
            &[
                "key",
                "export",
                "--out",
                f.to_str().unwrap(),
                "--passphrase-stdin",
            ],
            &pw,
            None,
        );
        ok(&o);
        f
    };
    ok(&with_key(
        &w,
        &["key", "init", "--passphrase-stdin", "--no-keyring"],
        &pw,
        None,
    ));
    let old = export("old");
    ok(&with_key(
        &w,
        &["op", "setup", "--no-key", "--vault", VAULT],
        "",
        Some(&old),
    ));
    for n in ["a", "b"] {
        ok(&with_key(
            &w,
            &["new", n, "--from", "-"],
            &body(n),
            Some(&old),
        ));
    }
    assert_eq!(titles(&w), ["ee/a", "ee/b"]);
    assert!(pending(&w).is_empty());

    // The rotated key is only in the passphrase slot: auto-sync cannot ask.
    let o = with_key(&w, &["key", "rotate", "--passphrase-stdin"], &pw, None);
    ok(&o);
    let e = err(&o);
    assert_eq!(
        e.matches("warning: 1Password sync failed").count(),
        1,
        "{e}"
    );
    assert_eq!(pending(&w), ["a", "b"]);

    // A full sync with the new key pushes both and clears the list.
    let new = export("new");
    ok(&with_key(&w, &["sync"], "", Some(&new)));
    assert!(pending(&w).is_empty());
}

const REMIND: &str = "file(s) not in 1Password yet; run `ee sync`";

#[test]
fn auto_sync_retries_pending_names() {
    let w = auto_world();
    ok(&new_auto(&w, "a", &body("1"), Some("signedout")));
    assert_eq!(pending(&w), ["a"]);
    assert!(titles(&w).is_empty());
    let o = new_auto(&w, "b", &body("2"), None);
    ok(&o);
    assert_eq!(err(&o).matches("warning").count(), 0, "{}", err(&o));
    assert_eq!(titles(&w), ["ee/a", "ee/b"]);
    assert!(pending(&w).is_empty());
}

#[test]
fn pending_reminder_without_calling_op() {
    let w = auto_world();
    let o = new_auto(&w, "a", &body("1"), Some("signedout"));
    // after a failed auto-sync the warning is enough
    assert!(!err(&o).contains(REMIND), "{}", err(&o));
    let _ = fs::remove_file(stub_dir(&w).join("argv.log"));
    let o = run(ee_op(&w, &["ls"]));
    ok(&o);
    assert_eq!(out(&o), "");
    assert!(err(&o).contains(&format!("1 {REMIND}")), "{}", err(&o));
    assert_eq!(argv_log(&w), "");
    // sourcing path: stdout clean, no reminder
    let o = run(ee_op(&w, &["a"]));
    assert!(!err(&o).contains(REMIND), "{}", err(&o));
    assert!(!out(&o).contains("not in 1Password"));
    // status
    let o = op_cmd(&w, &["status"]);
    assert!(err(&o).contains(&format!("1 {REMIND}")), "{}", err(&o));
    // a store-changing command that syncs fine clears it, no reminder
    let o = new_auto(&w, "b", &body("2"), None);
    assert!(!err(&o).contains(REMIND), "{}", err(&o));
    assert!(!err(&run(ee_op(&w, &["ls"]))).contains(REMIND));
    // auto_sync off: no reminder
    ok(&op_cmd(&w, &["off"]));
    assert!(!err(&run(ee_op(&w, &["ls"]))).contains(REMIND));
}

#[test]
fn signed_out_names_both_fixes() {
    let w = World::new();
    w.seed("prod", body("one").as_bytes());
    let mut c = ee_op(&w, &["sync"]);
    c.env("OP_STUB_FAIL", "signedout");
    let o = run(c);
    assert_eq!(code(&o), 1, "{}", err(&o));
    let e = err(&o);
    assert!(e.contains("unlock the 1Password app"), "{e}");
    assert!(e.contains("eval $(op signin)"), "{e}");
}

/// Three documents in a shared vault, pushed from a first world.
fn fresh_vault() -> (World, PathBuf) {
    let w1 = World::new();
    let dir = stub_dir(&w1);
    for n in ["a", "b", "c"] {
        w1.seed(n, body(n).as_bytes());
    }
    ok(&sync(&w1));
    assert_eq!(documents(&w1, VAULT).len(), 3);
    (w1, dir)
}

#[test]
fn fresh_machine_pulls_all_with_key_file() {
    let (_w1, dir) = fresh_vault();
    let w2 = World::new();
    assert!(!w2.store().join(".ee_sync.json").exists());
    ok(&sync_at(&w2, &dir, &[]));
    for n in ["a", "b", "c"] {
        assert!(age_path(&w2, n).is_file(), "{n}");
        assert_eq!(content(&w2, n), body(n));
    }
    let st = state(&w2).unwrap();
    for n in ["a", "b", "c"] {
        assert!(st["files"][n].is_object(), "{st}");
    }
    // a second sync makes no content calls
    let before = fs::read_to_string(dir.join("argv.log")).unwrap();
    ok(&sync_at(&w2, &dir, &[]));
    let log = fs::read_to_string(dir.join("argv.log")).unwrap();
    let new = &log[before.len()..];
    for c in ["document get", "document edit", "document create"] {
        assert!(!new.contains(c), "{c}: {new}");
    }
    assert_stub_clean(&dir);
}

#[test]
fn fresh_machine_without_key_is_locked() {
    let (_w1, dir) = fresh_vault();
    let w2 = World::new();
    let mut c = ee_op_at(&w2, &dir, &["sync"]);
    c.env_remove("MAGIC_EE_KEY_FILE");
    let o = run(c);
    assert_eq!(code(&o), 3, "{}", err(&o));
    let files: Vec<_> = fs::read_dir(w2.store())
        .map(|rd| rd.flatten().map(|e| e.file_name()).collect())
        .unwrap_or_default();
    assert!(
        files.iter().all(|f| !f.to_string_lossy().ends_with(".age")),
        "{files:?}"
    );
}

// ---- refresh before use ----

fn set_auto_sync(w: &World, on: bool) {
    let p = w.store().join("config.json");
    let mut c: serde_json::Value = serde_json::from_str(&fs::read_to_string(&p).unwrap()).unwrap();
    c["op"]["auto_sync"] = serde_json::json!(on);
    fs::write(&p, serde_json::to_string(&c).unwrap()).unwrap();
}

fn set_checked(w: &World, t: u64) {
    let p = w.store().join(".ee_sync.json");
    let mut s: serde_json::Value = serde_json::from_str(&fs::read_to_string(&p).unwrap()).unwrap();
    s["checked"] = serde_json::json!(t);
    fs::write(&p, serde_json::to_string(&s).unwrap()).unwrap();
}

#[test]
fn refresh_before_use_pulls_once_per_interval() {
    let w1 = World::new();
    let w2 = World::new();
    let dir = stub_dir(&w1);
    w1.seed("prod", body("one").as_bytes());
    ok(&sync(&w1));
    enable_op(&w2);
    set_auto_sync(&w2, true);
    ok(&sync_at(&w2, &dir, &[]));
    change(&w1, "prod", &body("two"));
    ok(&sync(&w1));
    // w2 has not looked for a day: decrypt refreshes first
    set_checked(&w2, 1);
    let o = run(ee_op_at(&w2, &dir, &["decrypt", "prod"]));
    ok(&o);
    assert_eq!(out(&o), body("two"));
    assert_eq!(state(&w2).unwrap()["files"]["prod"]["version"], 2);
    // within the interval: no op call at all, for decrypt and exec
    let calls = argv_log(&w1);
    let o = run(ee_op_at(&w2, &dir, &["decrypt", "prod"]));
    ok(&o);
    ok(&run(ee_op_at(&w2, &dir, &["exec", "prod", "--", "true"])));
    assert_eq!(argv_log(&w1), calls);
    // `ee op off` and the switch disable it
    set_checked(&w2, 1);
    let mut c = ee_op_at(&w2, &dir, &["ls"]);
    c.env("MAGIC_EE_NO_REFRESH", "1");
    ok(&run(c));
    assert_eq!(argv_log(&w1), calls);
    set_auto_sync(&w2, false);
    let calls = argv_log(&w1);
    ok(&run(ee_op_at(&w2, &dir, &["ls"])));
    ok(&run(ee_op_at(&w2, &dir, &["decrypt", "prod"])));
    assert_eq!(argv_log(&w1), calls);
}
