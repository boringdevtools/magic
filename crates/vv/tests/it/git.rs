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

pub(crate) fn git(dir: &Path, args: &[&str]) -> String {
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
pub(crate) fn repo(files: &[(&str, &str)]) -> Option<tempfile::TempDir> {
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

pub(crate) fn write(d: &tempfile::TempDir, p: &str, t: &str) {
    let p = d.path().join(p);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, t).unwrap();
}

pub(crate) fn settle(a: &mut App) {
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

pub(crate) fn open(d: &tempfile::TempDir, p: &str) -> App {
    let mut a = App::new(&d.path().join(p)).unwrap();
    screen(&mut a);
    settle(&mut a);
    a
}

pub(crate) fn screen(a: &mut App) -> Vec<String> {
    let mut t = Terminal::new(TestBackend::new(90, 14)).unwrap();
    t.draw(|f| a.draw(f)).unwrap();
    let b = t.backend().buffer().clone();
    (0..14)
        .map(|y| (0..90).map(|x| b[(x, y)].symbol().to_string()).collect())
        .collect()
}

fn status(a: &mut App) -> String {
    screen(a)[13].trim_end().to_string()
}

/// Tree column of the row naming `name`.
fn tree_row(a: &mut App, name: &str) -> String {
    let s = screen(a);
    s.iter()
        // Tree = 29 cells, then the separator (indent guides use the same glyph).
        .map(|l| {
            l.chars()
                .take(29)
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .find(|t| t.contains(name))
        .unwrap_or_else(|| panic!("no row {name}: {s:#?}"))
}

/// Editor column, trailing blanks cut.
fn editor(a: &mut App) -> Vec<String> {
    screen(a)[..12]
        .iter()
        .map(|l| {
            l.chars()
                .skip(30)
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .collect()
}

pub(crate) fn key(a: &mut App, c: KeyCode) {
    a.key(KeyEvent::new(c, KeyModifiers::NONE));
}
pub(crate) fn typ(a: &mut App, s: &str) {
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
            "  1  one",
            "  2▎ TWO",
            "  3  three",
            "  4▁ five",
            "  5  six",
            "  6▎ seven",
        ]
    );
    // Editing the buffer (unsaved) moves the signs with it.
    typ(&mut a, "Onew");
    key(&mut a, KeyCode::Esc);
    a.tick();
    assert_eq!(editor(&mut a)[..2], ["  1▎ new", "  2  one"]);
}

#[test]
fn removed_at_the_end_marks_the_last_line() {
    let Some(d) = repo(&[("a.txt", "one\ntwo")]) else {
        return;
    };
    write(&d, "a.txt", "one");
    let mut a = open(&d, "a.txt");
    assert_eq!(a.hunks(), [hunk(1, 0, 1, 1)]);
    assert_eq!(editor(&mut a)[0], "  1▁ one");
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
    assert_eq!(editor(&mut a)[..2], ["  1▎ a", "  2▎ b"]);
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
    now.set(900);
    settle(&mut a);
    assert!(a.hunks().is_empty() && !status(&mut a).contains('~'));
    a.set_terminal_focus(false);
    now.set(10_000);
    settle(&mut a);
    assert!(!status(&mut a).contains('~'), "no poll while unfocused");
    a.set_terminal_focus(true);
    settle(&mut a);
    assert!(status(&mut a).contains("main ~1"), "{}", status(&mut a));
    // The clean buffer followed the disk to "b": a hunk until HEAD moves there too.
    assert_eq!(a.hunks(), [hunk(0, 1, 0, 1)]);
    git(d.path(), &["commit", "-q", "-a", "-m", "b"]);
    now.set(20_000);
    settle(&mut a);
    assert!(!status(&mut a).contains('~'));
    assert!(a.hunks().is_empty());
}

#[test]
fn no_repo_shows_nothing() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("a.txt"), "a\n").unwrap();
    let mut a = open(&d, "a.txt");
    assert!(a.hunks().is_empty());
    assert_eq!(editor(&mut a)[0], "  1  a");
    assert!(status(&mut a).ends_with("1:1  100%"), "{}", status(&mut a));
}

pub(crate) fn chord(a: &mut App, c: char) {
    typ(a, &format!(" {c}"));
}

pub(crate) fn line(a: &App) -> usize {
    a.current().unwrap().editor.cursor_chars().0
}

pub(crate) fn text(a: &App) -> String {
    a.current().unwrap().editor.buffer().text_for_save()
}

const SIX: &str = "one\ntwo\nthree\nfour\nfive\nsix\n";

#[test]
fn bracket_c_walks_hunks_and_wraps() {
    let Some(d) = repo(&[("a.txt", SIX), ("same.txt", "x\n")]) else {
        return;
    };
    write(&d, "a.txt", "one\nTWO\nthree\nfive\nsix\nseven\n");
    let mut a = open(&d, "a.txt");
    for (keys, at, msg) in [
        ("]c", 1, "1/3"),
        ("]c", 3, "2/3"),
        ("]c", 5, "3/3"),
        ("]c", 1, "1/3"),
        ("[c", 5, "3/3"),
        ("[c", 3, "2/3"),
    ] {
        typ(&mut a, keys);
        assert_eq!(line(&a), at, "{keys} {msg}");
        assert_eq!(a.msg, msg, "{keys}");
    }
    let mut a = open(&d, "same.txt");
    typ(&mut a, "]c");
    assert_eq!(a.msg, "no changes");
}

#[test]
fn space_h_previews_the_hunk_and_any_key_closes() {
    let Some(d) = repo(&[("a.txt", SIX)]) else {
        return;
    };
    write(&d, "a.txt", "one\nTWO\nthree\nfour\nfive\nsix\n");
    let mut a = open(&d, "a.txt");
    chord(&mut a, 'h');
    assert_eq!(a.msg, "no change at cursor");
    typ(&mut a, "]c");
    chord(&mut a, 'h');
    let s = screen(&mut a).join("\n");
    assert!(s.contains("-two") && s.contains("+TWO"), "{s}");
    assert!(s.contains("╭") && s.contains("any key closes"), "{s}");
    key(&mut a, KeyCode::Char('j'));
    assert!(!screen(&mut a).join("\n").contains("-two"));
    assert_eq!(line(&a), 1, "the closing key does nothing else");

    // Capped to the screen.
    let big: String = (0..100).map(|i| format!("new{i}\n")).collect();
    write(&d, "a.txt", &big);
    let mut a = open(&d, "a.txt");
    chord(&mut a, 'h');
    assert!(screen(&mut a).join("\n").contains("more"));
}

/// Reverting every hunk of `file` gives the committed bytes; undo gives the old bytes.
fn revert_all(d: &tempfile::TempDir, file: &str, head: &str, work: &str) {
    write(d, file, work);
    let mut a = open(d, file);
    let n = a.hunks().len();
    for _ in 0..n {
        typ(&mut a, "]c");
        chord(&mut a, 'u');
    }
    assert!(a.hunks().is_empty(), "{head:?} {work:?}: {:?}", a.hunks());
    assert_eq!(text(&a), head, "work {work:?}");
    assert_eq!(fs::read_to_string(d.path().join(file)).unwrap(), work);
    for _ in 0..n {
        typ(&mut a, "u");
    }
    assert_eq!(text(&a), work, "undo to {work:?} from {head:?}");
}

#[test]
fn space_u_reverts_exactly() {
    let cases = [
        // added
        ("b\nc\n", "a\nb\nc\n"),
        ("a\nc\n", "a\nb\nc\n"),
        ("a\nb\n", "a\nb\nc\n"),
        ("a\nb", "a\nb\nc"),
        ("", "a\n"),
        // changed
        ("a\nb\nc\n", "X\nb\nc\n"),
        ("a\nb\nc\n", "a\nX\nY\nc\n"),
        ("a\nb\nc\n", "a\nb\nX\n"),
        ("a\nb\nc", "a\nb\nX"),
        // removed
        ("a\nb\nc\n", "b\nc\n"),
        ("a\nb\nc\n", "a\nc\n"),
        ("a\nb\nc\n", "a\nb\n"),
        ("a\nb\nc", "a\nb"),
        ("a\n", ""),
        // trailing newline only
        ("a\nb\n", "a\nb"),
        ("a\nb", "a\nb\n"),
        // CRLF
        ("a\r\nb\r\nc\r\n", "X\r\nb\r\nc\r\n"),
        ("a\r\nb\r\nc\r\n", "a\r\nc\r\n"),
        ("a\r\nb\r\nc", "a\r\nb\r\nc\r\nd"),
        ("a\r\nb\r\n", "a\r\nb"),
        // several hunks
        (SIX, "zero\none\nthree\nFOUR\nfive\nsix\nseven"),
    ];
    let names: Vec<String> = (0..cases.len()).map(|i| format!("f{i}")).collect();
    let files: Vec<(&str, &str)> = names
        .iter()
        .zip(&cases)
        .map(|(n, c)| (n.as_str(), c.0))
        .collect();
    let Some(d) = repo(&files) else { return };
    for (name, (head, work)) in names.iter().zip(cases) {
        revert_all(&d, name, head, work);
    }
}

#[test]
fn space_u_reverts_every_small_edit() {
    let mut texts = vec![String::new()];
    for body in ["a", "b", "a\nb", "b\na", "a\na", "a\nb\na", "b\nc\nb"] {
        texts.push(body.to_string());
        texts.push(format!("{body}\n"));
    }
    let names: Vec<String> = (0..texts.len()).map(|i| format!("h{i}")).collect();
    let files: Vec<(&str, &str)> = names
        .iter()
        .zip(&texts)
        .map(|(n, t)| (n.as_str(), t.as_str()))
        .collect();
    let Some(d) = repo(&files) else { return };
    for (name, head) in names.iter().zip(&texts) {
        for work in &texts {
            revert_all(&d, name, head, work);
        }
    }
}

#[test]
fn space_u_refuses() {
    let Some(d) = repo(&[("a.txt", "a\nb\n"), ("ro.txt", "a\n")]) else {
        return;
    };
    write(&d, "a.txt", "a\nB\n");
    write(&d, "new.txt", "n\n");
    fs::write(d.path().join("ro.txt"), b"\xff\n").unwrap();

    // HEAD text still loading.
    let mut a = App::new(&d.path().join("a.txt")).unwrap();
    chord(&mut a, 'u');
    assert_eq!(text(&a), "a\nB\n");
    assert_eq!(a.msg, "git: HEAD not loaded yet");

    let mut a = open(&d, "a.txt");
    chord(&mut a, 'u');
    assert_eq!(a.msg, "no change at cursor");
    assert_eq!(text(&a), "a\nB\n");

    let mut a = open(&d, "ro.txt");
    for c in ['u', 'h', 'B'] {
        chord(&mut a, c);
        assert_eq!(a.msg, "read-only buffer", "{c}");
    }
    typ(&mut a, "]c");
    assert_eq!(a.msg, "read-only buffer");

    // Status still loading.
    let mut a = App::new(d.path()).unwrap();
    chord(&mut a, 'c');
    assert_eq!(a.msg, "git: status not loaded yet");

    let mut a = open(&d, "new.txt");
    chord(&mut a, 'u');
    assert_eq!(a.msg, "not in HEAD");
    assert_eq!(text(&a), "n\n");
}

#[test]
fn space_blame_shows_in_the_bottom_bar() {
    let Some(d) = repo(&[("a.txt", "one\ntwo\n"), ("old.txt", "x\ny\nz\n")]) else {
        return;
    };
    write(&d, "a.txt", "one\ntwo\n");
    write(&d, "new.txt", "n\n");
    git(d.path(), &["mv", "old.txt", "ren.txt"]);
    // The bar row only exists with a blame; else the status line is last.
    let bar = |a: &mut App| {
        let last = screen(a)[13].trim_end().to_string();
        if last.starts_with(" NORMAL ") {
            String::new()
        } else {
            last
        }
    };

    let mut a = open(&d, "a.txt");
    chord(&mut a, 'B');
    settle(&mut a);
    let b = bar(&mut a);
    assert!(b.starts_with("t, ") && b.ends_with("ago, base"), "{b:?}");
    key(&mut a, KeyCode::Char('j'));
    assert_eq!(bar(&mut a), "");

    // Unsaved edits count.
    typ(&mut a, "Onew");
    key(&mut a, KeyCode::Esc);
    chord(&mut a, 'B');
    settle(&mut a);
    assert_eq!(bar(&mut a), "not committed yet");

    // Moved on (or edited) before the answer: dropped.
    chord(&mut a, 'B');
    key(&mut a, KeyCode::Char('j'));
    settle(&mut a);
    assert_eq!(bar(&mut a), "");
    chord(&mut a, 'B');
    typ(&mut a, "x");
    settle(&mut a);
    assert_eq!(bar(&mut a), "");

    for (file, want) in [("new.txt", "not committed yet"), ("ren.txt", "ago, base")] {
        let mut a = open(&d, file);
        chord(&mut a, 'B');
        settle(&mut a);
        assert!(bar(&mut a).ends_with(want), "{file}: {:?}", bar(&mut a));
    }
}

#[test]
fn space_c_picks_a_changed_file_and_jumps_to_its_first_hunk() {
    let Some(d) = repo(&[("a.txt", SIX), ("gone.txt", "g\n")]) else {
        return;
    };
    write(&d, "a.txt", "one\ntwo\nthree\nFOUR\nfive\nsix\n");
    fs::remove_file(d.path().join("gone.txt")).unwrap();
    let mut a = open(&d, ".");
    chord(&mut a, 'c');
    let s = screen(&mut a).join("\n");
    assert!(s.contains("M a.txt") && s.contains("D gone.txt"), "{s}");
    typ(&mut a, "a.t");
    key(&mut a, KeyCode::Enter);
    settle(&mut a);
    assert_eq!(line(&a), 3);

    // Typing before HEAD arrives cancels the jump.
    let mut a = open(&d, ".");
    chord(&mut a, 'c');
    typ(&mut a, "a.t");
    key(&mut a, KeyCode::Enter);
    key(&mut a, KeyCode::Char('j'));
    settle(&mut a);
    assert_eq!(line(&a), 1);

    let mut a = open(&d, ".");
    chord(&mut a, 'c');
    typ(&mut a, "gone");
    key(&mut a, KeyCode::Enter);
    assert_eq!(a.msg, "gone.txt: deleted");
    assert!(a.current().is_none());
}

#[test]
fn space_c_without_repo_or_changes_is_a_message() {
    let d = tempfile::tempdir().unwrap();
    let mut a = App::new(d.path()).unwrap();
    settle(&mut a);
    chord(&mut a, 'c');
    assert_eq!(a.msg, "not a git repository");
    let Some(d) = repo(&[("a.txt", "a\n")]) else {
        return;
    };
    let mut a = open(&d, ".");
    chord(&mut a, 'c');
    assert_eq!(a.msg, "no changes");
}
