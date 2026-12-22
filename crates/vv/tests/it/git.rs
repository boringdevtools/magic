use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::cell::Cell;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::rc::Rc;
use std::time::{Duration, Instant};
use vv::app::{App, Hunk};

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(o.status.success(), "git {args:?}: {o:?}");
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

/// Repo with `files` committed; `None` without git.
fn repo(files: &[(&str, &str)]) -> Option<tempfile::TempDir> {
    Command::new("git").arg("--version").output().ok()?;
    let d = tempfile::tempdir().unwrap();
    git(d.path(), &["init", "-q", "-b", "main"]);
    for (p, t) in files {
        write(&d, p, t);
    }
    git(d.path(), &["add", "-A"]);
    git(d.path(), &["commit", "-q", "--allow-empty", "-m", "base"]);
    Some(d)
}

fn write(d: &tempfile::TempDir, p: &str, t: &str) {
    let p = d.path().join(p);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, t).unwrap();
}

fn settle(a: &mut App) {
    let t0 = Instant::now();
    loop {
        a.tick();
        if !a.git_busy() {
            return;
        }
        assert!(t0.elapsed() < Duration::from_secs(20), "git threads hang");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn open(d: &tempfile::TempDir, p: &str) -> App {
    let mut a = App::new(&d.path().join(p)).unwrap();
    screen(&mut a);
    settle(&mut a);
    a
}

fn screen(a: &mut App) -> Vec<String> {
    let mut t = Terminal::new(TestBackend::new(90, 14)).unwrap();
    t.draw(|f| a.draw(f)).unwrap();
    let b = t.backend().buffer().clone();
    (0..14)
        .map(|y| (0..90).map(|x| b[(x, y)].symbol().to_string()).collect())
        .collect()
}

fn status(a: &mut App) -> String {
    screen(a)[12].trim_end().to_string()
}

/// Tree column of the row naming `name`.
fn tree_row(a: &mut App, name: &str) -> String {
    let s = screen(a);
    s.iter()
        .filter_map(|l| l.split_once('│'))
        .map(|(t, _)| t.trim_end().to_string())
        .find(|t| t.contains(name))
        .unwrap_or_else(|| panic!("no row {name}: {s:#?}"))
}

/// Editor column, trailing blanks cut.
fn editor(a: &mut App) -> Vec<String> {
    screen(a)[..12]
        .iter()
        .map(|l| l.split_once('│').map_or("", |x| x.1).trim_end().to_string())
        .collect()
}

fn key(a: &mut App, c: KeyCode) {
    a.key(KeyEvent::new(c, KeyModifiers::NONE));
}
fn typ(a: &mut App, s: &str) {
    for c in s.chars() {
        key(a, KeyCode::Char(c));
    }
}
fn save(a: &mut App) {
    a.key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
}

fn hunk(new_start: usize, new_len: usize, old_start: usize, old_len: usize) -> Hunk {
    Hunk {
        new_start,
        new_len,
        old_start,
        old_len,
    }
}

#[test]
fn status_line_branch_count_ahead_and_detached() {
    let Some(d) = repo(&[("a.txt", "a\n")]) else {
        return;
    };
    let mut a = open(&d, ".");
    assert!(status(&mut a).ends_with("main"), "{}", status(&mut a));
    write(&d, "a.txt", "b\n");
    write(&d, "new.txt", "n\n");
    let mut a = open(&d, ".");
    assert!(status(&mut a).ends_with("main ~2"), "{}", status(&mut a));

    let r = d.path();
    git(r, &["branch", "up"]);
    git(r, &["branch", "-q", "--set-upstream-to=up"]);
    git(r, &["commit", "-q", "-a", "-m", "two"]);
    let mut a = open(&d, ".");
    assert!(status(&mut a).ends_with("main ↑1 ~1"), "{}", status(&mut a));

    git(r, &["checkout", "-q", "--detach"]);
    let oid = git(r, &["rev-parse", "HEAD"]);
    let mut a = open(&d, ".");
    let want = format!("{} ~1", &oid[..7]);
    assert!(status(&mut a).ends_with(&want), "{}", status(&mut a));
}

#[test]
fn tree_marks_with_repo_above_root() {
    let Some(d) = repo(&[
        ("p/mod.txt", "a\n"),
        ("p/same.txt", "a\n"),
        ("p/old.txt", "one\ntwo\nthree\n"),
        ("p/gone/x.txt", "x\n"),
        ("p/clean/y.txt", "y\n"),
    ]) else {
        return;
    };
    write(&d, "p/mod.txt", "b\n");
    write(&d, "p/untracked.txt", "u\n");
    write(&d, "p/added.txt", "a\n");
    write(&d, "p/sub/deep/n.txt", "n\n");
    git(d.path(), &["add", "p/added.txt"]);
    git(d.path(), &["mv", "p/old.txt", "p/ren.txt"]);
    fs::remove_file(d.path().join("p/gone/x.txt")).unwrap();
    let mut a = open(&d, "p");
    for (name, mark) in [
        ("mod.txt", " M"),
        ("untracked.txt", " ?"),
        ("added.txt", " A"),
        ("ren.txt", " R"),
        ("sub", " •"),
        ("gone", " •"),
    ] {
        let row = tree_row(&mut a, name);
        assert!(row.ends_with(mark), "{name}: {row:?}");
    }
    for name in ["same.txt", "clean"] {
        let row = tree_row(&mut a, name);
        assert!(row.ends_with(name), "{row:?}");
    }
}

#[test]
fn gutter_signs_and_hunks() {
    let Some(d) = repo(&[("a.txt", "one\ntwo\nthree\nfour\nfive\nsix\n")]) else {
        return;
    };
    write(&d, "a.txt", "one\nTWO\nthree\nfive\nsix\nseven\n");
    let mut a = open(&d, "a.txt");
    assert_eq!(
        a.hunks(),
        [hunk(1, 1, 1, 1), hunk(3, 0, 3, 1), hunk(5, 1, 6, 0)]
    );
    assert_eq!(
        editor(&mut a)[..6],
        [
            "  1 one",
            "  2~TWO",
            "  3 three",
            "  4_five",
            "  5 six",
            "  6+seven",
        ]
    );
    // Editing the buffer (unsaved) moves the signs with it.
    typ(&mut a, "Onew");
    key(&mut a, KeyCode::Esc);
    a.tick();
    assert_eq!(editor(&mut a)[..2], ["  1+new", "  2 one"]);
}

#[test]
fn removed_at_the_end_marks_the_last_line() {
    let Some(d) = repo(&[("a.txt", "one\ntwo")]) else {
        return;
    };
    write(&d, "a.txt", "one");
    let mut a = open(&d, "a.txt");
    assert_eq!(a.hunks(), [hunk(1, 0, 1, 1)]);
    assert_eq!(editor(&mut a)[0], "  1_one");
}

#[test]
fn crlf_untracked_and_ignored() {
    let Some(d) = repo(&[("crlf.txt", "a\r\nb\r\n"), (".gitignore", "*.log\n")]) else {
        return;
    };
    write(&d, "new.txt", "a\nb\n");
    write(&d, "x.log", "a\n");
    let mut a = open(&d, "crlf.txt");
    assert!(a.hunks().is_empty());
    let mut a = open(&d, "new.txt");
    assert_eq!(a.hunks(), [hunk(0, 2, 0, 0)]);
    assert_eq!(editor(&mut a)[..2], ["  1+a", "  2+b"]);
    let mut a = open(&d, "x.log");
    assert!(a.hunks().is_empty());
}

#[test]
fn renamed_file_diffs_against_its_origin() {
    let Some(d) = repo(&[("old.txt", "one\ntwo\nthree\nfour\n")]) else {
        return;
    };
    git(d.path(), &["mv", "old.txt", "new.txt"]);
    write(&d, "new.txt", "one\ntwo\nthree\nFOUR\n");
    git(d.path(), &["add", "-A"]);
    let mut a = open(&d, "new.txt");
    assert_eq!(a.hunks(), [hunk(3, 1, 3, 1)]);
}

#[test]
fn save_and_file_ops_refresh() {
    let Some(d) = repo(&[("a.txt", "a\n")]) else {
        return;
    };
    let mut a = open(&d, "a.txt");
    typ(&mut a, "ix");
    key(&mut a, KeyCode::Esc);
    save(&mut a);
    settle(&mut a);
    assert!(status(&mut a).contains("main ~1"), "{}", status(&mut a));
    assert!(tree_row(&mut a, "a.txt").ends_with(" M"));
    key(&mut a, KeyCode::Tab);
    typ(&mut a, "ab.txt");
    key(&mut a, KeyCode::Enter);
    settle(&mut a);
    assert!(status(&mut a).contains("main ~2"), "{}", status(&mut a));
}

#[test]
fn idle_poll_follows_focus_and_refetches_head() {
    let Some(d) = repo(&[("a.txt", "a\n")]) else {
        return;
    };
    let now = Rc::new(Cell::new(0));
    let clock = now.clone();
    let mut a = App::with_clock(&d.path().join("a.txt"), Box::new(move || clock.get())).unwrap();
    settle(&mut a);
    write(&d, "a.txt", "b\n");
    now.set(1000);
    settle(&mut a);
    assert!(a.hunks().is_empty() && !status(&mut a).contains('~'));
    a.set_terminal_focus(false);
    now.set(10_000);
    settle(&mut a);
    assert!(!status(&mut a).contains('~'), "no poll while unfocused");
    a.set_terminal_focus(true);
    settle(&mut a);
    assert!(status(&mut a).contains("main ~1"), "{}", status(&mut a));
    // The buffer still holds "a": equal to HEAD until HEAD moves.
    git(d.path(), &["commit", "-q", "-a", "-m", "b"]);
    now.set(20_000);
    settle(&mut a);
    assert!(!status(&mut a).contains('~'));
    assert_eq!(a.hunks(), [hunk(0, 1, 0, 1)]);
}

#[test]
fn no_repo_shows_nothing() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("a.txt"), "a\n").unwrap();
    let mut a = open(&d, "a.txt");
    assert!(a.hunks().is_empty());
    assert_eq!(editor(&mut a)[0], "  1 a");
    assert!(status(&mut a).ends_with("1:1"), "{}", status(&mut a));
}
