//! Integration tests: the palette section of `magic doctor` (`query` lives in magic-palette) and
//! `magic palette usage setup|status`.
//!
//! Owner: T1.8 (docs/plans/palette-3-plan.md); usage: lane INSTALL.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

use crate::common::{code, err, out};

fn magic(tmp: &TempDir, args: &[&str]) -> Output {
    magic_with(tmp, args, &[])
}

fn magic_with(tmp: &TempDir, args: &[&str], vars: &[(&str, &str)]) -> Output {
    let p = tmp.path();
    for d in ["home", "config", "data", "state", "cache"] {
        fs::create_dir_all(p.join(d)).unwrap();
    }
    let mut c = Command::new(env!("CARGO_BIN_EXE_magic"));
    c.args(args)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", p.join("home"))
        .env("XDG_CONFIG_HOME", p.join("config"))
        .env("XDG_DATA_HOME", p.join("data"))
        .env("XDG_STATE_HOME", p.join("state"))
        .env("XDG_CACHE_HOME", p.join("cache"));
    for (k, v) in vars {
        c.env(k, v);
    }
    c.output().unwrap()
}

#[test]
fn palette_doctor_section() {
    let tmp = tempfile::tempdir().unwrap();
    let o = magic(&tmp, &["doctor"]);
    let s = out(&o);
    assert!(s.contains("\npalette\n"), "{s}");
    assert!(s.contains("magic-palette"), "{s}");
}

// ---- `magic palette usage setup|status` and the doctor line ----

fn sign_in(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    fs::write(
        dir.join(".credentials.json"),
        r#"{"claudeAiOauth":{"accessToken":"SECRET-TOKEN"}}"#,
    )
    .unwrap();
}

fn conf(t: &TempDir) -> PathBuf {
    t.path().join("config/magic/claude.toml")
}

