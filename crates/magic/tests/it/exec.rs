//! `ee exec <name>... -- <cmd>...`: run a command with decrypted env files.

use crate::common::*;

fn printf_a() -> [&'static str; 4] {
    ["sh", "-c", "printf %s \"$A\"", "x"]
}

#[test]
fn exec_sets_env() {
    let w = World::new();
    w.seed("prod", b"A='x y'\nexport B=2\n");
    let mut args = vec!["exec", "prod", "--"];
    args.extend(&printf_a()[..3]);
    let o = w.ee(&args).env_remove("MAGIC_EE_WRAP").output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(out(&o), "x y");
}

#[test]
fn exec_two_files_order() {
    let w = World::new();
    w.seed("one", b"A=first\n");
    w.seed("two", b"A=second\n");
    let mut args = vec!["exec", "one", "two", "--"];
    args.extend(&printf_a()[..3]);
    let o = w.ee(&args).output().unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(out(&o), "second");
}

#[test]
fn exec_exit_status_passes_through() {
    let w = World::new();
    w.seed("prod", b"A=1\n");
    let o = w
        .ee(&["exec", "prod", "--", "sh", "-c", "exit 7"])
        .output()
        .unwrap();
    assert_eq!(code(&o), 7, "{}", err(&o));
}

#[test]
fn exec_locked() {
    let w = World::new();
    w.seed("prod", b"A=1\n");
    let mark = w.tmp.path().join("ran");
    let o = w
        .ee(&["exec", "prod", "--", "touch", mark.to_str().unwrap()])
        .env_remove("MAGIC_EE_KEY_FILE")
        .output()
        .unwrap();
    assert_eq!(code(&o), 3, "{}", err(&o));
    assert!(!mark.exists());
}

#[test]
fn exec_plain_refused() {
    let w = World::new();
    w.plain("old", &format!("A={MARKER}\n"));
    let mark = w.tmp.path().join("ran");
    let o = w
        .ee(&["exec", "old", "--", "touch", mark.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(code(&o), 1, "{}", err(&o));
    assert!(err(&o).contains("plain, run ee migrate"), "{}", err(&o));
    assert!(!mark.exists());
    assert!(!out(&o).contains(MARKER) && !err(&o).contains(MARKER));
}

#[test]
fn exec_unknown_name() {
    let w = World::new();
    let o = w.ee(&["exec", "nope", "--", "true"]).output().unwrap();
    assert_eq!(code(&o), 1, "{}", err(&o));
}

#[test]
fn exec_large_file_round_trips() {
    let w = World::new();
    let big = "x".repeat(100_000);
    w.seed("big", format!("A={big}\n").as_bytes());
    let o = w
        .ee(&["exec", "big", "--", "sh", "-c", "printf %s \"$A\""])
        .output()
        .unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    assert_eq!(out(&o), big);
}

#[cfg(target_os = "linux")]
#[test]
fn exec_child_fds_closed_and_env_clean() {
    let w = World::new();
    w.seed("a", b"A=1\n");
    w.seed("b", b"B=2\n");
    let o = w
        .ee(&[
            "exec",
            "a",
            "b",
            "--",
            "sh",
            "-c",
            "ls /proc/self/fd; echo keys=$(env | grep -c MAGIC_EE_KEY)",
        ])
        .env("MAGIC_EE_KEY_FILE", w.key_file())
        .output()
        .unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    let so = out(&o);
    assert!(so.contains("keys=0"), "{so}");
    // The test runner may hand down fds of its own (CI shows e.g. 142), so
    // compare with the same listing run directly: exec must add no fd (its
    // content pipes 3, 4, … are closed before the command runs).
    let fds = |s: &str| -> std::collections::BTreeSet<u32> {
        s.lines().filter_map(|l| l.parse().ok()).collect()
    };
    let base = std::process::Command::new("sh")
        .args(["-c", "ls /proc/self/fd"])
        .output()
        .unwrap();
    let base = fds(&String::from_utf8_lossy(&base.stdout));
    let got = fds(&so);
    assert!(
        got.is_subset(&base),
        "exec {got:?} vs direct {base:?}\n{so}"
    );
}

#[test]
fn exec_without_wrap_env() {
    let w = World::new();
    w.seed("a", b"A=1\n");
    let o = w
        .ee(&["exec", "a", "--", "sh", "-c", "printf %s \"$A\""])
        .env_remove("MAGIC_EE_WRAP")
        .output()
        .unwrap();
    assert_eq!(out(&o), "1", "{}", err(&o));
}

#[cfg(target_os = "linux")]
#[test]
fn exec_argv_clean() {
    let w = World::new();
    w.seed("prod", format!("A={MARKER}\n").as_bytes());
    let script = "tr '\\0' ' ' < /proc/$PPID/cmdline; echo; tr '\\0' ' ' < /proc/$$/cmdline; echo; printf %s \"$A\"";
    let o = w
        .ee(&["exec", "prod", "--", "sh", "-c", script])
        .output()
        .unwrap();
    assert_eq!(code(&o), 0, "{}", err(&o));
    let so = out(&o);
    assert_eq!(so.matches(MARKER).count(), 1, "{so}");
    assert!(so.ends_with(MARKER), "{so}");
}
