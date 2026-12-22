//! `Space g`: the changes panel inside vv.

use crate::git::{chord, git, key, line, open, repo, screen, settle, text, typ, write};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};
use tempfile::TempDir;
use vv::app::App;

/// Keys one at a time, each answered before the next.
fn press(a: &mut App, keys: &str) {
    for c in keys.chars() {
        key(a, KeyCode::Char(c));
        settle(a);
    }
}

fn enter(a: &mut App) {
    key(a, KeyCode::Enter);
    settle(a);
}

fn shown(a: &mut App) -> String {
    screen(a).join("\n")
}

fn panel_open(a: &mut App) -> bool {
    shown(a).contains("Files (")
}

fn panel(a: &mut App) {
    chord(a, 'g');
    settle(a);
    assert!(panel_open(a), "{}", shown(a));
}

fn ctrl(a: &mut App, c: char) {
    a.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
}

fn identity(d: &Path) {
    git(d, &["config", "user.name", "t"]);
    git(d, &["config", "user.email", "t@t"]);
    git(d, &["config", "commit.gpgsign", "false"]);
}

fn read(d: &TempDir, p: &str) -> String {
    fs::read_to_string(d.path().join(p)).unwrap()
}

/// `work` (tracking `origin`), a bare `origin.git` and a second clone `other`.
struct Remote {
    _t: TempDir,
    bare: std::path::PathBuf,
    other: std::path::PathBuf,
}

fn with_remote(d: &TempDir) -> Remote {
    identity(d.path());
    let t = tempfile::tempdir().unwrap();
    let bare = t.path().join("origin.git");
    let other = t.path().join("other");
    let (b, o) = (bare.to_str().unwrap(), other.to_str().unwrap());
    git(t.path(), &["init", "-q", "--bare", "-b", "main", b]);
    git(d.path(), &["remote", "add", "origin", b]);
    git(d.path(), &["push", "-q", "-u", "origin", "main"]);
    git(t.path(), &["clone", "-q", b, o]);
    identity(&other);
    Remote { _t: t, bare, other }
}

impl Remote {
    fn theirs(&self, file: &str, body: &str) {
        fs::write(self.other.join(file), body).unwrap();
        git(&self.other, &["add", "-A"]);
        git(&self.other, &["commit", "-q", "-m", "theirs"]);
        git(&self.other, &["push", "-q"]);
    }

    fn log(&self) -> String {
        git(&self.bare, &["log", "--format=%s", "main"])
    }
}

fn commit(a: &mut App, msg: &str) {
    press(a, "c");
    press(a, msg);
    enter(a);
}

#[test]
fn opens_from_tree_and_editor_and_closes_without_quitting() {
    let Some(d) = repo(&[("a.txt", "a\n")]) else {
        return;
    };
    write(&d, "a.txt", "b\n");
    let mut a = open(&d, ".");
    panel(&mut a);
    press(&mut a, "q");
    assert!(!panel_open(&mut a) && !a.quit);
    panel(&mut a);
    key(&mut a, KeyCode::Esc);
    settle(&mut a);
    assert!(!panel_open(&mut a) && !a.quit);

    let mut a = open(&d, "a.txt");
    typ(&mut a, "ix");
    key(&mut a, KeyCode::Esc);
    panel(&mut a);
    ctrl(&mut a, 's');
    ctrl(&mut a, 'q');
    ctrl(&mut a, 'q');
    settle(&mut a);
    assert!(!a.quit && panel_open(&mut a));
    assert_eq!(read(&d, "a.txt"), "b\n", "Ctrl-s does not save");
    a.paste("nothing");
    settle(&mut a);
    assert_eq!(text(&a), "xb\n");
}

#[test]
fn no_repo_is_a_message() {
    let d = tempfile::tempdir().unwrap();
    let mut a = App::new(d.path()).unwrap();
    settle(&mut a);
    chord(&mut a, 'g');
    assert_eq!(a.msg, "not a git repository");
    assert!(!panel_open(&mut a));
}