#[test]
fn usage_setup_detects_the_claude_folder_and_status_reads_it() {
    let t = tempfile::tempdir().unwrap();
    // not configured: status says what to run, exit 1
    let o = magic(&t, &["palette", "usage", "status"]);
    assert_eq!(code(&o), 1);
    assert!(out(&o).contains("magic palette usage setup"), "{}", out(&o));
    // nothing signed in: setup refuses, writes nothing
    let o = magic(&t, &["palette", "usage", "setup", "--yes"]);
    assert_eq!(code(&o), 1);
    assert!(!conf(&t).exists());
    // $XDG_CONFIG_HOME/claude and $CLAUDE_CONFIG_DIR are both found, the env one first
    sign_in(&t.path().join("config/claude"));
    let custom = t.path().join("custom");
    sign_in(&custom);
    let o = magic_with(
        &t,
        &["palette", "usage", "setup", "--yes"],
        &[("CLAUDE_CONFIG_DIR", custom.to_str().unwrap())],
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    let text = fs::read_to_string(conf(&t)).unwrap();
    assert!(
        text.contains(&format!(
            "name = \"default\"\nconfig_dir = \"{}\"\n",
            custom.display()
        )),
        "{text}"
    );
    let xdg_claude = t.path().join("config/claude");
    assert!(
        text.contains(&format!(
            "name = \"claude\"\nconfig_dir = \"{}\"\n",
            xdg_claude.display()
        )),
        "{text}"
    );
    assert!(!text.contains("SECRET"), "{text}");
    let o = magic(&t, &["palette", "usage", "status"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).contains("signed in") && !out(&o).contains("SECRET"));
    // a second setup keeps the file unless --force
    let mine = format!(
        "[[profile]]\nname = \"mine\"\nconfig_dir = \"{}\"\n",
        custom.display()
    );
    fs::write(conf(&t), &mine).unwrap();
    let o = magic_with(
        &t,
        &["palette", "usage", "setup", "--yes"],
        &[("CLAUDE_CONFIG_DIR", custom.to_str().unwrap())],
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(fs::read_to_string(conf(&t)).unwrap(), mine);
}

#[test]
fn usage_setup_needs_consent_and_takes_explicit_accounts() {
    let t = tempfile::tempdir().unwrap();
    sign_in(&t.path().join("home/.claude"));
    let o = magic(&t, &["palette", "usage", "setup"]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).contains("--yes"), "{}", err(&o));
    assert!(!conf(&t).exists());
    let a = [
        "palette",
        "usage",
        "setup",
        "--yes",
        "--account",
        "work=/opt/c",
    ];
    let o = magic(&t, &a);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(
        fs::read_to_string(conf(&t))
            .unwrap()
            .contains("name = \"work\"\nconfig_dir = \"/opt/c\"\n")
    );
    let o = magic(
        &t,
        &["palette", "usage", "setup", "--account", "bad name=x"],
    );
    assert_eq!(code(&o), 2);
}

#[test]
fn doctor_reports_claude_usage() {
    let t = tempfile::tempdir().unwrap();
    let s = out(&magic(&t, &["doctor"]));
    assert!(s.contains("claude usage (>u): off (optional"), "{s}");
    sign_in(&t.path().join("home/.claude"));
    let s = out(&magic(&t, &["doctor"]));
    assert!(
        s.contains("claude usage (>u): off, a Claude sign-in was found"),
        "{s}"
    );
    assert!(s.contains("magic palette usage setup"), "{s}");
    magic(&t, &["palette", "usage", "setup", "--yes"]);
    let s = out(&magic(&t, &["doctor"]));
    assert!(
        s.contains("claude usage (>u): 1 of 1 account(s) signed in"),
        "{s}"
    );
}

// ---- `magic palette github status --notify` ----

fn fake_bin(dir: &Path, name: &str, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    fs::create_dir_all(dir).unwrap();
    let f = dir.join(name);
    fs::write(&f, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn github_status_notifies_once_per_pr() {
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join("fakebin");
    let log = tmp.path().join("notified.log");
    let pr = |n: u32| {
        format!(
            r#"{{"number":{n},"title":"PR {n}","url":"https://github.com/o/a/pull/{n}","author":{{"login":"bob"}},"assignees":[],"labels":[],"isDraft":false,"mergeable":"MERGEABLE","mergeStateStatus":"CLEAN","reviewDecision":"","statusCheckRollup":[],"body":"","updatedAt":"2026-12-01T00:00:00Z","headRefName":"f{n}","latestReviews":[]}}"#
        )
    };
    let list = tmp.path().join("prs.json");
    fs::write(&list, format!("[{}]", pr(1))).unwrap();
    fake_bin(&bin, "gh", &format!("cat '{}'", list.display()));
    fake_bin(
        &bin,
        "notify-send",
        &format!("printf '%s|%s\\n' \"$*\" >> '{}'", log.display()),
    );
    fs::create_dir_all(tmp.path().join("config/magic")).unwrap();
    let cfg = tmp.path().join("config/magic/github.toml");
    fs::write(
        &cfg,
        "me = \"me\"\n[[watch]]\nname = \"w\"\nrepos = [\"o/a\"]\napprove = true\n",
    )
    .unwrap();
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let run = |extra: &[&str]| {
        let mut a = vec!["palette", "github", "status", "--sync", "--waybar"];
        a.extend_from_slice(extra);
        magic_with(&tmp, &a, &[("PATH", &path)])
    };
    // Without --notify: nothing.
    let o = run(&[]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(!log.exists());
    // First --notify: one notification; stdout stays the waybar line only.
    let o = run(&["--notify"]);
    assert_eq!(out(&o).lines().count(), 1, "{}", out(&o));
    let l = fs::read_to_string(&log).unwrap();
    assert!(
        l.contains("1 PR ready to approve") && l.contains("o/a#1 PR 1"),
        "{l}"
    );
    // Stays on screen until dismissed.
    assert!(l.starts_with("-u critical "), "{l}");
    // Again: once per PR.
    run(&["--notify"]);
    assert_eq!(fs::read_to_string(&log).unwrap().lines().count(), 1);
    // A second PR: notified alone.
    fs::write(&list, format!("[{},{}]", pr(1), pr(2))).unwrap();
    run(&["--notify"]);
    let l = fs::read_to_string(&log).unwrap();
    assert_eq!(l.lines().count(), 2, "{l}");
    assert!(l.lines().nth(1).unwrap().contains("o/a#2 PR 2"), "{l}");
    // notify = false switches it off.
    fs::write(&list, format!("[{}]", pr(3))).unwrap();
    fs::write(
        &cfg,
        fs::read_to_string(&cfg)
            .unwrap()
            .replacen("me =", "notify = false\nme =", 1),
    )
    .unwrap();
    run(&["--notify"]);
    assert_eq!(fs::read_to_string(&log).unwrap().lines().count(), 2);
}
