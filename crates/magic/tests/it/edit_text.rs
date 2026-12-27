//! `magic edit` against a fake `magic-palette` and `xdg-mime`.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use tempfile::TempDir;

use crate::common::{code, err, out};
use crate::transcribe::script;

/// A copy of `magic`, so that the fake beside it is the one it finds.
fn world(window: &str) -> TempDir {
    let t = tempfile::tempdir().unwrap();
    let bin = t.path().join("bin");
    script(&bin.join("magic-palette"), window);
    script(
        &bin.join("xdg-mime"),
        "[ \"$1\" = query ] && echo old.desktop || echo \"$@\" > \"$HOME/mime\"",
    );
    fs::copy(env!("CARGO_BIN_EXE_magic"), bin.join("magic")).unwrap();
    t
}

fn magic(t: &Path, args: &[&str]) -> Output {
    Command::new(t.join("bin/magic"))
        .arg("edit")
        .args(args)
        .env_clear()
        .env("HOME", t)
        .env("PATH", format!("{}:/usr/bin:/bin", t.join("bin").display()))
        .output()
        .unwrap()
}

#[test]
fn a_window_per_file_does_not_hold_the_shell() {
    let t = world("echo \"$@\" >> \"$HOME/log\"\nexec sleep 5");
    let start = Instant::now();
    let o = magic(t.path(), &["a.md", "+4", "b.rs"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(start.elapsed() < Duration::from_secs(4));
    let log = fs::read_to_string(t.path().join("log")).unwrap();
    let mut lines: Vec<_> = log.lines().collect();
    lines.sort_unstable();
    assert_eq!(lines, ["edit -- a.md", "edit --line 4 -- b.rs"]);
}

#[test]
fn a_window_that_cannot_open_is_reported() {
    let t = world("echo 'edit: no desktop' >&2; exit 1");
    let o = magic(t.path(), &["a.md"]);
    assert_eq!((code(&o), err(&o).trim()), (1, "edit: no desktop"));
}

#[test]
fn wait_stays_until_the_window_closes() {
    let t = world("sleep 0.6; echo closed > \"$HOME/log\"; exit 3");
    let o = magic(t.path(), &["--wait", "a.md"]);
    assert_eq!(code(&o), 3);
    assert!(t.path().join("log").exists());
    assert_eq!(code(&magic(t.path(), &["--nope"])), 2);
}

#[test]
fn default_writes_the_desktop_entry() {
    let t = world("exit 9");
    let o = magic(t.path(), &["--default"]);
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert!(out(&o).contains("xdg-mime default old.desktop text/plain"));
    let entry = t
        .path()
        .join(".local/share/applications/magic-edit.desktop");
    let entry = fs::read_to_string(entry).unwrap();
    assert!(entry.contains("/bin/magic\" edit %F\n"), "{entry}");
    assert!(entry.contains("text/html"));
    let mime = fs::read_to_string(t.path().join("mime")).unwrap();
    assert!(mime.starts_with("default magic-edit.desktop text/plain "));
    assert!(!mime.contains("text/html"));
}
