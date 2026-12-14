//! `magic drive` (`dr`) through the binary against the fake `tests/it/bin/rclone`.
//! `read_secret` / `write_secret` round trips and the locked exit (3) are unit tests in
//! `src/cmd/env.rs`.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::common::{World, code, err, out};

pub struct D {
    pub w: World,
}

impl D {
    pub fn new() -> D {
        let d = D { w: World::new() };
        for x in ["bin", "fake", "config", "state", "local"] {
            fs::create_dir_all(d.t().join(x)).unwrap();
        }
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/it/bin/rclone");
        fs::copy(src, d.t().join("bin/rclone")).unwrap();
        d
    }

    fn t(&self) -> &Path {
        self.w.tmp.path()
    }

    fn local(&self) -> PathBuf {
        self.t().join("local")
    }

    fn log_path(&self) -> PathBuf {
        self.t().join("rclone.log")
    }

    fn log(&self) -> String {
        fs::read_to_string(self.log_path()).unwrap_or_default()
    }

    fn clear_log(&self) {
        let _ = fs::remove_file(self.log_path());
    }

    /// Subcommand names of every logged call, in order.
    fn subs(&self) -> Vec<String> {
        self.log()
            .lines()
            .map(|l| l.split_whitespace().next().unwrap_or("").to_string())
            .collect()
    }

    fn bisync_lines(&self) -> Vec<String> {
        self.log()
            .lines()
            .filter(|l| l.starts_with("bisync "))
            .map(String::from)
            .collect()
    }

    /// `$FAKE_RCLONE_DIR/<sub>.<ext>`.
    fn fake(&self, sub: &str, ext: &str, content: &str) {
        fs::write(self.t().join(format!("fake/{sub}.{ext}")), content).unwrap();
    }

    fn unfake(&self, sub: &str, ext: &str) {
        let _ = fs::remove_file(self.t().join(format!("fake/{sub}.{ext}")));
    }

    fn config_file(&self) -> PathBuf {
        self.t().join("config/magic/drive.toml")
    }

    fn state(&self, name: &str) -> serde_json::Value {
        let p = self.t().join(format!("state/magic/drive/{name}.json"));
        serde_json::from_str(&fs::read_to_string(p).unwrap()).unwrap()
    }

    pub fn cmd(&self, args: &[&str]) -> Command {
        let path = format!("{}:/usr/bin:/bin", self.t().join("bin").display());
        let mut c = Command::new(env!("CARGO_BIN_EXE_magic"));
        c.arg("drive")
            .args(args)
            .env_clear()
            .env("PATH", path)
            .env("HOME", self.w.home())
            .env("XDG_CONFIG_HOME", self.t().join("config"))
            .env("XDG_STATE_HOME", self.t().join("state"))
            .env("XDG_DATA_HOME", self.w.data())
            .env("XDG_RUNTIME_DIR", self.w.runtime())
            .env("MAGIC_EE_KEY_FILE", self.w.key_file())
            .env("MAGIC_EE_NO_KEYRING", "1")
            .env("MAGIC_EE_NO_CACHE", "1")
            .env("MAGIC_EE_NO_TTY", "1")
            .env("FAKE_RCLONE_LOG", self.log_path())
            .env("FAKE_RCLONE_DIR", self.t().join("fake"))
            .stdin(Stdio::null());
        c
    }

    pub fn run(&self, args: &[&str]) -> Output {
        self.cmd(args).output().unwrap()
    }