#[test]
fn discard_needs_y_and_reloads_a_clean_buffer() {
    let Some(d) = repo(&[("a.txt", "one\ntwo\nthree\n")]) else {
        return;
    };
    write(&d, "a.txt", "one\nTWO\nthree\nfour\n");
    let mut a = open(&d, "a.txt");
    typ(&mut a, "jj");
    panel(&mut a);
    press(&mut a, "dn");
    assert_eq!(read(&d, "a.txt"), "one\nTWO\nthree\nfour\n");
    press(&mut a, "d");
    assert!(
        shown(&mut a).contains("Discard a.txt?"),
        "{}",
        shown(&mut a)
    );
    press(&mut a, "y");
    assert_eq!(read(&d, "a.txt"), "one\ntwo\nthree\n");
    assert_eq!(text(&a), "one\ntwo\nthree\n");
    assert_eq!(line(&a), 2);
    press(&mut a, "q");
    assert!(a.hunks().is_empty());
}

#[test]
fn dirty_buffer_is_kept_and_reported() {
    let Some(d) = repo(&[("a.txt", "one\n")]) else {
        return;
    };
    write(&d, "a.txt", "two\n");
    let mut a = open(&d, "a.txt");
    typ(&mut a, "ix");
    key(&mut a, KeyCode::Esc);
    panel(&mut a);
    press(&mut a, "dyq");
    assert_eq!(read(&d, "a.txt"), "one\n");
    assert_eq!(text(&a), "xtwo\n");
    assert!(
        a.msg.starts_with("changed on disk: ") && a.msg.ends_with("a.txt (unsaved buffer kept)"),
        "{}",
        a.msg
    );
}

#[test]
fn a_deleted_file_keeps_its_buffer() {
    let Some(d) = repo(&[("a.txt", "a\n")]) else {
        return;
    };
    write(&d, "new.txt", "n\n");
    let mut a = open(&d, "new.txt");
    panel(&mut a);
    press(&mut a, "dyq");
    assert!(!d.path().join("new.txt").exists());
    assert_eq!(text(&a), "n\n");
    assert!(a.msg.starts_with("deleted on disk: "), "{}", a.msg);
}

#[test]
fn commit_reaches_the_remote_and_head_is_current() {
    let Some(d) = repo(&[("a.txt", "a\n")]) else {
        return;
    };
    let r = with_remote(&d);
    write(&d, "a.txt", "b\n");
    let mut a = open(&d, "a.txt");
    assert_eq!(a.hunks().len(), 1);
    panel(&mut a);
    press(&mut a, "c");
    a.paste("pasted\n msg");
    settle(&mut a);
    enter(&mut a);
    assert!(shown(&mut a).contains("committed and pushed"));
    assert!(r.log().starts_with("pasted msg"), "{}", r.log());
    press(&mut a, "q");
    assert!(a.hunks().is_empty(), "{:?}", a.hunks());
    assert_eq!(a.head_lines().unwrap()[0], "b");
}

#[test]
fn rejected_then_sync_then_p() {
    let Some(d) = repo(&[("a.txt", "a\n"), ("b.txt", "b\n")]) else {
        return;
    };
    let r = with_remote(&d);
    r.theirs("b.txt", "theirs\n");
    write(&d, "a.txt", "mine\n");
    let mut a = open(&d, "b.txt");
    panel(&mut a);
    commit(&mut a, "mine");
    assert!(shown(&mut a).contains("rejected"), "{}", shown(&mut a));
    press(&mut a, "s");
    assert_eq!(text(&a), "theirs\n", "reloaded after sync");
    press(&mut a, "p");
    assert!(r.log().starts_with("mine"), "{}", r.log());
}

#[test]
fn conflict_take_remote_then_continue() {
    let Some(d) = repo(&[("a.txt", "a\n")]) else {
        return;
    };
    let r = with_remote(&d);
    r.theirs("a.txt", "theirs\n");
    write(&d, "a.txt", "mine\n");
    let mut a = open(&d, "a.txt");
    panel(&mut a);
    commit(&mut a, "mine");
    press(&mut a, "s");
    assert!(shown(&mut a).contains("m mine"), "{}", shown(&mut a));
    press(&mut a, "tC");
    assert!(!shown(&mut a).contains("m mine"), "{}", shown(&mut a));
    assert_eq!(read(&d, "a.txt"), "theirs\n");
    assert_eq!(text(&a), "theirs\n");
    assert_eq!(git(d.path(), &["status", "--porcelain"]), "");
}

