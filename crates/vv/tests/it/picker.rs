use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::fs;
use std::time::{Duration, Instant};
use vv::app::{App, Focus};

fn fixture() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    fs::create_dir(d.path().join("src")).unwrap();
    fs::write(
        d.path().join("src/main.rs"),
        "fn main() {\n    let needle = 1;\n}\n",
    )
    .unwrap();
    fs::write(d.path().join("README.md"), "hello\n").unwrap();
    d
}

fn app(d: &tempfile::TempDir) -> App {
    App::new(d.path()).unwrap()
}

fn code(a: &mut App, c: KeyCode) {
    a.key(KeyEvent::new(c, KeyModifiers::NONE));
}
fn typ(a: &mut App, s: &str) {
    for c in s.chars() {
        code(a, KeyCode::Char(c));
    }
}

fn wait_items(a: &mut App) {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(2) {
        a.tick();
        let mut term = Terminal::new(TestBackend::new(80, 12)).unwrap();
        term.draw(|f| a.draw(f)).unwrap();
        let b = term.backend().buffer().clone();
        let s: String = (0..12)
            .flat_map(|y| (0..80).map(move |x| (x, y)))
            .map(|(x, y)| b[(x, y)].symbol().to_string())
            .collect();
        if s.contains("main.rs:2") {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("no grep results");
}

fn wait_for(a: &mut App, needle: &str) {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(2) {
        a.tick();
        let mut term = Terminal::new(TestBackend::new(80, 12)).unwrap();
        term.draw(|f| a.draw(f)).unwrap();
        let b = term.backend().buffer().clone();
        let s: String = (0..12)
            .flat_map(|y| (0..80).map(move |x| (x, y)))
            .map(|(x, y)| b[(x, y)].symbol().to_string())
            .collect();
        if s.contains(needle) && !s.contains("indexing") {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("never showed {needle}");
}

#[test]
fn space_f_filters_and_opens() {
    let d = fixture();
    let mut a = app(&d);
    typ(&mut a, " f");
    assert!(a.overlay.is_some());
    typ(&mut a, "mainrs");
    wait_for(&mut a, "src/main.rs");
    code(&mut a, KeyCode::Enter);
    assert!(a.overlay.is_none());
    assert!(a.current().unwrap().path.ends_with("src/main.rs"));
    assert_eq!(a.focus, Focus::Editor);
}

#[test]
fn space_b_switches() {
    let d = fixture();
    let mut a = app(&d);
    a.open_file(&d.path().canonicalize().unwrap().join("src/main.rs"));
    a.open_file(&d.path().canonicalize().unwrap().join("README.md"));
    assert_eq!(a.cur, 1);
    typ(&mut a, " b");
    code(&mut a, KeyCode::Up);
    code(&mut a, KeyCode::Enter);
    assert_eq!(a.cur, 0);
    assert_eq!(a.focus, Focus::Editor);
}

#[test]
fn space_slash_greps_and_jumps() {
    let d = fixture();
    let mut a = app(&d);
    typ(&mut a, " /");
    typ(&mut a, "needle");
    wait_items(&mut a);
    code(&mut a, KeyCode::Enter);
    assert!(a.current().unwrap().path.ends_with("src/main.rs"));
    assert_eq!(a.current().unwrap().editor.cursor_chars().0, 1);
    assert_eq!(a.focus, Focus::Editor);
}

#[test]
fn new_query_replaces_old_results_and_esc_closes() {
    let d = fixture();
    let mut a = app(&d);
    typ(&mut a, " /");
    typ(&mut a, "needle");
    wait_items(&mut a);
    typ(&mut a, "zzz");
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(300) {
        a.tick();
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut term = Terminal::new(TestBackend::new(80, 12)).unwrap();
    term.draw(|f| a.draw(f)).unwrap();
    let b = term.backend().buffer().clone();
    let all: String = (0..12)
        .flat_map(|y| (0..80).map(move |x| (x, y)))
        .map(|(x, y)| b[(x, y)].symbol().to_string())
        .collect();
    assert!(!all.contains("main.rs:2"), "{all}");
    code(&mut a, KeyCode::Esc);
    assert!(a.overlay.is_none());
}
