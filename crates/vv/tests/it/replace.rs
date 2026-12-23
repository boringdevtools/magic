use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};
use vv::app::{App, Overlay};

fn code(a: &mut App, c: KeyCode) {
    a.key(KeyEvent::new(c, KeyModifiers::NONE));
}

fn typ(a: &mut App, s: &str) {
    for c in s.chars() {
        code(a, KeyCode::Char(c));
    }
}

fn screen(a: &mut App) -> String {
    let mut t = Terminal::new(TestBackend::new(100, 16)).unwrap();
    t.draw(|f| a.draw(f)).unwrap();
    let b = t.backend().buffer().clone();
    (0..16)
        .map(|y| {
            (0..100)
                .map(|x| b[(x, y)].symbol().to_string())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `Space R`, pattern, replacement; waits for the finished preview.
fn preview(a: &mut App, pattern: &str, replacement: &str) -> String {
    typ(a, " R");
    typ(a, pattern);
    code(a, KeyCode::Enter);
    typ(a, replacement);
    code(a, KeyCode::Enter);
    let t = Instant::now();
    loop {
        a.tick();
        let s = screen(a);
        if s.contains(" hits") && !s.contains("scanning") {
            return s;
        }
        assert!(t.elapsed() < Duration::from_secs(5), "timeout\n{s}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Ticks until the apply thread is done.
fn finish(a: &mut App) {
    let t = Instant::now();
    while a.replacing() {
        a.tick();
        assert!(t.elapsed() < Duration::from_secs(5), "timeout");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Enter on the preview, then wait for the writes.
fn apply(a: &mut App) {
    code(a, KeyCode::Enter);
    finish(a);
}

fn dir(files: &[(&str, &[u8])]) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    for (name, data) in files {
        let p = d.path().join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, data).unwrap();
    }
    d
}

fn read(d: &Path, name: &str) -> Vec<u8> {
    fs::read(d.join(name)).unwrap()
}

#[test]
fn preview_toggle_and_apply_with_captures() {
    let d = dir(&[("a.txt", b"foo1 foo2\nbar\n"), ("sub/b.txt", b"x foo3\n")]);
    let mut a = App::new(d.path()).unwrap();
    let s = preview(&mut a, "foo(\\d)", "n$1");
    assert!(s.contains("3 hits"), "{s}");
    assert!(s.contains("[x] a.txt:1"), "{s}");
    assert!(s.contains("foo1 foo2 -> n1 foo2"), "{s}");
    assert!(s.contains("[x] sub/b.txt:1"), "{s}");
    // Uncheck the second hit.
    code(&mut a, KeyCode::Down);
    typ(&mut a, " ");
    assert!(screen(&mut a).contains("[ ] a.txt:1"));
    apply(&mut a);
    assert!(a.overlay.is_none(), "{}", screen(&mut a));
    assert_eq!(read(d.path(), "a.txt"), b"n1 foo2\nbar\n");
    assert_eq!(read(d.path(), "sub/b.txt"), b"x n3\n");
    assert!(a.msg.contains("replaced 2"), "{}", a.msg);
}

#[test]
fn toggle_all_and_esc_write_nothing() {
    let d = dir(&[("a.txt", b"foo foo\n")]);
    let mut a = App::new(d.path()).unwrap();
    preview(&mut a, "foo", "bar");
    typ(&mut a, "a");
    assert!(screen(&mut a).contains("0 checked"));
    apply(&mut a);
    assert_eq!(read(d.path(), "a.txt"), b"foo foo\n");
    assert!(a.overlay.is_some());
    typ(&mut a, "a");
    assert!(screen(&mut a).contains("2 checked"));
    code(&mut a, KeyCode::Esc);
    assert!(a.overlay.is_none());
    assert_eq!(read(d.path(), "a.txt"), b"foo foo\n");
}

#[test]
fn changed_since_preview_is_skipped_and_reported() {
    let d = dir(&[("a.txt", b"foo\n"), ("b.txt", b"foo\n")]);
    let mut a = App::new(d.path()).unwrap();
    preview(&mut a, "foo", "bar");
    // Same length, so only the content tells.
    fs::write(d.path().join("a.txt"), "fox\n").unwrap();
    apply(&mut a);
    let s = screen(&mut a);
    assert!(s.contains("a.txt: changed since preview"), "{s}");
    assert_eq!(read(d.path(), "a.txt"), b"fox\n");
    assert_eq!(read(d.path(), "b.txt"), b"bar\n");
    code(&mut a, KeyCode::Esc);
    assert!(a.overlay.is_none());
}

#[test]
fn dirty_buffer_is_skipped_clean_buffer_reloads() {
    let d = dir(&[("a.txt", b"foo\n"), ("b.txt", b"foo\n")]);
    let mut a = App::new(d.path()).unwrap();
    a.open_file(&d.path().join("b.txt"));
    a.open_file(&d.path().join("a.txt"));
    a.key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL));
    typ(&mut a, "Ax");
    code(&mut a, KeyCode::Esc);
    preview(&mut a, "foo", "bar");
    apply(&mut a);
    let s = screen(&mut a);
    assert!(s.contains("a.txt: unsaved changes"), "{s}");
    assert_eq!(read(d.path(), "a.txt"), b"foo\n");
    assert_eq!(read(d.path(), "b.txt"), b"bar\n");
    let line = |a: &App, n: &str| {
        let b = a.bufs.iter().find(|b| b.path.ends_with(n)).unwrap();
        (b.editor.buffer().line(0).to_string(), b.dirty())
    };
    assert_eq!(line(&a, "a.txt"), ("foox".into(), true));
    assert_eq!(line(&a, "b.txt"), ("bar".into(), false));
}

#[cfg(unix)]
#[test]
fn bytes_and_mode_are_preserved() {
    use std::os::unix::fs::PermissionsExt;
    let d = dir(&[("a.txt", b"\xef\xbb\xbffoo\r\nkeep\nfoo\r\n\r\nfoo")]);
    let p = d.path().join("a.txt");
    fs::set_permissions(&p, fs::Permissions::from_mode(0o751)).unwrap();
    let mut a = App::new(d.path()).unwrap();
    preview(&mut a, "^foo$", "ba");
    apply(&mut a);
    assert_eq!(
        read(d.path(), "a.txt"),
        b"\xef\xbb\xbfba\r\nkeep\nba\r\n\r\nba"
    );
    assert_eq!(
        fs::metadata(&p).unwrap().permissions().mode() & 0o7777,
        0o751
    );
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1, "temp left over");
}

#[test]
fn binary_and_non_utf8_are_left_alone() {
    let d = dir(&[
        ("bin", b"foo\0foo"),
        ("latin", b"foo \xff\n"),
        ("ok", b"foo\n"),
    ]);
    let mut a = App::new(d.path()).unwrap();
    let s = preview(&mut a, "foo", "bar");
    assert!(s.contains("1 hits"), "{s}");
    assert!(s.contains("2 files not searched"), "{s}");
    apply(&mut a);
    assert_eq!(read(d.path(), "bin"), b"foo\0foo");
    assert_eq!(read(d.path(), "latin"), b"foo \xff\n");
    assert_eq!(read(d.path(), "ok"), b"bar\n");
}

#[cfg(unix)]
#[test]
fn symlinks_never_lead_out_of_the_root() {
    use std::os::unix::fs::symlink;
    let out = dir(&[("f", b"foo\n"), ("d/g", b"foo\n")]);
    let d = dir(&[("f", b"foo\n"), ("d/g", b"foo\n")]);
    symlink(out.path().join("f"), d.path().join("link")).unwrap();
    let mut a = App::new(d.path()).unwrap();
    let s = preview(&mut a, "foo", "bar");
    assert!(s.contains("2 hits"), "{s}");
    // After the preview, a file and a parent directory turn into links.
    fs::remove_file(d.path().join("f")).unwrap();
    symlink(out.path().join("f"), d.path().join("f")).unwrap();
    fs::remove_dir_all(d.path().join("d")).unwrap();
    symlink(out.path().join("d"), d.path().join("d")).unwrap();
    apply(&mut a);
    let s = screen(&mut a);
    assert!(s.contains("f: is a link now"), "{s}");
    assert!(s.contains("d/g: is a link now"), "{s}");
    assert_eq!(read(out.path(), "f"), b"foo\n");
    assert_eq!(read(out.path(), "d/g"), b"foo\n");
    assert!(d.path().join("f").is_symlink());
}

#[test]
fn capped_preview_says_so_and_replaces_only_the_listed() {
    let d = dir(&[("a.txt", "x\n".repeat(1200).as_bytes())]);
    let mut a = App::new(d.path()).unwrap();
    let s = preview(&mut a, "x", "y");
    assert!(s.contains("1000 hits"), "{s}");
    assert!(s.contains("capped"), "{s}");
    apply(&mut a);
    let want = "y\n".repeat(1000) + &"x\n".repeat(200);
    assert_eq!(read(d.path(), "a.txt"), want.as_bytes());
}

#[test]
fn bad_regex_stays_at_the_pattern_and_scan_can_be_cancelled() {
    let d = dir(&[("a.txt", b"foo\n")]);
    let mut a = App::new(d.path()).unwrap();
    typ(&mut a, " R(");
    code(&mut a, KeyCode::Enter);
    let s = screen(&mut a);
    assert!(s.contains("replace pattern (regex): ("), "{s}");
    assert!(a.msg.contains("bad pattern"), "{}", a.msg);
    code(&mut a, KeyCode::Backspace);
    a.paste("foo");
    code(&mut a, KeyCode::Enter);
    typ(&mut a, "bar");
    code(&mut a, KeyCode::Enter);
    // No tick: the scan is still "running" for the app.
    code(&mut a, KeyCode::Enter);
    assert!(matches!(a.overlay, Some(Overlay::Replace(_))));
    code(&mut a, KeyCode::Esc);
    assert!(a.overlay.is_none());
    a.tick();
    assert_eq!(read(d.path(), "a.txt"), b"foo\n");
}

#[test]
fn apply_runs_off_the_key_and_keeps_later_edits() {
    let d = dir(&[("a.txt", b"foo\n"), ("b.txt", b"foo\n")]);
    let mut a = App::new(d.path()).unwrap();
    a.open_file(&d.path().join("a.txt"));
    a.key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL));
    preview(&mut a, "foo", "bar");
    code(&mut a, KeyCode::Enter);
    assert!(a.replacing(), "{}", a.msg);
    typ(&mut a, "Ax");
    code(&mut a, KeyCode::Esc);
    finish(&mut a);
    let b = a.current().unwrap();
    assert_eq!((b.editor.buffer().line(0), b.dirty()), ("foox", true));
    assert_eq!(read(d.path(), "b.txt"), b"bar\n");
}

#[test]
fn quit_waits_for_the_apply() {
    let names: Vec<String> = (0..300).map(|i| format!("f{i}")).collect();
    let files: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b"foo\n"[..])).collect();
    let d = dir(&files);
    let mut a = App::new(d.path()).unwrap();
    preview(&mut a, "foo", "bar");
    code(&mut a, KeyCode::Enter);
    assert!(a.replacing());
    a.key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL));
    assert!(a.quit);
    for n in &names {
        assert_eq!(read(d.path(), n), b"bar\n", "{n}");
    }
}
