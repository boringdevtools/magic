use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::fs;
use vv::app::{App, Mode};

fn open(name: &str, text: &str) -> (tempfile::TempDir, App) {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join(name), text).unwrap();
    let mut a = App::new(&d.path().join(name)).unwrap();
    draw(&mut a);
    (d, a)
}

fn draw(a: &mut App) -> String {
    let mut t = Terminal::new(TestBackend::new(80, 12)).unwrap();
    t.draw(|f| a.draw(f)).unwrap();
    let buf = t.backend().buffer().clone();
    (0..12)
        .map(|y| {
            (0..80)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn press(a: &mut App, code: KeyCode, m: KeyModifiers) {
    a.key(KeyEvent::new(code, m));
    draw(a);
}

/// Type keys; `\x1b` = Esc, `\n` = Enter, `\x08` = Backspace, `\x0e`/`\x10`/`\x05` = Ctrl-n/p/e.
fn keys(a: &mut App, s: &str) {
    for c in s.chars() {
        let none = KeyModifiers::NONE;
        let ctrl = KeyModifiers::CONTROL;
        match c {
            '\x1b' => press(a, KeyCode::Esc, none),
            '\n' => press(a, KeyCode::Enter, none),
            '\x08' => press(a, KeyCode::Backspace, none),
            '\x0e' => press(a, KeyCode::Char('n'), ctrl),
            '\x10' => press(a, KeyCode::Char('p'), ctrl),
            '\x05' => press(a, KeyCode::Char('e'), ctrl),
            c => press(a, KeyCode::Char(c), none),
        }
    }
}

fn text(a: &App) -> String {
    a.current().unwrap().editor.text()
}

fn cur(a: &App) -> (usize, usize) {
    a.current().unwrap().editor.cursor_chars()
}

#[test]
fn brackets_and_quotes_pair_and_step_over() {
    let (_d, mut a) = open("a.txt", "");
    keys(&mut a, "iif([{\"x");
    assert_eq!(text(&a), "if([{\"x\"}])");
    keys(&mut a, "\"}])");
    assert_eq!(text(&a), "if([{\"x\"}])");
    assert_eq!(cur(&a), (0, 11));
}

#[test]
fn backspace_removes_empty_pair_within_one_insert() {
    let (_d, mut a) = open("a.txt", "");
    keys(&mut a, "if(\x08");
    assert_eq!(text(&a), "f");
    keys(&mut a, "\x1bu");
    assert_eq!(text(&a), "", "the whole insert is one undo step");
    let (_d, mut a) = open("b.txt", "");
    keys(&mut a, "i''\x08");
    assert_eq!(
        text(&a),
        "'",
        "not an empty pair any more after stepping over"
    );
}

#[test]
fn no_auto_quote_after_word_backslash_or_lifetime_position() {
    let (_d, mut a) = open("a.txt", "");
    keys(&mut a, "idon't \\\" a`");
    assert_eq!(text(&a), "don't \\\" a`");
    let (_d, mut a) = open("a.rs", "");
    keys(&mut a, "iV<'a> &'a ");
    assert_eq!(text(&a), "V<'a> &'a ");
    keys(&mut a, "'");
    assert_eq!(text(&a), "V<'a> &'a '", "never paired in Rust");
    keys(&mut a, " = 'x'");
    assert_eq!(text(&a), "V<'a> &'a ' = 'x'");
}

#[test]
fn paste_is_not_auto_closed() {
    let (_d, mut a) = open("a.txt", "");
    keys(&mut a, "i");
    a.paste("f(\"");
    assert_eq!(text(&a), "f(\"");
}

#[test]
fn completion_cycles_accepts_and_cancels() {
    let (_d, mut a) = open("a.txt", "alpha alpine beta\n\n");
    keys(&mut a, "jial\x0e");
    assert_eq!(text(&a), "alpha alpine beta\nalpha\n");
    assert!(draw(&mut a).matches("alpine").count() >= 2, "popup");
    keys(&mut a, "\x0e");
    assert_eq!(text(&a), "alpha alpine beta\nalpine\n");
    keys(&mut a, "\x0e");
    assert_eq!(text(&a), "alpha alpine beta\nalpha\n", "wraps");
    keys(&mut a, "\x10");
    assert_eq!(text(&a), "alpha alpine beta\nalpine\n");
    keys(&mut a, "\x05");
    assert_eq!(text(&a), "alpha alpine beta\nal\n");
    assert_eq!(a.mode(), Mode::Insert);
    assert_eq!(draw(&mut a).matches("alpine").count(), 1, "closed");
    keys(&mut a, "\x10 ");
    assert_eq!(text(&a), "alpha alpine beta\nalpine \n");
    keys(&mut a, "be\x0e\x1b");
    assert_eq!(text(&a), "alpha alpine beta\nalpine beta\n");
    assert_eq!(a.mode(), Mode::Normal);
    assert_eq!(draw(&mut a).matches("alpine").count(), 2);
}

#[test]
fn completion_undo_is_clean() {
    let (_d, mut a) = open("a.txt", "xylophone\n\n");
    keys(&mut a, "jixy\x0e\x0e\x1b");
    assert_eq!(text(&a), "xylophone\nxylophone\n");
    keys(&mut a, "u");
    assert_eq!(text(&a), "xylophone\n\n", "one insert, one undo step");
}

#[test]
fn completion_nearest_first_and_other_buffers() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("a.txt"), "wfar\n\n\nwnear\n\n").unwrap();
    fs::write(d.path().join("b.txt"), "wother\n").unwrap();
    let mut a = App::new(&d.path().join("b.txt")).unwrap();
    a.open_file(&d.path().join("a.txt"));
    draw(&mut a);
    keys(&mut a, "jjjjiw\x0e");
    assert_eq!(text(&a), "wfar\n\n\nwnear\nwnear\n");
    keys(&mut a, "\x0e\x0e");
    assert_eq!(text(&a), "wfar\n\n\nwnear\nwother\n");
}

#[test]
fn completion_adds_project_symbols() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("a.rs"), "").unwrap();
    fs::write(d.path().join("lib.rs"), "fn zebra_crossing() {}\n").unwrap();
    let mut a = App::new(&d.path().join("a.rs")).unwrap();
    draw(&mut a);
    keys(&mut a, "izeb\x0e");
    for _ in 0..500 {
        a.tick();
        if text(&a) != "zeb" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(text(&a), "zebra_crossing");
}