#[test]
fn enter_opens_the_file_at_its_first_hunk() {
    let Some(d) = repo(&[("a.txt", "one\ntwo\nthree\n"), ("b.txt", "b\n")]) else {
        return;
    };
    write(&d, "a.txt", "one\ntwo\nTHREE\n");
    for k in [KeyCode::Enter, KeyCode::Char('e')] {
        let mut a = open(&d, "b.txt");
        panel(&mut a);
        key(&mut a, k);
        settle(&mut a);
        assert!(!panel_open(&mut a));
        assert!(a.current().unwrap().path.ends_with("a.txt"));
        assert_eq!(line(&a), 2);
    }
}

#[cfg(unix)]
fn slow_commit_hook(d: &TempDir) {
    use std::os::unix::fs::PermissionsExt;
    write(d, ".git/hooks/pre-commit", "#!/bin/sh\nsleep 1.5\n");
    let p = d.path().join(".git/hooks/pre-commit");
    fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
}

/// Tick (without requiring idle) for `ms`.
fn run_for(a: &mut App, ms: u64) {
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_millis(ms) {
        a.tick();
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(unix)]
#[test]
fn keys_during_a_slow_operation_are_dropped() {
    let Some(d) = repo(&[("a.txt", "a\n"), ("z.txt", "z\n")]) else {
        return;
    };
    identity(d.path());
    slow_commit_hook(&d);
    write(&d, "a.txt", "A\n");
    write(&d, "z.txt", "Z\n");
    let mut a = open(&d, ".");
    panel(&mut a);
    press(&mut a, " cm");
    let t0 = Instant::now();
    key(&mut a, KeyCode::Enter);
    assert!(t0.elapsed() < Duration::from_millis(300), "UI blocked");
    typ(&mut a, "Dy");
    run_for(&mut a, 600);
    assert!(shown(&mut a).contains("working…"), "{}", shown(&mut a));
    typ(&mut a, "Dydyc");
    settle(&mut a);
    assert_eq!(read(&d, "z.txt"), "Z\n");
    assert_eq!(git(d.path(), &["log", "-1", "--format=%s"]), "m");
    let s = shown(&mut a);
    assert!(!s.contains("working…") && !s.contains("Discard"), "{s}");
    assert!(!s.contains("Commit message"), "{s}");
}

#[cfg(unix)]
#[test]
fn closing_while_busy_lets_it_finish_and_reopens() {
    let Some(d) = repo(&[("a.txt", "a\n")]) else {
        return;
    };
    identity(d.path());
    slow_commit_hook(&d);
    write(&d, "a.txt", "A\n");
    let mut a = open(&d, ".");
    panel(&mut a);
    press(&mut a, "cm");
    key(&mut a, KeyCode::Enter);
    run_for(&mut a, 500);
    key(&mut a, KeyCode::Char('q'));
    assert!(!panel_open(&mut a) && !a.quit);
    chord(&mut a, 'g');
    typ(&mut a, "Dy");
    settle(&mut a);
    assert!(panel_open(&mut a));
    assert!(shown(&mut a).contains("Files (0)"), "{}", shown(&mut a));
    assert_eq!(git(d.path(), &["log", "-1", "--format=%s"]), "m");
    assert_eq!(read(&d, "a.txt"), "A\n");
}

#[test]
fn autostash_conflict_can_be_resolved_without_an_operation() {
    let Some(d) = repo(&[("a.txt", "a\n")]) else {
        return;
    };
    let r = with_remote(&d);
    r.theirs("a.txt", "theirs\n");
    write(&d, "a.txt", "mine\n");
    let mut a = open(&d, ".");
    panel(&mut a);
    press(&mut a, "s");
    assert!(shown(&mut a).contains("m mine"), "{}", shown(&mut a));
    press(&mut a, "C");
    assert!(shown(&mut a).contains("commit with c"), "{}", shown(&mut a));
    press(&mut a, "A");
    assert!(shown(&mut a).contains("git stash"), "{}", shown(&mut a));
    press(&mut a, "m");
    assert_eq!(read(&d, "a.txt"), "mine\n");
    assert!(!shown(&mut a).contains("m mine"), "{}", shown(&mut a));
    assert!(shown(&mut a).contains("commit with c"), "{}", shown(&mut a));
    assert_eq!(git(d.path(), &["status", "--porcelain"]), "M a.txt");
    assert_eq!(git(d.path(), &["diff", "--cached", "--name-only"]), "");
}

#[test]
fn opening_on_an_existing_merge_conflict_enters_conflict_mode() {
    let Some(d) = repo(&[("a.txt", "a\n")]) else {
        return;
    };
    identity(d.path());
    git(d.path(), &["checkout", "-q", "-b", "other"]);
    write(&d, "a.txt", "other\n");
    git(d.path(), &["commit", "-q", "-am", "other"]);
    git(d.path(), &["checkout", "-q", "main"]);
    write(&d, "a.txt", "main\n");
    git(d.path(), &["commit", "-q", "-am", "main"]);
    let o = std::process::Command::new("git")
        .args(["merge", "other"])
        .current_dir(d.path())
        .output()
        .unwrap();
    assert!(!o.status.success());
    let mut a = open(&d, ".");
    panel(&mut a);
    assert!(shown(&mut a).contains("m mine"), "{}", shown(&mut a));
}

#[test]
fn a_stale_dirty_buffer_needs_w_bang() {
    let Some(d) = repo(&[("a.txt", "one\n")]) else {
        return;
    };
    write(&d, "a.txt", "two\n");
    let mut a = open(&d, "a.txt");
    typ(&mut a, "ix");
    key(&mut a, KeyCode::Esc);
    panel(&mut a);
    press(&mut a, "dyq");
    ctrl(&mut a, 's');
    assert_eq!(a.msg, "changed on disk, :w! to overwrite");
    typ(&mut a, ":w");
    key(&mut a, KeyCode::Enter);
    assert_eq!(a.msg, "changed on disk, :w! to overwrite");
    assert_eq!(read(&d, "a.txt"), "one\n");
    typ(&mut a, ":w!");
    key(&mut a, KeyCode::Enter);
    assert_eq!(read(&d, "a.txt"), "xtwo\n");
    typ(&mut a, "iy");
    ctrl(&mut a, 's');
    assert!(a.msg.starts_with("saved "), "{}", a.msg);
}

#[cfg(unix)]
fn hook(d: &TempDir, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    write(d, ".git/hooks/pre-commit", body);
    let p = d.path().join(".git/hooks/pre-commit");
    fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[test]
fn no_reload_and_no_save_while_git_runs() {
    let Some(d) = repo(&[("a.txt", "a\n"), ("b.txt", "b\n")]) else {
        return;
    };
    identity(d.path());
    hook(&d, "#!/bin/sh\necho hooked > b.txt\nsleep 1.5\n");
    write(&d, "a.txt", "A\n");
    let mut a = open(&d, "b.txt");
    panel(&mut a);
    press(&mut a, "cm");
    key(&mut a, KeyCode::Enter);
    run_for(&mut a, 600);
    key(&mut a, KeyCode::Char('q'));
    assert!(!panel_open(&mut a));
    assert_eq!(text(&a), "b\n", "reloaded while git was running");
    ctrl(&mut a, 's');
    assert_eq!(a.msg, "git is running");
    settle(&mut a);
    assert_eq!(text(&a), "hooked\n");
}

#[cfg(unix)]
#[test]
fn quitting_waits_for_a_running_git_job() {
    let Some(d) = repo(&[("a.txt", "a\n")]) else {
        return;
    };
    identity(d.path());
    slow_commit_hook(&d);
    write(&d, "a.txt", "A\n");
    let mut a = open(&d, ".");
    panel(&mut a);
    press(&mut a, "cm");
    key(&mut a, KeyCode::Enter);
    run_for(&mut a, 500);
    key(&mut a, KeyCode::Char('q'));
    key(&mut a, KeyCode::Char('q'));
    assert!(a.quit);
    let mut said = false;
    a.wait_git(|| said = true);
    assert!(said);
    assert_eq!(git(d.path(), &["log", "-1", "--format=%s"]), "m");
    a.wait_git(|| panic!("nothing left to wait for"));
}
