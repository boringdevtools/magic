//! Soft wrap by default, and selecting with Shift+arrows and the mouse.

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use std::cell::RefCell;
use std::fs;
use std::rc::Rc;
use vv::app::{App, Clipboard, Mode};

#[derive(Default, Clone)]
struct Fake(Rc<RefCell<Vec<String>>>);

impl Clipboard for Fake {
    fn copy(&mut self, text: &str) {
        self.0.borrow_mut().push(text.into());
    }
    fn paste(&mut self) -> Option<String> {
        None
    }
}

impl Fake {
    fn last(&self) -> String {
        self.0.borrow().last().cloned().unwrap_or_default()
    }
}

/// 80x12: tree 0..30, gutter 30..35, 45 cells of text from 35, 11 rows of text.
fn open(body: &str) -> (tempfile::TempDir, App, Fake) {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("a.txt"), body).unwrap();
    let mut a = App::new(&d.path().join("a.txt")).unwrap();
    let f = Fake::default();
    a.set_clipboard(Box::new(f.clone()));
    draw(&mut a);
    (d, a, f)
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

fn press(a: &mut App, c: KeyCode, m: KeyModifiers) {
    a.key(KeyEvent::new(c, m));
    draw(a);
}
fn keys(a: &mut App, s: &str) {
    for c in s.chars() {
        let code = if c == '\x1b' {
            KeyCode::Esc
        } else {
            KeyCode::Char(c)
        };
        press(a, code, KeyModifiers::NONE);
    }
}
fn shift(a: &mut App, c: KeyCode) {
    press(a, c, KeyModifiers::SHIFT);
}
fn copy(a: &mut App) {
    press(a, KeyCode::Char('c'), KeyModifiers::CONTROL);
}
fn mouse(a: &mut App, kind: MouseEventKind, x: u16, y: u16) {
    a.mouse(MouseEvent {
        kind,
        column: x,
        row: y,
        modifiers: KeyModifiers::NONE,
    });
    draw(a);
}
fn drag(a: &mut App, from: (u16, u16), to: (u16, u16)) {
    mouse(a, MouseEventKind::Down(MouseButton::Left), from.0, from.1);
    mouse(a, MouseEventKind::Drag(MouseButton::Left), to.0, to.1);
}
fn release(a: &mut App, x: u16, y: u16) {
    mouse(a, MouseEventKind::Up(MouseButton::Left), x, y);
}
fn cur(a: &App) -> (usize, usize) {
    a.current().unwrap().editor.cursor_chars()
}

/// 100 different-looking cells, without blanks: rows of 45, 45, 10.
fn long() -> String {
    ('a'..='z').cycle().take(100).collect()
}

#[test]
fn long_lines_wrap_by_default_and_space_w_toggles() {
    let (_d, mut a, _) = open(&format!("{}END\nnext\n", long()));
    assert!(draw(&mut a).contains("END"));
    keys(&mut a, " w");
    assert!(!draw(&mut a).contains("END"));
    assert_eq!(a.msg, "line wrap off");
    keys(&mut a, " w");
    assert!(draw(&mut a).contains("END"));
    assert_eq!(a.msg, "line wrap on");
}

#[test]
fn arrows_move_by_screen_row_and_j_by_line() {
    let (_d, mut a, _) = open(&format!("{}\nnext\n", long()));
    keys(&mut a, "ll");
    press(&mut a, KeyCode::Down, KeyModifiers::NONE);
    assert_eq!(cur(&a), (0, 47));
    press(&mut a, KeyCode::Down, KeyModifiers::NONE);
    press(&mut a, KeyCode::Down, KeyModifiers::NONE);
    assert_eq!(cur(&a), (1, 2));
    press(&mut a, KeyCode::Up, KeyModifiers::NONE);
    assert_eq!(cur(&a), (0, 92));
    keys(&mut a, "gglj");
    assert_eq!(cur(&a), (1, 1));
}

#[test]
fn arrows_keep_the_column_over_short_rows() {
    let (_d, mut a, _) = open(&format!("{}\nab\n{}\n", long(), long()));
    keys(&mut a, "20l");
    for _ in 0..4 {
        press(&mut a, KeyCode::Down, KeyModifiers::NONE);
    }
    assert_eq!(cur(&a), (2, 20));
}

#[test]
fn half_page_down_skips_no_wrapped_text() {
    let body = format!("{}\n", long()).repeat(20);
    let (_d, mut a, _) = open(&body);
    press(&mut a, KeyCode::Char('d'), KeyModifiers::CONTROL);
    // 11 rows: 5 rows down = line 1, third row.
    assert_eq!(cur(&a), (1, 90));
    press(&mut a, KeyCode::Char('u'), KeyModifiers::CONTROL);
    assert_eq!(cur(&a), (0, 0));
}