    fn run_stdin(&self, args: &[&str], input: &str) -> Output {
        let mut child = self
            .cmd(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    /// `init docs <local> box:docs --host hosta` with a local file (push), log cleared after.
    fn init_push(&self) {
        fs::write(self.local().join("a.txt"), "a").unwrap();
        let local = self.local();
        let o = self.run(&[
            "init",
            "docs",
            local.to_str().unwrap(),
            "box:docs",
            "--host",
            "hosta",
        ]);
        assert_eq!(code(&o), 0, "{}", err(&o));
        self.clear_log();
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn has_hex64(s: &str) -> bool {
    s.split(|c: char| !c.is_ascii_hexdigit())
        .any(|t| t.len() >= 64)
}

#[test]
fn version_floor_exits_1_naming_the_floor() {
    let d = D::new();
    let local = d.local();
    let o = d
        .cmd(&["init", "docs", local.to_str().unwrap(), "box:docs"])
        .env("FAKE_RCLONE_VERSION", "rclone v1.75.0")
        .output()
        .unwrap();
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(err(&o).contains("1.76.0"), "{}", err(&o));
    assert_eq!(d.subs(), ["version"]);
    assert!(!d.config_file().exists());
}

#[test]
fn rclone_missing_exits_1() {
    let d = D::new();
    fs::remove_file(d.t().join("bin/rclone")).unwrap();
    let o = d
        .cmd(&["once"])
        .env("PATH", d.t().join("bin"))
        .output()
        .unwrap();
    // No drives: nothing to do even without rclone.
    assert_eq!(code(&o), 0, "{}", err(&o));
    let local = d.local();
    let o = d
        .cmd(&["init", "docs", local.to_str().unwrap(), "box:docs"])
        .env("PATH", d.t().join("bin"))
        .output()
        .unwrap();
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(err(&o).contains("rclone"), "{}", err(&o));
}

#[test]
fn init_push_writes_config_key_check_files_state() {
    let d = D::new();
    fs::write(d.local().join("a.txt"), "a").unwrap();
    let local = d.local();
    let o = d.run(&[
        "init",
        "docs",
        local.to_str().unwrap(),
        "box:docs",
        "--host",
        "HostA",
    ]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(out(&o), "");
    assert_eq!(
        d.subs(),
        [
            "version", "obscure", "obscure", "lsf", "mkdir", "touch", "bisync"
        ]
    );
    let log = d.log();
    assert!(log.contains("lsf MAGICDRIVE_DOCS:data"), "{log}");
    assert!(log.contains("mkdir MAGICDRIVE_DOCS:data |"), "{log}");
    assert!(
        log.contains("touch MAGICDRIVE_DOCS:data/.magic-drive |"),
        "{log}"
    );
    let b = &d.bisync_lines()[0];
    assert!(b.contains("--resync --resync-mode path1"), "{b}");
    assert!(!b.contains("--check-access"), "{b}");
    assert!(!b.contains("--dry-run"), "{b}");
    assert!(b.contains("conflict-hosta-{DateOnly}"), "{b}");
    assert!(b.contains("RCLONE_CONFIG_MAGICDRIVE_DOCS_PASSWORD "), "{b}");
    assert!(b.contains("RCLONE_CONFIG_MAGICDRIVE_DOCS_PASSWORD2"), "{b}");
    assert!(!has_hex64(&log), "{log}");
    let cfg = fs::read_to_string(d.config_file()).unwrap();
    assert!(cfg.contains("name = \"docs\""), "{cfg}");
    assert!(cfg.contains("host = \"hosta\""), "{cfg}");
    assert!(d.local().join(".magic-drive").is_file());
    assert!(d.w.store().join("drive-docs.age").is_file());
    let st = d.state("docs");
    assert_eq!(st["status"], "ok");
    assert_eq!(st["last_exit"], 0);
    assert_eq!(st["filters_sha256"].as_str().unwrap().len(), 64);
    assert_eq!(st["key_exported"], false);
    let filters = fs::read_to_string(d.t().join("state/magic/drive/docs/filters.txt")).unwrap();
    assert!(filters.contains("+ /.magic-drive"), "{filters}");

    // Same name again: refused, config untouched, no rclone call.
    d.clear_log();
    let o = d.run(&["init", "docs", local.to_str().unwrap(), "box:other"]);
    assert_eq!(code(&o), 2, "{}", err(&o));
    assert_eq!(fs::read_to_string(d.config_file()).unwrap(), cfg);
    assert_eq!(d.log(), "");
}

#[test]
fn init_pull_when_local_missing() {
    let d = D::new();
    d.fake("lsf", "out", "x.txt\n.magic-drive\n");
    let local = d.t().join("newdir");
    let o = d.run(&[
        "init",
        "docs",
        local.to_str().unwrap(),
        "box:docs",
        "--host",
        "hostb",
    ]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let b = &d.bisync_lines()[0];
    assert!(b.contains("--resync-mode path2"), "{b}");
    assert!(local.join(".magic-drive").is_file());
}

#[test]
fn init_refuses_two_non_empty_sides() {
    let d = D::new();
    d.fake("lsf", "out", "x.txt\n");
    fs::write(d.local().join("a.txt"), "a").unwrap();
    let local = d.local();
    let o = d.run(&["init", "docs", local.to_str().unwrap(), "box:docs"]);
    assert_eq!(code(&o), 2, "{}", err(&o));
    assert!(err(&o).contains("--merge"), "{}", err(&o));
    assert!(d.bisync_lines().is_empty());
    assert!(!d.config_file().exists());
    assert!(!d.local().join(".magic-drive").exists());
    assert!(!d.w.store().join("drive-docs.age").exists());
}

#[test]
fn init_merge_shows_dry_run_then_needs_yes() {
    let d = D::new();
    d.fake("lsf", "out", "x.txt\n");
    fs::write(d.local().join("a.txt"), "a").unwrap();
    let local = d.local();
    let args = [
        "init",
        "docs",
        local.to_str().unwrap(),
        "box:docs",
        "--merge",
    ];
    let o = d.run(&args);
    assert_eq!(code(&o), 2, "{}", err(&o));
    assert!(err(&o).contains("--yes"), "{}", err(&o));
    let b = d.bisync_lines();
    assert_eq!(b.len(), 1, "{b:?}");
    assert!(b[0].contains("--resync-mode newer"), "{}", b[0]);
    assert!(b[0].contains("--dry-run"), "{}", b[0]);
    assert!(!d.config_file().exists());

    d.clear_log();
    let mut yes = args.to_vec();
    yes.push("--yes");
    let o = d.run(&yes);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let b = d.bisync_lines();
    assert_eq!(b.len(), 2, "{b:?}");
    assert!(b[0].contains("--dry-run"));
    assert!(b[1].contains("--resync-mode newer") && !b[1].contains("--dry-run"));
    assert_eq!(d.state("docs")["status"], "ok");
}

#[test]
fn init_failure_writes_no_state_and_retry_works() {
    let d = D::new();
    d.fake("bisync", "exit", "1");
    fs::write(d.local().join("a.txt"), "a").unwrap();
    let local = d.local();
    let o = d.run(&["init", "docs", local.to_str().unwrap(), "box:docs"]);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(!d.config_file().exists());
    assert!(!d.t().join("state/magic/drive/docs.json").exists());

    // A retry is a fresh init, not a held one.
    d.unfake("bisync", "exit");
    let o = d.run(&["init", "docs", local.to_str().unwrap(), "box:docs"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(d.state("docs")["status"], "ok");
}

#[test]
fn held_dry_run_runs_the_dry_bisync_without_lease_or_state() {
    let d = D::new();
    d.init_push();
    d.fake("bisync", "exit", "1");
    d.fake(
        "bisync",
        "err",
        "ERROR : Safety abort: too many deletes (>25%, 9 of 10) on Path1\n",
    );
    let o = d.run(&["once", "docs"]);
    assert_eq!(code(&o), 4, "{}", err(&o));
    assert_eq!(d.state("docs")["status"], "held");
    let before = d.state("docs");

    d.clear_log();
    d.unfake("bisync", "exit");
    d.unfake("bisync", "err");
    let o = d.run(&["once", "docs", "--dry-run"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(d.bisync_lines().len(), 1, "{}", d.log());
    assert!(d.bisync_lines()[0].contains("--dry-run"));
    assert!(!d.subs().contains(&"touch".to_string()));
    assert_eq!(d.state("docs"), before);
}

#[test]
fn resync_failure_classified() {
    let d = D::new();
    d.init_push();
    d.fake("bisync", "dryexit", "0");
    d.fake("bisync", "exit", "1");
    let o = d.run(&["resync", "docs", "--from", "local", "--yes"]);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert_eq!(d.state("docs")["status"], "error");
    assert!(d.subs().contains(&"deletefile".to_string()), "{}", d.log());

    d.fake("bisync", "exit", "7");
    let o = d.run(&["resync", "docs", "--from", "local", "--yes"]);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert_eq!(d.state("docs")["status"], "needs resync");
}

#[test]
fn once_call_order_and_no_secret_in_argv() {
    let d = D::new();
    d.init_push();
    let o = d.run(&["once", "docs"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(out(&o), "");
    assert_eq!(
        d.subs(),
        [
            "version",
            "obscure",
            "obscure",
            "lsf",
            "touch",
            "lsf",
            "bisync",
            "deletefile"
        ]
    );
    let log = d.log();
    let lines: Vec<&str> = log.lines().collect();
    assert!(lines[3].starts_with("lsf MAGICDRIVE_DOCS:lease"), "{log}");
    let touch = lines[4].split_whitespace().nth(1).unwrap();
    assert!(touch.starts_with("MAGICDRIVE_DOCS:lease/hosta."), "{log}");
    assert!(
        lines[7].starts_with(&format!("deletefile {touch} ")),
        "{log}"
    );
    let b = &d.bisync_lines()[0];
    assert!(
        b.contains("--check-access --check-filename .magic-drive"),
        "{b}"
    );
    assert!(b.contains("--max-delete 25"), "{b}");
    assert!(!b.contains("--resync") && !b.contains("--force"), "{b}");
    assert!(!has_hex64(&log), "{log}");
    let st = d.state("docs");
    assert_eq!(st["status"], "ok");
    assert!(st["last_run"].as_u64().unwrap() >= now() - 60);

    // The exported key's hex is nowhere in the log.
    let o = d.run(&["key", "export", "docs", "--yes"]);
    let text = out(&o);
    let hex = text
        .lines()
        .find_map(|l| l.strip_prefix("# plain password: "))
        .unwrap();
    assert!(!log.contains(hex));
}

#[test]
fn foreign_fresh_lease_skips_without_bisync() {
    let d = D::new();
    d.init_push();
    d.fake("lsf", "out", &format!("hostb.{}\n", now()));
    let o = d.run(&["once", "docs"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(err(&o).contains("hostb"), "{}", err(&o));
    assert!(d.bisync_lines().is_empty(), "{}", d.log());
    assert!(!d.subs().contains(&"touch".to_string()));

    // A stale foreign lease does not stop the run.
    d.clear_log();
    d.fake("lsf", "out", &format!("hostb.{}\n", now() - 3600));
    let o = d.run(&["once", "docs"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(d.bisync_lines().len(), 1);
}

#[test]
fn bisync_exit_7_blocks_until_resync() {
    let d = D::new();
    d.init_push();
    d.fake("bisync", "exit", "7");
    let o = d.run(&["once", "docs"]);
    assert_eq!(code(&o), 4, "{}", err(&o));
    assert_eq!(d.state("docs")["status"], "blocked");
    assert!(d.subs().contains(&"deletefile".to_string()), "{}", d.log());
    assert!(err(&o).contains("drive resync docs"), "{}", err(&o));

    d.clear_log();
    d.unfake("bisync", "exit");
    let o = d.run(&["once", "docs"]);
    assert_eq!(code(&o), 4, "{}", err(&o));
    assert!(d.bisync_lines().is_empty(), "{}", d.log());

    // --force only helps from held.
    let o = d.run(&["once", "docs", "--force"]);
    assert_eq!(code(&o), 4, "{}", err(&o));
    assert!(d.bisync_lines().is_empty(), "{}", d.log());
}

#[test]
fn lst_err_in_workdir_blocks() {
    let d = D::new();
    d.init_push();
    let wd = d.t().join("state/magic/drive/docs/bisync");
    fs::create_dir_all(&wd).unwrap();
    fs::write(wd.join("x..MD{abc}_data.path1.lst-err"), "").unwrap();
    d.fake("bisync", "exit", "2");
    let o = d.run(&["once", "docs"]);
    assert_eq!(code(&o), 4, "{}", err(&o));
    assert_eq!(d.state("docs")["status"], "blocked");

    // resync clears the stale listings so the next run is not blocked again.
    d.unfake("bisync", "exit");
    let o = d.run(&["resync", "docs", "--from", "local", "--yes"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(d.state("docs")["status"], "ok");
    let o = d.run(&["once", "docs"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
}

#[test]
fn delete_cap_holds_and_force_releases() {
    let d = D::new();
    d.init_push();
    d.fake("bisync", "exit", "1");
    d.fake(
        "bisync",
        "err",
        "ERROR : Safety abort: too many deletes (>25%, 9 of 10) on Path1\nFailed to bisync: too many deletes\n",
    );
    let o = d.run(&["once", "docs"]);
    assert_eq!(code(&o), 4, "{}", err(&o));
    assert!(err(&o).contains("too many deletes"), "{}", err(&o));
    assert_eq!(d.state("docs")["status"], "held");

    d.clear_log();
    let o = d.run(&["once", "docs"]);
    assert_eq!(code(&o), 4, "{}", err(&o));
    assert!(d.bisync_lines().is_empty());

    d.unfake("bisync", "exit");
    d.unfake("bisync", "err");
    let o = d.run(&["once", "docs", "--force"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let b = d.bisync_lines();
    assert_eq!(b.len(), 1);
    assert!(b[0].contains("--force"), "{}", b[0]);
    assert_eq!(d.state("docs")["status"], "ok");
}

#[test]
fn other_failure_is_error_exit_1() {
    let d = D::new();
    d.init_push();
    d.fake("bisync", "exit", "1");
    let o = d.run(&["once", "docs"]);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert_eq!(d.state("docs")["status"], "error");
    assert!(d.subs().contains(&"deletefile".to_string()), "{}", d.log());
    // error does not block the next run
    d.unfake("bisync", "exit");
    let o = d.run(&["once", "docs"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
}

#[test]
fn changed_exclude_needs_resync() {
    let d = D::new();
    d.init_push();
    let cfg = fs::read_to_string(d.config_file()).unwrap();
    let changed = cfg.replace("\".DS_Store\"]", "\".DS_Store\", \"*.tmp\"]");
    assert_ne!(cfg, changed);
    fs::write(d.config_file(), changed).unwrap();
    let o = d.run(&["once", "docs"]);
    assert_eq!(code(&o), 4, "{}", err(&o));
    assert!(err(&o).contains("drive resync"), "{}", err(&o));
    assert!(d.bisync_lines().is_empty(), "{}", d.log());
    assert_eq!(d.state("docs")["status"], "needs resync");

    let o = d.run(&["resync", "docs", "--from", "newer", "--yes"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let o = d.run(&["once", "docs"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let f = fs::read_to_string(d.t().join("state/magic/drive/docs/filters.txt")).unwrap();
    assert!(f.contains("- *.tmp"), "{f}");
}

#[test]
fn once_dry_run_takes_no_lease_writes_no_state() {
    let d = D::new();
    d.init_push();
    let before = d.state("docs");
    let o = d.run(&["once", "--dry-run"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(d.subs(), ["version", "obscure", "obscure", "bisync"]);
    assert!(d.bisync_lines()[0].contains("--dry-run"));
    assert_eq!(d.state("docs"), before);
}

#[test]
fn once_unknown_drive_is_usage() {
    let d = D::new();
    d.init_push();
    let o = d.run(&["once", "docs", "nope"]);
    assert_eq!(code(&o), 2, "{}", err(&o));
    assert!(err(&o).contains("nope"), "{}", err(&o));
    assert!(d.bisync_lines().is_empty());
}

#[test]
fn once_several_drives_exit_is_max() {
    let d = D::new();
    d.init_push();
    fs::create_dir_all(d.t().join("l2")).unwrap();
    let l2 = d.t().join("l2");
    let o = d.run(&["init", "pics", l2.to_str().unwrap(), "box:pics"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    // Block docs by hand; pics still runs.
    let p = d.t().join("state/magic/drive/docs.json");
    let t = fs::read_to_string(&p)
        .unwrap()
        .replace("\"ok\"", "\"blocked\"");
    fs::write(&p, t).unwrap();
    d.clear_log();
    let o = d.run(&["once"]);
    assert_eq!(code(&o), 4, "{}", err(&o));
    let b = d.bisync_lines();
    assert_eq!(b.len(), 1, "{b:?}");
    assert!(b[0].contains("MAGICDRIVE_PICS:data"), "{}", b[0]);
}

#[test]
fn resync_without_tty_needs_yes() {
    let d = D::new();
    d.init_push();
    let o = d.run(&["resync", "docs", "--from", "remote"]);
    assert_eq!(code(&o), 2, "{}", err(&o));
    assert!(err(&o).contains("--yes"), "{}", err(&o));
    let b = d.bisync_lines();
    assert_eq!(b.len(), 1, "{b:?}");
    assert!(b[0].contains("--resync-mode path2") && b[0].contains("--dry-run"));

    d.clear_log();
    let o = d.run(&["resync", "docs", "--from", "remote", "--yes"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let b = d.bisync_lines();
    assert_eq!(b.len(), 2, "{b:?}");
    assert!(!b[1].contains("--dry-run"));
    assert_eq!(d.state("docs")["status"], "ok");
}

#[test]
fn key_export_needs_yes_on_a_pipe() {
    let d = D::new();
    d.init_push();
    let o = d.run(&["key", "export", "docs"]);
    assert_eq!(code(&o), 2, "{}", err(&o));
    assert_eq!(out(&o), "");
    assert_eq!(d.state("docs")["key_exported"], false);

    let o = d.run(&["key", "export", "docs", "--yes"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).contains("[docs-crypt]"), "{}", out(&o));
    assert!(out(&o).contains("remote = box:docs"), "{}", out(&o));
    assert_eq!(d.state("docs")["key_exported"], true);

    let o = d.run(&["key", "export", "nope", "--yes"]);
    assert_eq!(code(&o), 2, "{}", err(&o));
}

#[test]
fn key_import_from_stdin() {
    let d = D::new();
    let a = "a".repeat(64);
    let b = "b".repeat(64);
    let text = format!("password={a}\npassword2={b}\n");
    let o = d.run_stdin(&["key", "import", "docs"], &text);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(d.w.store().join("drive-docs.age").is_file());

    // Never overwritten.
    let o = d.run_stdin(&["key", "import", "docs"], &text);
    assert_eq!(code(&o), 2, "{}", err(&o));
    // Garbage.
    let o = d.run_stdin(&["key", "import", "other"], "password=zz\n");
    assert_eq!(code(&o), 2, "{}", err(&o));
    assert!(!err(&o).contains("zz"), "{}", err(&o));

    // init uses the imported key instead of generating one.
    d.fake("lsf", "out", "x.txt\n");
    let local = d.t().join("pull");
    let o = d.run(&["init", "docs", local.to_str().unwrap(), "box:docs"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let o = d.run(&["key", "export", "docs", "--yes"]);
    assert!(out(&o).contains(&a), "{}", out(&o));
}

#[test]
fn status_jsonl_on_a_pipe() {
    let d = D::new();
    d.init_push();
    let o = d.run(&["status"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let text = out(&o);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 1, "{text}");
    let v: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(v["name"], "docs");
    assert_eq!(v["status"], "ok");
    assert_eq!(v["conflicts"], 0);
    assert_eq!(v["key_exported"], false);
    assert_eq!(v["rclone"], "1.76.1");

    let o = d.run(&["status", "docs", "--format", "pretty"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).starts_with("docs  ok"), "{}", out(&o));

    let o = d.run(&["status", "nope"]);
    assert_eq!(code(&o), 2, "{}", err(&o));
}

#[test]
fn conflicts_are_recorded_from_the_local_tree() {
    let d = D::new();
    d.init_push();
    fs::create_dir_all(d.local().join("sub")).unwrap();
    fs::write(d.local().join("sub/a.conflict-remote-2026-12-11.txt"), "x").unwrap();
    let o = d.run(&["once", "docs"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let st = d.state("docs");
    assert_eq!(
        st["conflicts"],
        serde_json::json!(["sub/a.conflict-remote-2026-12-11.txt"])
    );
}

// ---- S2: run loop, notify, install ----

impl D {
    fn script(&self, name: &str, body: &str) {
        let p = self.t().join("bin").join(name);
        fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn logfile(&self, name: &str) -> String {
        fs::read_to_string(self.t().join(name)).unwrap_or_default()
    }

    /// Fake that logs argv to `<name>.log` in the temp dir.
    fn logger(&self, name: &str, extra: &str) {
        let log = self.t().join(format!("{name}.log"));
        self.script(name, &format!("echo \"$@\" >>{}\n{extra}", log.display()));
    }

    fn fast_config(&self) {
        let p = self.config_file();
        let text = fs::read_to_string(&p).unwrap();
        fs::write(&p, format!("min_gap = \"0\"\ndebounce = \"0\"\n{text}")).unwrap();
    }
}

fn wait_for(f: impl Fn() -> bool) -> bool {
    for _ in 0..100 {
        if f() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    false
}

#[test]
fn run_syncs_on_start_event_and_interval() {
    let d = D::new();
    d.init_push();
    d.fast_config();
    let cnt = d.t().join("iw.count");
    // 1st watcher: change event (exit 0), 2nd: timeout (exit 2), then sleeps.
    d.script(
        "inotifywait",
        &format!(
            "n=$(cat {c} 2>/dev/null || echo 0); echo $((n+1)) >{c}\n\
             echo \"$@\" >>{l}\n\
             case $n in 0) exit 0;; 1) exit 2;; esac\nexec sleep 30",
            c = cnt.display(),
            l = d.t().join("iw.log").display()
        ),
    );
    let mut child = d.cmd(&["run", "docs"]).spawn().unwrap();
    let ok = wait_for(|| d.bisync_lines().len() >= 3);
    let _ = child.kill();
    let _ = child.wait();
    assert!(ok, "bisync calls: {}", d.log());
    let iw = d.logfile("iw.log");
    assert!(
        iw.contains("-q -r --timeout 900 -e modify,create,delete,move"),
        "{iw}"
    );
}

#[test]
fn run_without_inotifywait_still_syncs_on_start() {
    let d = D::new();
    d.init_push();
    d.fast_config();
    // PATH has only the temp bin (+ /usr/bin:/bin): hide a system inotifywait if present.
    let mut child = d
        .cmd(&["run", "docs"])
        .env("PATH", d.t().join("bin"))
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let ok = wait_for(|| !d.bisync_lines().is_empty());
    let _ = child.kill();
    let o = child.wait_with_output().unwrap();
    assert!(ok, "{}", d.log());
    assert!(err(&o).contains("inotifywait not found"), "{}", err(&o));
}

#[test]
fn run_unknown_drive_exits_2() {
    let d = D::new();
    d.init_push();
    let o = d.run(&["run", "nope"]);
    assert_eq!(code(&o), 2, "{}", err(&o));
}

#[test]
fn run_blocked_drive_makes_no_bisync_call_and_notifies_once() {
    let d = D::new();
    d.init_push();
    d.fast_config();
    d.fake("bisync", "exit", "7");
    d.logger("notify-send", "");
    let o = d.run(&["once", "docs"]);
    assert_eq!(code(&o), 4, "{}", err(&o)); // 7 -> blocked
    d.clear_log();
    d.fake("bisync", "exit", "0");
    let mut child = d.cmd(&["run", "docs"]).spawn().unwrap();
    let ok = wait_for(|| d.logfile("notify-send.log").contains("blocked"));
    std::thread::sleep(std::time::Duration::from_millis(400));
    let _ = child.kill();
    let _ = child.wait();
    assert!(ok, "{}", d.logfile("notify-send.log"));
    assert_eq!(d.bisync_lines().len(), 0, "{}", d.log());
    assert_eq!(d.logfile("notify-send.log").matches("blocked").count(), 1);
}

#[test]
fn new_conflict_copy_notifies_once() {
    let d = D::new();
    d.init_push();
    d.logger("notify-send", "");
    fs::write(d.local().join("a.conflict-remote-2026-12-11.txt"), "x").unwrap();
    for _ in 0..2 {
        let o = d.run(&["once", "docs"]);
        assert_eq!(code(&o), 0, "{}", err(&o));
    }
    let n = d.logfile("notify-send.log");
    assert_eq!(n.matches("conflict copy").count(), 1, "{n}");
    assert!(n.contains("magic drive docs"), "{n}");
}

#[test]
fn install_writes_template_unit_and_enables() {
    let d = D::new();
    d.init_push();
    d.logger("systemctl", "");
    d.logger("loginctl", "echo Linger=no");
    let o = d.run(&["install", "docs"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let unit = d.t().join("config/systemd/user/magic-drive@.service");
    let text = fs::read_to_string(&unit).unwrap();
    assert!(text.contains(" drive run %i\n"), "{text}");
    assert!(text.contains("Description=magic drive job %i"), "{text}");
    assert_eq!(
        d.logfile("systemctl.log"),
        "--user daemon-reload\n--user enable --now magic-drive@docs.service\n"
    );
    assert!(err(&o).contains("enable-linger"), "{}", err(&o));
    // A changed unit is not overwritten without --force.
    fs::write(&unit, "old").unwrap();
    let o = d.run(&["install", "docs"]);
    assert_eq!(code(&o), 2, "{}", err(&o));
    assert_eq!(fs::read_to_string(&unit).unwrap(), "old");
    let o = d.run(&["install", "docs", "--force"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(fs::read_to_string(&unit).unwrap().contains("drive run %i"));
}

#[test]
fn uninstall_disables() {
    let d = D::new();
    d.init_push();
    d.logger("systemctl", "");
    let o = d.run(&["uninstall", "docs"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(
        d.logfile("systemctl.log"),
        "--user disable --now magic-drive@docs.service\n"
    );
}

// ---- S3: mirrors, trash, check ----

impl D {
    fn add_mirror(&self) {
        let p = self.config_file();
        let text = fs::read_to_string(&p).unwrap();
        assert!(text.contains("name = \"docs\""), "{text}");
        let text = text.replace("mirrors = []", "mirrors = [\"b2:bk/docs\"]");
        fs::write(&p, text).unwrap();
    }

    fn calls(&self, sub: &str) -> Vec<String> {
        self.log()
            .lines()
            .filter(|l| l.split_whitespace().next() == Some(sub))
            .map(String::from)
            .collect()
    }
}

#[test]
fn mirror_runs_after_good_bisync_and_when_due() {
    let d = D::new();
    d.init_push();
    d.add_mirror();
    let o = d.run(&["once", "docs"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let m = d.calls("sync");
    assert_eq!(m.len(), 1, "{}", d.log());
    assert!(m[0].starts_with("sync "), "{}", m[0]);
    assert!(
        m[0].contains(" MAGICDRIVE_DOCS_M1:data --filter-from "),
        "{}",
        m[0]
    );
    assert!(
        m[0].contains("--backup-dir MAGICDRIVE_DOCS_M1:trash/"),
        "{}",
        m[0]
    );
    assert!(
        m[0].contains("RCLONE_CONFIG_MAGICDRIVE_DOCS_M1_PASSWORD2"),
        "{}",
        m[0]
    );
    assert!(d.state("docs")["last_mirror"].as_u64().unwrap() > 0);
    // Not due again within mirror_interval.
    d.clear_log();
    let o = d.run(&["once", "docs"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(d.calls("sync").is_empty(), "{}", d.log());
    assert_eq!(d.bisync_lines().len(), 1);
}

#[test]
fn no_mirror_after_failed_bisync_and_failed_mirror_exits_1() {
    let d = D::new();
    d.init_push();
    d.add_mirror();
    d.fake("bisync", "exit", "1");
    let o = d.run(&["once", "docs"]);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(d.calls("sync").is_empty(), "{}", d.log());
    d.fake("bisync", "exit", "0");
    d.fake("sync", "exit", "1");
    d.logger("notify-send", "");
    let o = d.run(&["once", "docs"]);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(err(&o).contains("mirror 1"), "{}", err(&o));
    assert_eq!(d.state("docs")["status"], "ok");
    assert_eq!(d.state("docs")["last_mirror"], 0);
    assert!(d.logfile("notify-send.log").contains("mirror failed"));
}

#[test]
fn trash_lists_local_and_remote_and_prunes_old() {
    let d = D::new();
    d.init_push();
    let root = d.w.data().join("magic/drive/docs/trash");
    let old = root.join("2020-01-01");
    let today = root.join(plan_today());
    fs::create_dir_all(&old).unwrap();
    fs::create_dir_all(&today).unwrap();
    fs::write(old.join("f"), "12345").unwrap();
    d.fake("lsf", "out", "2020-01-01/\njunk/\n");
    d.fake("size", "out", "{\"count\":1,\"bytes\":42}\n");
    let o = d.run(&["trash", "docs"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let t = out(&o);
    assert!(t.contains("local\t2020-01-01\t5\n"), "{t}");
    assert!(t.contains("remote\t2020-01-01\t42\n"), "{t}");
    assert!(
        d.log()
            .contains("size --json MAGICDRIVE_DOCS:trash/2020-01-01")
    );
    d.clear_log();
    let o = d.run(&["trash", "docs", "--prune"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(!old.exists());
    assert!(today.exists());
    let purge = d.calls("purge");
    assert_eq!(purge.len(), 1, "{}", d.log());
    assert!(
        purge[0].starts_with("purge MAGICDRIVE_DOCS:trash/2020-01-01 "),
        "{}",
        purge[0]
    );
    let o = d.run(&["trash", "nope"]);
    assert_eq!(code(&o), 2, "{}", err(&o));
}

fn plan_today() -> String {
    // yyyy-mm-dd (UTC) of now, via `date`.
    let o = Command::new("date").args(["-u", "+%F"]).output().unwrap();
    String::from_utf8(o.stdout).unwrap().trim().to_string()
}

#[test]
fn check_maps_exit_and_counts_differences() {
    let d = D::new();
    d.init_push();
    d.clear_log();
    let o = d.run(&["check", "docs"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let c = d.calls("cryptcheck");
    assert_eq!(c.len(), 1, "{}", d.log());
    assert!(
        c[0].contains("MAGICDRIVE_DOCS:data --filter-from "),
        "{}",
        c[0]
    );
    assert!(c[0].contains("--one-way"), "{}", c[0]);
    d.fake("cryptcheck", "exit", "1");
    d.fake("cryptcheck", "err", "ERROR : 3 differences found\n");
    let o = d.run(&["check", "docs"]);
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(err(&o).contains("3 differences"), "{}", err(&o));
    let o = d.run(&["check", "nope"]);
    assert_eq!(code(&o), 2, "{}", err(&o));
}
