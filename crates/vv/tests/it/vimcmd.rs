//! Comments, ex commands, clipboard, scroll keys, bracket highlight, visual fixes.
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::Modifier;
use std::cell::RefCell;
use std::fs;
use std::rc::Rc;
use vv::app::{App, Clipboard, Mode};

fn screen(a: &mut App) -> Buffer {
    let mut t = Terminal::new(TestBackend::new(80, 12)).unwrap();
    t.draw(|f| a.draw(f)).unwrap();
    t.backend().buffer().clone()
}

fn row(b: &Buffer, y: u16) -> String {
    (0..80).map(|x| b[(x, y)].symbol().to_string()).collect()
}

/// `\x1b` = Esc, `\n` = Enter.
fn keys(a: &mut App, s: &str) {
    for c in s.chars() {
        let code = match c {
            '\x1b' => KeyCode::Esc,
            '\n' => KeyCode::Enter,
            c => KeyCode::Char(c),
        };
        a.key(KeyEvent::new(code, KeyModifiers::NONE));
        screen(a);
    }
}

fn ctrl(a: &mut App, c: char) {
    a.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
    screen(a);
}

fn open(name: &str, text: &str) -> (tempfile::TempDir, App) {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join(name), text).unwrap();
    let mut a = App::new(&d.path().join(name)).unwrap();
    screen(&mut a);
    (d, a)
}

fn text(a: &App) -> String {
    a.current().unwrap().editor.text()
}

fn line(a: &App) -> usize {
    a.current().unwrap().editor.cursor_chars().0
}

#[track_caller]
fn check(name: &str, before: &str, input: &str, after: &str) {
    let (_d, mut a) = open(name, before);
    keys(&mut a, input);
    assert_eq!(text(&a), after, "{input:?} on {before:?}");
}

#[test]
fn gcc_toggles_with_count_and_dot() {
    let src = "  a();\n\n    b();\nc\n";
    check("a.rs", src, "3gcc", "  // a();\n\n  //   b();\nc\n");
    check("a.rs", "  // a\n  //b\n", "2gcc", "  a\n  b\n");
    check("a.rs", "// a\nb\n", "2gcc", "// // a\n// b\n");
    check("a.rs", "a\nb\n", "gccj.", "// a\n// b\n");
    check("a.sh", "a\n", "gcc", "# a\n");
    check("a.yaml", "a: 1\n", "gcc", "# a: 1\n");
    check("a.unknown", "a\n", "gcc", "# a\n");
    check("a.css", "  a {}\n", "gcc", "  /* a {} */\n");
    check("a.css", "  /* a {} */\n", "gcc", "  a {}\n");
    check(
        "a.html",
        "<p>\n</p>\n",
        "2gcc",
        "<!-- <p> -->\n<!-- </p> -->\n",
    );
}

#[test]
fn visual_gc_and_free_g_prefixes() {
    check("a.ts", "a\nb\nc\n", "Vjgc", "// a\n// b\nc\n");
    check("a.ts", "a\nb\nc\n", "Vjgcj.", "// a\n// // b\n// c\n");
    check("a.ts", "a\n", "gdgrx", "\n");
    let (_d, mut a) = open("a.ts", "a\nb\n");
    keys(&mut a, "vgc");
    assert_eq!(a.mode(), Mode::Normal);
}

#[test]
fn ex_line_jumps() {
    let (_d, mut a) = open("a.txt", "1\n2\n3\n4\n");
    keys(&mut a, ":3\n");
    assert_eq!(line(&a), 2);
    keys(&mut a, ":1\n");
    assert_eq!(line(&a), 0);
    keys(&mut a, ":$\n");
    assert_eq!(line(&a), 3);
    keys(&mut a, ":99\n");
    assert_eq!(line(&a), 3);
}

#[test]
fn substitute() {
    check("a.txt", "aa Aa\naa\n", ":s/a/x/\n", "xa Aa\naa\n");
    check("a.txt", "aa Aa\naa\n", ":s/a/x/g\n", "xx Ax\naa\n");
    check("a.txt", "aa Aa\naa\n", ":s/a/x/gi\n", "xx xx\naa\n");
    check("a.txt", "a/b\n", ":s/a\\/b/c\\/d/\n", "c/d\n");
    check("a.txt", "a/b\n", ":s#a/b#<&>#\n", "<a/b>\n");
    check("a.txt", "f(x)\n", ":s/f(x)/\\&/\n", "&\n");
    check("a.txt", "f(x)\n", ":s/\\(x\\)/\\1\\1/\n", "f(xx)\n");
    check("a.txt", "a\nb\na\nb", "jVj:s/^/- /\n", "a\n- b\n- a\nb");
    check("a.txt", "ab\n", ":s/b\n", "a\n");
}

#[test]
fn substitute_all_is_one_undo_step_with_a_message() {
    let (_d, mut a) = open("a.txt", "aa\nb\na\n");
    keys(&mut a, ":%s/a/x/g\n");
    assert_eq!(text(&a), "xx\nb\nx\n");
    assert_eq!(a.msg, "3 substitutions");
    keys(&mut a, "u");
    assert_eq!(text(&a), "aa\nb\na\n");
    keys(&mut a, ":%s/zz/x/\n");
    assert_eq!(a.msg, "pattern not found: zz");
}