#[test]
fn shift_arrows_select_and_ctrl_c_copies() {
    let (_d, mut a, f) = open("hello world\nsecond line\n");
    shift(&mut a, KeyCode::Right);
    assert_eq!(a.mode(), Mode::Visual);
    shift(&mut a, KeyCode::Right);
    copy(&mut a);
    assert_eq!(f.last(), "hel");
    assert_eq!(a.mode(), Mode::Normal);
    assert_eq!(a.msg, "copied 3 characters");
    shift(&mut a, KeyCode::Down);
    copy(&mut a);
    assert_eq!(f.last(), "hello world\ns");
    shift(&mut a, KeyCode::End);
    keys(&mut a, "y");
    assert_eq!(f.last(), "hello world");
}

#[test]
fn shift_down_selects_by_screen_row() {
    let (_d, mut a, f) = open(&format!("{}\nnext\n", long()));
    shift(&mut a, KeyCode::Down);
    copy(&mut a);
    assert_eq!(f.last(), long()[..46]);
}

#[test]
fn shift_arrows_in_insert_mode_select_from_the_caret() {
    let (_d, mut a, f) = open("abcdef\n");
    keys(&mut a, "3li");
    shift(&mut a, KeyCode::Right);
    assert_eq!(a.mode(), Mode::Visual);
    copy(&mut a);
    assert_eq!(f.last(), "d");
    keys(&mut a, "03li");
    shift(&mut a, KeyCode::Left);
    copy(&mut a);
    assert_eq!(f.last(), "c");
    // At the end of the line the caret is after the last character.
    keys(&mut a, "A");
    shift(&mut a, KeyCode::Left);
    shift(&mut a, KeyCode::Left);
    copy(&mut a);
    assert_eq!(f.last(), "ef");
}

#[test]
fn ctrl_c_without_a_selection_copies_nothing() {
    let (_d, mut a, f) = open("abc\n");
    copy(&mut a);
    assert!(f.0.borrow().is_empty());
}

#[test]
fn mouse_drag_selects_both_ways() {
    let (_d, mut a, f) = open("hello world\nsecond line\n");
    drag(&mut a, (41, 0), (45, 0));
    assert_eq!(a.mode(), Mode::Visual);
    release(&mut a, 45, 0);
    assert_eq!(a.mode(), Mode::Visual, "still selected");
    assert!(a.msg.contains("Ctrl-c"), "{}", a.msg);
    copy(&mut a);
    assert_eq!(f.last(), "world");
    drag(&mut a, (37, 1), (41, 0));
    release(&mut a, 41, 0);
    copy(&mut a);
    assert_eq!(f.last(), "world\nsec");
    // Past the line end: up to the last character.
    drag(&mut a, (41, 0), (70, 0));
    copy(&mut a);
    assert_eq!(f.last(), "world");
}

#[test]
fn mouse_drag_works_on_wrapped_rows_and_from_insert_mode() {
    let (_d, mut a, f) = open(&format!("{}\n", long()));
    keys(&mut a, "i");
    drag(&mut a, (35, 1), (37, 1));
    release(&mut a, 37, 1);
    copy(&mut a);
    assert_eq!(f.last(), long()[45..48]);
}

#[test]
fn a_click_without_moving_selects_nothing() {
    let (_d, mut a, _) = open("hello\n");
    drag(&mut a, (36, 0), (36, 0));
    release(&mut a, 36, 0);
    assert_eq!(a.mode(), Mode::Normal);
    // A drag that starts outside the text is none.
    mouse(&mut a, MouseEventKind::Drag(MouseButton::Left), 38, 0);
    assert_eq!(a.mode(), Mode::Normal);
}

#[test]
fn dragging_past_the_edge_scrolls_while_held() {
    let body: String = (0..50).map(|i| format!("l{i}\n")).collect();
    let (_d, mut a, f) = open(&body);
    drag(&mut a, (35, 9), (35, 11));
    for _ in 0..5 {
        a.tick();
        draw(&mut a);
    }
    let shown = draw(&mut a);
    assert!(!shown.contains(" l0 "), "{shown}");
    release(&mut a, 35, 11);
    let after = draw(&mut a);
    a.tick();
    assert_eq!(draw(&mut a), after, "no scrolling once released");
    copy(&mut a);
    let got = f.last();
    assert!(got.starts_with("l9\n") && got.contains("l15\n"), "{got}");
}
