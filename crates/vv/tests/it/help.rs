use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::fs;
use vv::app::{App, Overlay};

fn fixture() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("a.txt"), "hello\n").unwrap();
    d
}

fn app(d: &tempfile::TempDir, path: &str) -> App {
    App::new(&d.path().join(path)).unwrap()
}

fn key(a: &mut App, c: char) {
    a.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
}
fn code(a: &mut App, c: KeyCode) {
    a.key(KeyEvent::new(c, KeyModifiers::NONE));
}

fn screen_at(a: &mut App, w: u16, h: u16) -> String {
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    t.draw(|f| a.draw(f)).unwrap();
    let buf = t.backend().buffer().clone();
    (0..h)
        .map(|y| {
            (0..w)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn screen(a: &mut App) -> String {
    screen_at(a, 80, 24)
}

fn helping(a: &App) -> bool {
    matches!(a.overlay, Some(Overlay::Help(_)))
}

/// All help pages, concatenated.
fn all_pages(a: &mut App) -> String {
    let mut s = screen(a);
    for _ in 0..20 {
        code(a, KeyCode::PageDown);
        s.push_str(&screen(a));
    }
    s
}

#[test]
fn space_shows_which_key_and_next_key_runs_the_chord() {
    let d = fixture();
    for path in [".", "a.txt"] {
        let mut a = app(&d, path);
        key(&mut a, ' ');
        let s = screen_at(&mut a, 80, 12);
        for want in ["toggle tree", "find file", "close buffer", "blame", "help"] {
            assert!(s.contains(want), "{path}: {want}\n{s}");
        }
        key(&mut a, 'e');
        assert!(!a.tree_visible);
        assert!(!screen(&mut a).contains("find file") || path == ".");
    }
}

#[test]
fn any_key_closes_which_key() {
    let d = fixture();
    let mut a = app(&d, "a.txt");
    key(&mut a, ' ');
    code(&mut a, KeyCode::Esc);
    assert!(!screen(&mut a).contains("close buffer"));
}

#[test]
fn help_opens_from_tree_leader_and_f1_and_closes() {
    let d = fixture();
    let mut a = app(&d, ".");
    key(&mut a, '?');
    assert!(helping(&a));
    key(&mut a, 'q');
    assert!(!helping(&a) && !a.quit);

    let mut a = app(&d, "a.txt");
    key(&mut a, ' ');
    key(&mut a, '?');
    assert!(helping(&a));
    code(&mut a, KeyCode::Esc);
    assert!(!helping(&a));

    key(&mut a, 'i');
    code(&mut a, KeyCode::F(1));
    assert!(helping(&a));
    a.paste("zzz");
    key(&mut a, 'x');
    assert!(helping(&a));
    code(&mut a, KeyCode::Esc);
    assert!(!a.current().unwrap().dirty());
}

#[test]
fn f1_does_not_replace_another_overlay() {
    let d = fixture();
    let mut a = app(&d, ".");
    key(&mut a, 'a'); // new-file prompt
    code(&mut a, KeyCode::F(1));
    assert!(matches!(a.overlay, Some(Overlay::Prompt(_))));
}

#[test]
fn help_lists_every_lane() {
    let d = fixture();
    let mut a = app(&d, ".");
    key(&mut a, '?');
    let s = all_pages(&mut a);
    for want in [
        "Space s",
        "Space S",
        "Space R",
        "Space r",
        "Space x",
        "Space ?",
        "H / L",
        "gd",
        "gr",
        "Ctrl-o / Ctrl-i",
        "Ctrl-n / Ctrl-p",
        ":!cmd",
        ":w!",
        "F1",
        "gcc",
        "Ctrl-d",
        "iw",
        "Space h",
        "Space u",
        "Space g",
        "Space c",
        "Space B",
        "]c / [c",
        ":%s",
    ] {
        assert!(s.contains(want), "{want}\n{s}");
    }
}

#[test]
fn help_scrolls_both_ways() {
    let d = fixture();
    let mut a = app(&d, ".");
    key(&mut a, '?');
    let top = screen(&mut a);
    key(&mut a, 'j');
    assert_ne!(screen(&mut a), top);
    key(&mut a, 'k');
    assert_eq!(screen(&mut a), top);
    code(&mut a, KeyCode::PageDown);
    assert_ne!(screen(&mut a), top);
    code(&mut a, KeyCode::PageUp);
    assert_eq!(screen(&mut a), top);
    // Scrolling past the end stops there: one step up moves at once.
    for _ in 0..500 {
        code(&mut a, KeyCode::Down);
    }
    let end = screen(&mut a);
    code(&mut a, KeyCode::Up);
    assert_ne!(screen(&mut a), end);
}

#[test]
fn start_screen_shows_logo_keys_and_recent_files() {
    let d = fixture();
    let mut a = app(&d, ".");
    let s = screen(&mut a);
    for want in ["\\_/", "find file", "F1", "help"] {
        assert!(s.contains(want), "{want}\n{s}");
    }
    assert!(!s.contains("recent"), "{s}");
    a.recent = vec![a.root.join("src/one.rs"), "/elsewhere/two.rs".into()];
    let s = screen(&mut a);
    let one = s.find("src/one.rs").unwrap_or_else(|| panic!("{s}"));
    assert!(s.find("/elsewhere/two.rs").unwrap() > one, "{s}");
}

#[test]
fn small_terminals_do_not_panic() {
    let d = fixture();
    let mut a = app(&d, ".");
    a.recent = vec![a.root.join("a.txt"); 40];
    for (w, h) in [(1, 1), (4, 3), (8, 4), (20, 5), (30, 8)] {
        screen_at(&mut a, w, h);
        key(&mut a, ' ');
        screen_at(&mut a, w, h);
        key(&mut a, '?');
        screen_at(&mut a, w, h);
        code(&mut a, KeyCode::PageDown);
        screen_at(&mut a, w, h);
        code(&mut a, KeyCode::Esc);
    }
}

#[test]
fn cli_help_points_to_the_key_help() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_vv"))
        .arg("--help")
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    for want in ["F1", "Space r", "Space R", "gr", ":!cmd", "Ctrl-n"] {
        assert!(s.contains(want), "{want}\n{s}");
    }
}

#[test]
fn help_uses_two_columns_from_ninety_cells() {
    let d = fixture();
    let mut a = app(&d, ".");
    key(&mut a, '?');
    for (w, two) in [(80, false), (90, true), (110, true)] {
        let s = screen_at(&mut a, w, 30);
        let row = s.lines().find(|l| l.contains("General")).unwrap();
        let after = row.split("General").nth(1).unwrap();
        assert_eq!(after.chars().any(char::is_alphabetic), two, "{w}\n{s}");
    }
}

#[test]
fn which_key_does_not_repeat_space_in_the_bar() {
    let d = fixture();
    let mut a = app(&d, "a.txt");
    key(&mut a, ' ');
    let s = screen(&mut a);
    assert!(s.contains("toggle tree") && !s.contains("Space-"), "{s}");
}