#[test]
fn set_options_and_noh() {
    let (_d, mut a) = open("a.txt", &format!("{}end\nb\nc\n", "word ".repeat(20)));
    keys(&mut a, "jj:set rnu\n");
    let b = screen(&mut a);
    assert!(row(&b, 0).contains("  2 word"), "{}", row(&b, 0));
    assert!(row(&b, 2).contains("  3 c"), "{}", row(&b, 2));
    assert!(!row(&b, 1).contains("end"));
    keys(&mut a, ":set nornu wrap\n");
    let b = screen(&mut a);
    let all: String = (0..10).map(|y| row(&b, y)).collect();
    assert!(all.contains("end"), "{all}");
    assert!(row(&b, 0).contains("  1 word"));
    keys(&mut a, "k$");
    assert_eq!(line(&a), 1);
    keys(&mut a, ":set nowrap\n:noh\n");
    assert_eq!(a.msg, "");
    let b = screen(&mut a);
    assert!(row(&b, 1).contains("  2 "), "{}", row(&b, 1));
}

#[derive(Default, Clone)]
struct Fake(Rc<RefCell<(Vec<String>, String)>>);

impl Clipboard for Fake {
    fn copy(&mut self, text: &str) {
        let mut s = self.0.borrow_mut();
        s.0.push(text.into());
        s.1 = text.into();
    }
    fn paste(&mut self) -> Option<String> {
        Some(self.0.borrow().1.clone())
    }
}

#[test]
fn yanks_copy_deletes_do_not() {
    let (_d, mut a) = open("a.txt", "one\ntwo\nthree\n");
    let f = Fake::default();
    a.set_clipboard(Box::new(f.clone()));
    keys(&mut a, "yyddxjcwz\x1b");
    assert_eq!(f.0.borrow().0, ["one\n"]);
    keys(&mut a, "\"+dd");
    assert_eq!(f.0.borrow().0.len(), 2);
}

#[test]
fn plus_register_pastes_from_the_clipboard() {
    let (_d, mut a) = open("a.txt", "one\ntwo\n");
    let f = Fake::default();
    a.set_clipboard(Box::new(f.clone()));
    f.0.borrow_mut().1 = "ext\n".into();
    keys(&mut a, "yy");
    f.0.borrow_mut().1 = "ext\n".into();
    keys(&mut a, "\"+p");
    assert_eq!(text(&a), "one\next\ntwo\n");
    keys(&mut a, "p");
    assert_eq!(text(&a), "one\next\none\ntwo\n", "unnamed register kept");
    f.0.borrow_mut().1 = "Z".into();
    keys(&mut a, "gg\"*P");
    assert!(text(&a).starts_with("Zone\n"));
    let copies = f.0.borrow().0.len();
    keys(&mut a, "ggvl\"+p");
    assert!(text(&a).starts_with("Zne\n"), "{}", text(&a));
    assert_eq!(f.0.borrow().0.len(), copies, "replaced text is not copied");
}

#[test]
fn half_and_full_page_and_z_keys() {
    let body: String = (1..=100).map(|i| format!("l{i}\n")).collect();
    let (_d, mut a) = open("a.txt", &body);
    let top = |a: &App| a.current().unwrap().editor.top();
    ctrl(&mut a, 'd');
    assert_eq!((line(&a), top(&a)), (5, 5));
    ctrl(&mut a, 'u');
    assert_eq!((line(&a), top(&a)), (0, 0));
    ctrl(&mut a, 'f');
    assert_eq!((line(&a), top(&a)), (9, 9));
    ctrl(&mut a, 'b');
    assert_eq!((line(&a), top(&a)), (0, 0));
    keys(&mut a, ":50\nzz");
    assert_eq!(top(&a), 44);
    keys(&mut a, "zt");
    assert_eq!(top(&a), 49);
    keys(&mut a, "zb");
    assert_eq!(top(&a), 40);
}

#[test]
fn matching_bracket_is_highlighted() {
    let (_d, mut a) = open("a.txt", "(a)\n");
    let b = screen(&mut a);
    let x = (0..80).find(|&x| b[(x, 0)].symbol() == ")").unwrap();
    assert!(b[(x, 0)].modifier.contains(Modifier::BOLD));
    keys(&mut a, "l");
    let b = screen(&mut a);
    assert!(!b[(x, 0)].modifier.contains(Modifier::BOLD));
}

#[test]
fn visual_search_join_and_colon() {
    check("a.txt", "a b c b\n", "v/b\nnd", "\n");
    check("a.txt", "ab x ab y\n", "v*d", "b y\n");
    check("a.txt", "xb.b.b\n", "v/b\n\x1b0vnnd", ".b\n");
    check("a.txt", "a\nb\nc\nd\n", "VjjJ", "a b c\nd\n");
}

#[test]
fn open_below_the_last_line_without_final_newline() {
    let (_d, mut a) = open("a.txt", "a\nb");
    keys(&mut a, "jo\x1b");
    assert_eq!((text(&a).as_str(), line(&a)), ("a\nb\n\n", 2));
    check("a.txt", "a", "A\n\x1b", "a\n\n");
    check("a.txt", "a\nb", "joc\x1b", "a\nb\nc");
}

#[test]
fn gcc_handles_non_ascii_indent() {
    check("a.yaml", "\u{a0}# x\n", "gcc", "\u{a0}x\n");
    check("a.rs", "\u{3000}// foo\n", "gcc", "\u{3000}foo\n");
    check("a.rs", " a\n\u{3000}b\n", "2gcc", " // a\n// \u{3000}b\n");
}

#[test]
fn visual_shift_stays_on_the_selected_lines() {
    check("a.rs", "ab\n\ncd\n", "jv>", "ab\n\ncd\n");
    check("a.rs", "ab\ncd\nef\n", "v$>", "    ab\ncd\nef\n");
}

#[test]
fn substitute_takes_a_leading_star_literally() {
    check("a.rs", "*a*\n", ":s/*/x/\n", "xa*\n");
}
