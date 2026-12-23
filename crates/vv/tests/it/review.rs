//! Regression tests for review findings.
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::fs;
use vv::app::{App, Focus, Mode};

fn app(files: &[(&str, &str)], open: &str) -> (tempfile::TempDir, App) {
    let d = tempfile::tempdir().unwrap();
    for (n, t) in files {
        fs::write(d.path().join(n), t).unwrap();
    }
    let a = App::new(&d.path().join(open)).unwrap();
    (d, a)
}

fn code(a: &mut App, c: KeyCode) {
    a.key(KeyEvent::new(c, KeyModifiers::NONE));
}
fn ctrl(a: &mut App, c: char) {
    a.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
}
fn typ(a: &mut App, s: &str) {
    for c in s.chars() {
        code(a, KeyCode::Char(c));
    }
}
fn screen(a: &mut App) -> Vec<Vec<String>> {
    let mut t = Terminal::new(TestBackend::new(60, 8)).unwrap();
    t.draw(|f| a.draw(f)).unwrap();
    let b = t.backend().buffer().clone();
    (0..8)
        .map(|y| (0..60).map(|x| b[(x, y)].symbol().to_string()).collect())
        .collect()
}
fn text(a: &App) -> String {
    a.current().unwrap().editor.text()
}

#[test]
fn ctrl_h_is_backspace_in_insert_and_bar() {
    let (_d, mut a) = app(&[("a.txt", "abc\n")], "a.txt");
    typ(&mut a, "A");
    ctrl(&mut a, 'h');
    ctrl(&mut a, 'l');
    assert_eq!(a.focus, Focus::Editor);
    assert_eq!(text(&a), "ab\n");
    code(&mut a, KeyCode::Esc);
    typ(&mut a, ":x");
    ctrl(&mut a, 'h');
    assert_eq!(a.focus, Focus::Editor);
    ctrl(&mut a, 'h'); // empties and closes the bar
    assert_eq!(a.focus, Focus::Editor);
    ctrl(&mut a, 'h');
    assert_eq!(a.focus, Focus::Tree, "normal mode keeps the chord");
}

#[test]
fn leader_cleared_by_focus_change() {
    let (_d, mut a) = app(&[("a.txt", "abc\n")], "a.txt");
    ctrl(&mut a, 'h');
    typ(&mut a, " ");
    code(&mut a, KeyCode::Tab);
    typ(&mut a, "f");
    assert!(a.overlay.is_none());
    assert!(!a.leader);
}

#[cfg(unix)]
#[test]
fn save_keeps_mode() {
    use std::os::unix::fs::PermissionsExt;
    let (d, mut a) = app(&[("a.txt", "abc\n")], "a.txt");
    let p = d.path().join("a.txt");
    fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
    typ(&mut a, "ix");
    ctrl(&mut a, 's');
    assert_eq!(fs::read_to_string(&p).unwrap(), "xabc\n");
    assert_eq!(
        fs::metadata(&p).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let tmps = fs::read_dir(d.path())
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains(".vv")
        })
        .count();
    assert_eq!(tmps, 0);
}

#[cfg(unix)]
#[test]
fn open_dedupes_symlinks() {
    let (d, mut a) = app(&[("a.txt", "abc\n")], "a.txt");
    std::os::unix::fs::symlink(d.path().join("a.txt"), d.path().join("link.txt")).unwrap();
    a.open_file(&d.path().join("link.txt"));
    a.open_file(&d.path().join("./a.txt"));
    assert_eq!(a.bufs.len(), 1);
}

#[test]
fn rename_repicks_language() {
    let (_d, mut a) = app(&[("n.txt", "fn main() {}\n")], "n.txt");
    assert!(a.current().unwrap().hl.is_none());
    ctrl(&mut a, 'h');
    typ(&mut a, "r");
    for _ in 0..3 {
        code(&mut a, KeyCode::Backspace);
    }
    typ(&mut a, "rs");
    code(&mut a, KeyCode::Enter);
    assert!(a.current().unwrap().path.ends_with("n.rs"));
    assert!(a.current().unwrap().hl.is_some());
}

#[test]
fn buffer_change_resets_modes() {
    let (d, mut a) = app(&[("a.txt", "abc\n"), ("b.txt", "bee\n")], "a.txt");
    typ(&mut a, "i");
    assert_eq!(a.mode(), Mode::Insert);
    a.open_file(&d.path().join("b.txt"));
    assert_eq!(a.mode(), Mode::Normal);
    typ(&mut a, "i");
    a.open_file(&d.path().join("a.txt"));
    assert_eq!(a.mode(), Mode::Normal);
    assert!(!a.leader);
}

#[test]
fn quit_buffer_resets_mode() {
    let (d, mut a) = app(&[("a.txt", "abc\n"), ("b.txt", "bee\n")], "a.txt");
    a.open_file(&d.path().join("b.txt"));
    typ(&mut a, "V");
    assert_eq!(a.mode(), Mode::VisualLine);
    a.exec_command("q!");
    assert_eq!(a.bufs.len(), 1);
    assert_eq!(a.mode(), Mode::Normal);
}

#[test]
fn wide_chars_take_two_cells() {
    let (_d, mut a) = app(&[("a.txt", "世界x\n")], "a.txt");
    let s = screen(&mut a);
    let row = &s[0];
    let w = row.iter().position(|c| c == "世").unwrap();
    let x = w + row[w..].iter().position(|c| c == "x").unwrap();
    assert_eq!(x - w, 4, "two wide chars = 4 cells");
    // caret after the CJK text sits on the same cell as the `x`
    typ(&mut a, "ll");
    let mut t = Terminal::new(TestBackend::new(60, 8)).unwrap();
    t.draw(|f| a.draw(f)).unwrap();
    t.backend_mut().assert_cursor_position((x as u16, 0));
}

#[test]
fn non_regular_file_refused() {
    let (_d, mut a) = app(&[("a.txt", "abc\n")], "a.txt");
    a.open_file(std::path::Path::new("/dev/null"));
    assert_eq!(a.bufs.len(), 1);
    assert!(a.msg.contains("regular"), "{}", a.msg);
}

#[test]
fn paste_inserts_only_where_text_goes() {
    let (_d, mut a) = app(&[("a.txt", "abc\n")], "a.txt");
    a.paste("zz");
    assert_eq!(text(&a), "abc\n", "normal mode ignores paste");
    typ(&mut a, "i");
    a.paste("zz\r\nq");
    assert_eq!(text(&a), "zz\nqabc\n");
    code(&mut a, KeyCode::Esc);
    ctrl(&mut a, 'h');
    typ(&mut a, "a");
    a.paste("new.txt");
    code(&mut a, KeyCode::Enter);
    assert!(a.tree.rows().iter().any(|r| r.path.ends_with("new.txt")));
}
