use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::fs;
use vv::app::{App, Focus};

fn app(d: &tempfile::TempDir, path: &str) -> App {
    let mut a = App::new(&d.path().join(path)).unwrap();
    a.draw(&mut Terminal::new(TestBackend::new(80, 12)).unwrap().get_frame());
    a
}

fn fixture() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    fs::create_dir(d.path().join("src")).unwrap();
    fs::write(d.path().join("src/main.rs"), "fn main() {}\n").unwrap();
    fs::write(d.path().join("README.md"), "hello\n").unwrap();
    d
}

fn key(a: &mut App, c: char) {
    a.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
}
fn code(a: &mut App, c: KeyCode) {
    a.key(KeyEvent::new(c, KeyModifiers::NONE));
}
fn typ(a: &mut App, s: &str) {
    for c in s.chars() {
        key(a, c);
    }
}
/// Select the tree row whose path ends with `name`.
fn select(a: &mut App, name: &str) {
    let i = a
        .tree
        .rows()
        .iter()
        .position(|r| r.path.ends_with(name))
        .unwrap();
    a.tree_sel = i;
}

#[test]
fn create_file_opens_it() {
    let d = fixture();
    let mut a = app(&d, ".");
    select(&mut a, "README.md");
    key(&mut a, 'a');
    typ(&mut a, "new.txt");
    code(&mut a, KeyCode::Enter);
    assert!(d.path().join("new.txt").is_file());
    assert_eq!(a.focus, Focus::Editor);
    assert!(a.current().unwrap().path.ends_with("new.txt"));
    assert!(a.overlay.is_none());
}

#[test]
fn create_nested_dir_in_selected_dir() {
    let d = fixture();
    let mut a = app(&d, ".");
    select(&mut a, "src");
    key(&mut a, 'a');
    typ(&mut a, "x/y/");
    code(&mut a, KeyCode::Enter);
    assert!(d.path().join("src/x/y").is_dir());
    assert_eq!(a.focus, Focus::Tree);
    let rows = a.tree.rows();
    assert!(
        rows[a.tree_sel].path.ends_with("src/x/y"),
        "{:?}",
        rows[a.tree_sel]
    );
}

#[test]
fn rename_updates_open_buffer() {
    let d = fixture();
    let mut a = app(&d, ".");
    a.open_file(&d.path().canonicalize().unwrap().join("src/main.rs"));
    select(&mut a, "main.rs");
    key(&mut a, 'r');
    for _ in 0..7 {
        code(&mut a, KeyCode::Backspace);
    }
    typ(&mut a, "lib.rs");
    code(&mut a, KeyCode::Enter);
    assert!(d.path().join("src/lib.rs").is_file());
    assert!(!d.path().join("src/main.rs").exists());
    assert!(a.current().unwrap().path.ends_with("src/lib.rs"));
}

#[test]
fn rename_dir_updates_buffers_below() {
    let d = fixture();
    let mut a = app(&d, ".");
    a.open_file(&d.path().canonicalize().unwrap().join("src/main.rs"));
    select(&mut a, "src");
    key(&mut a, 'r');
    typ(&mut a, "2");
    code(&mut a, KeyCode::Enter);
    assert!(a.current().unwrap().path.ends_with("src2/main.rs"));
}

#[test]
fn delete_with_y_and_n() {
    let d = fixture();
    let mut a = app(&d, ".");
    select(&mut a, "README.md");
    key(&mut a, 'd');
    key(&mut a, 'n');
    assert!(d.path().join("README.md").exists());
    key(&mut a, 'd');
    key(&mut a, 'y');
    assert!(!d.path().join("README.md").exists());
    assert!(a.overlay.is_none());
}

#[test]
fn delete_closes_clean_buffer() {
    let d = fixture();
    let mut a = app(&d, ".");
    a.open_file(&d.path().canonicalize().unwrap().join("src/main.rs"));
    select(&mut a, "src");
    key(&mut a, 'd');
    key(&mut a, 'y');
    assert!(!d.path().join("src").exists());
    assert!(a.bufs.is_empty());
}

#[test]
fn delete_refused_when_buffer_dirty() {
    let d = fixture();
    let mut a = app(&d, ".");
    a.open_file(&d.path().canonicalize().unwrap().join("src/main.rs"));
    code(&mut a, KeyCode::Tab);
    key(&mut a, 'i');
    key(&mut a, 'x');
    code(&mut a, KeyCode::Esc);
    code(&mut a, KeyCode::Tab);
    assert!(a.current().unwrap().dirty());
    select(&mut a, "main.rs");
    key(&mut a, 'd');
    key(&mut a, 'y');
    assert!(d.path().join("src/main.rs").exists());
    assert!(a.msg.contains("unsaved"), "{}", a.msg);
    assert_eq!(a.bufs.len(), 1);
}

#[test]
fn copy_file() {
    let d = fixture();
    let mut a = app(&d, ".");
    select(&mut a, "README.md");
    key(&mut a, 'c');
    for _ in 0..9 {
        code(&mut a, KeyCode::Backspace);
    }
    typ(&mut a, "COPY.md");
    code(&mut a, KeyCode::Enter);
    assert_eq!(
        fs::read_to_string(d.path().join("COPY.md")).unwrap(),
        "hello\n"
    );
    assert!(d.path().join("README.md").exists());
}

#[test]
fn existing_target_shows_error() {
    let d = fixture();
    let mut a = app(&d, ".");
    select(&mut a, "README.md");
    key(&mut a, 'a');
    typ(&mut a, "README.md");
    code(&mut a, KeyCode::Enter);
    assert!(a.msg.contains("already exists"), "{}", a.msg);
    assert!(a.overlay.is_none());
}

#[test]
fn esc_cancels() {
    let d = fixture();
    let mut a = app(&d, ".");
    key(&mut a, 'a');
    typ(&mut a, "zzz");
    code(&mut a, KeyCode::Esc);
    assert!(a.overlay.is_none());
    assert!(!d.path().join("zzz").exists());
}
