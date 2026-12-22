//! Vim modes together with the IDE features: pairs, completion, `.`, mouse, jumps, ex.
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use std::fs;
use vv::app::{App, Mode};

fn draw(a: &mut App) {
    let mut t = Terminal::new(TestBackend::new(80, 12)).unwrap();
    t.draw(|f| a.draw(f)).unwrap();
}

/// `\x1b` = Esc, `\n` = Enter, `\x08` = Backspace, `\x0e` = Ctrl-n, `\x0f` = Ctrl-o.
fn keys(a: &mut App, s: &str) {
    for c in s.chars() {
        let none = KeyModifiers::NONE;
        let (code, m) = match c {
            '\x1b' => (KeyCode::Esc, none),
            '\n' => (KeyCode::Enter, none),
            '\x08' => (KeyCode::Backspace, none),
            '\x0e' => (KeyCode::Char('n'), KeyModifiers::CONTROL),
            '\x0f' => (KeyCode::Char('o'), KeyModifiers::CONTROL),
            c => (KeyCode::Char(c), none),
        };
        a.key(KeyEvent::new(code, m));
        draw(a);
    }
}

fn open(text: &str) -> (tempfile::TempDir, App) {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("a.txt"), text).unwrap();
    let mut a = App::new(&d.path().join("a.txt")).unwrap();
    a.tree_visible = false;
    draw(&mut a);
    (d, a)
}

fn text(a: &App) -> String {
    a.current().unwrap().editor.text()
}

fn cur(a: &App) -> (usize, usize) {
    a.current().unwrap().editor.cursor_chars()
}

/// Left click on a char of the (unscrolled, only) buffer.
fn click(a: &mut App, line: u16, col: u16) {
    a.mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        // Gutter: three digits, the sign and one blank.
        column: 5 + col,
        row: line,
        modifiers: KeyModifiers::NONE,
    });
    draw(a);
}

#[test]
fn enter_between_braces_opens_an_indented_line() {
    let (_d, mut a) = open("");
    keys(&mut a, "if {\nx\x1b");
    assert_eq!(text(&a), "f {\n    x\n}");
    assert_eq!(cur(&a), (1, 4));
    keys(&mut a, "u");
    assert_eq!(text(&a), "");
}

#[test]
fn dot_repeats_auto_closed_pairs_as_typed() {
    let (_d, mut a) = open("\n\n");
    keys(&mut a, "if({\ny\x1b");
    assert_eq!(text(&a), "f({\n    y\n})\n\n");
    keys(&mut a, "G.");
    assert_eq!(text(&a), "f({\n    y\n})\nf({\n    y\n})\n");

    // The context at the repeat would not pair the quote (word before it).
    let (_d, mut a) = open("\nab\n");
    keys(&mut a, "i\"q\x1bj$.");
    assert_eq!(text(&a), "\"q\"\na\"q\"b\n");

    // Typed closers step over; counts repeat the same.
    let (_d, mut a) = open("");
    keys(&mut a, "3i()x\x1b");
    assert_eq!(text(&a), "()x()x()x");
    // A removed empty pair stays removed.
    let (_d, mut a) = open("\n\n");
    keys(&mut a, "iz(\x08\x1bj.");
    assert_eq!(text(&a), "z\nz\n");
}

#[test]
fn dot_repeats_a_completion() {
    let (_d, mut a) = open("xylophone\n\n\n");
    keys(&mut a, "jixy\x0e\x1bj.");
    assert_eq!(text(&a), "xylophone\nxylophone\nxylophone\n");
    keys(&mut a, "u");
    assert_eq!(text(&a), "xylophone\nxylophone\n\n");
}

#[test]
fn click_in_insert_mode_splits_the_undo_step_and_dot() {
    let (_d, mut a) = open("aa\nbb\n");
    keys(&mut a, "iX");
    click(&mut a, 1, 0);
    assert_eq!(a.mode(), Mode::Insert);
    keys(&mut a, "Y\x1b");
    assert_eq!(text(&a), "Xaa\nYbb\n");
    keys(&mut a, ".");
    assert_eq!(text(&a), "Xaa\nYYbb\n");
    keys(&mut a, "uu");
    assert_eq!(text(&a), "Xaa\nbb\n");
    keys(&mut a, "u");
    assert_eq!(text(&a), "aa\nbb\n");

    // A click with nothing typed after it leaves `.` alone.
    keys(&mut a, "iZ");
    click(&mut a, 1, 1);
    keys(&mut a, "\x1b.");
    assert_eq!(text(&a), "Zaa\nZbb\n");
}

#[test]
fn click_ends_visual_mode_and_pending_keys() {
    let (_d, mut a) = open("abc\ndef\n");
    keys(&mut a, "vl");
    click(&mut a, 1, 1);
    assert_eq!(a.mode(), Mode::Normal);
    assert_eq!(cur(&a), (1, 1));
    keys(&mut a, "d");
    click(&mut a, 0, 0);
    keys(&mut a, "x");
    assert_eq!(text(&a), "bc\ndef\n");
}

#[test]
fn far_motions_record_jumps() {
    for far in ["G", "4gg", ":4\n", "/x4\n", "*"] {
        let (_d, mut a) = open("x4\n2\n3\nx4\n5");
        keys(&mut a, "l");
        keys(&mut a, far);
        assert_ne!(cur(&a), (0, 1), "{far:?}");
        keys(&mut a, "\x0f");
        assert_eq!(cur(&a), (0, 1), "{far:?}");
    }
}

#[test]
fn shell_and_forced_write_commands() {
    let (d, mut a) = open("a!b\n");
    keys(&mut a, ":s!a!c!\n");
    assert_eq!(text(&a), "c!b\n");
    fs::write(d.path().join("a.txt"), "other, longer\n").unwrap();
    keys(&mut a, ":wq\n");
    assert!(!a.quit);
    keys(&mut a, ":wq!\n");
    assert!(a.quit);
    assert_eq!(fs::read_to_string(d.path().join("a.txt")).unwrap(), "c!b\n");
}
