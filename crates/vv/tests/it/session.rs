use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use std::cell::Cell;
use std::fs;
use std::path::Path;
use std::rc::Rc;
use vv::app::{App, Focus, Mode, Overlay};

fn draw(a: &mut App) -> String {
    draw_h(a, 12)
}

fn draw_h(a: &mut App, h: u16) -> String {
    let mut t = Terminal::new(TestBackend::new(80, h)).unwrap();
    t.draw(|f| a.draw(f)).unwrap();
    let buf = t.backend().buffer().clone();
    (0..h)
        .map(|y| {
            (0..80)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn keys(a: &mut App, s: &str) {
    for c in s.chars() {
        let code = match c {
            '\x1b' => KeyCode::Esc,
            '\n' => KeyCode::Enter,
            c => KeyCode::Char(c),
        };
        a.key(KeyEvent::new(code, KeyModifiers::NONE));
        draw(a);
    }
}

fn ctrl(a: &mut App, c: char) {
    a.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
}

fn cur(a: &App) -> (usize, usize) {
    a.current().unwrap().editor.cursor_chars()
}

fn text(a: &App) -> String {
    a.current().unwrap().editor.text()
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

fn click(a: &mut App, x: u16, y: u16) {
    mouse(a, MouseEventKind::Down(MouseButton::Left), x, y);
}

fn session_app(root: &Path, state: &Path) -> App {
    let mut a = App::new(root).unwrap();
    a.enable_session(state.to_path_buf());
    draw(&mut a);
    a
}

#[test]
fn session_restores_cursor_and_recent_files() {
    let d = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let dir = state.path().join("magic/vv");
    fs::write(d.path().join("a.txt"), "one\ntwo\nthree\n").unwrap();
    fs::write(d.path().join("b.txt"), "bee\nbee\n").unwrap();

    let mut a = session_app(&d.path().join("a.txt"), &dir);
    keys(&mut a, "jll");
    keys(&mut a, ":e b.txt\n");
    keys(&mut a, "j");
    ctrl(&mut a, 'q');
    assert!(a.quit);

    let file = dir.join("session");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "no temp files left");

    let mut a = session_app(d.path(), &dir);
    assert_eq!(a.recent, [a.root.join("b.txt"), a.root.join("a.txt")]);
    assert!(draw_h(&mut a, 24).contains("1 b.txt"));
    keys(&mut a, "2");
    assert_eq!(cur(&a), (1, 2));
    assert_eq!(a.focus, Focus::Editor);

    // A file argument restores too.
    let a = session_app(&d.path().join("b.txt"), &dir);
    assert_eq!(cur(&a), (1, 0));
}

#[test]
fn session_stores_on_save_and_close() {
    let d = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    fs::write(d.path().join("a.txt"), "one\ntwo\n").unwrap();
    fs::write(d.path().join("b.txt"), "bee\n").unwrap();
    let mut a = session_app(&d.path().join("a.txt"), state.path());
    keys(&mut a, "j:w\n");
    let read = || fs::read_to_string(state.path().join("session")).unwrap();
    assert!(read().starts_with("1\t0\t"), "{}", read());
    keys(&mut a, ":e b.txt\n:q\n");
    assert!(!a.quit);
    assert!(read().contains("b.txt"), "{}", read());
}

#[test]
fn session_is_off_until_enabled_and_capped() {
    let d = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    for i in 0..30 {
        fs::write(d.path().join(format!("f{i}")), "x\n").unwrap();
    }
    let old: String = (0..200)
        .map(|i| format!("0\t0\t{}\n", d.path().join(format!("f{i}")).display()))
        .collect();
    fs::write(state.path().join("session"), &old).unwrap();

    let mut a = App::new(&d.path().join("f0")).unwrap();
    ctrl(&mut a, 's');
    ctrl(&mut a, 'q');
    assert!(a.recent.is_empty());
    assert_eq!(
        fs::read_to_string(state.path().join("session")).unwrap(),
        old
    );

    let mut a = session_app(d.path(), state.path());
    assert_eq!(a.recent.len(), 20);
    ctrl(&mut a, 'q');
    let n = fs::read_to_string(state.path().join("session"))
        .unwrap()
        .lines()
        .count();
    assert_eq!(n, 100);
}

struct Disk {
    dir: tempfile::TempDir,
    time: Rc<Cell<u64>>,
    a: App,
}

fn disk(body: &str) -> Disk {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.txt"), body).unwrap();
    let time = Rc::new(Cell::new(0));
    let t = time.clone();
    let mut a = App::with_clock(&dir.path().join("a.txt"), Box::new(move || t.get())).unwrap();
    draw(&mut a);
    Disk { dir, time, a }
}

impl Disk {
    fn write(&self, s: &str) {
        fs::write(self.dir.path().join("a.txt"), s).unwrap();
    }
    fn read(&self) -> String {
        fs::read_to_string(self.dir.path().join("a.txt")).unwrap()
    }
    fn later(&mut self) -> bool {
        self.time.set(self.time.get() + 1100);
        self.a.tick()
    }
}

#[test]
fn a_changed_file_reloads_when_clean() {
    let mut d = disk("one\ntwo\n");
    keys(&mut d.a, "jl");
    assert!(!d.later());
    d.write("ONE\nTWO\nthree\n");
    assert!(d.later());
    assert_eq!(text(&d.a), "ONE\nTWO\nthree\n");
    assert_eq!(cur(&d.a), (1, 1));
    assert!(!d.a.current().unwrap().dirty());
}

#[test]
fn a_changed_file_warns_once_when_dirty_and_is_not_overwritten() {
    let mut d = disk("one\n");
    keys(&mut d.a, "x");
    d.write("external\n");
    assert!(d.later());
    assert!(d.a.msg.contains("changed on disk"), "{}", d.a.msg);
    d.a.msg.clear();
    assert!(!d.later());
    assert!(d.a.msg.is_empty());
    assert_eq!(text(&d.a), "ne\n");

    for cmd in [":w\n", ":wq\n", ":x\n"] {
        keys(&mut d.a, cmd);
        assert!(d.a.msg.contains(":w!"), "{cmd}: {}", d.a.msg);
        assert!(!d.a.quit);
        assert_eq!(d.read(), "external\n");
    }
    ctrl(&mut d.a, 's');
    assert_eq!(d.read(), "external\n");
    keys(&mut d.a, ":w!\n");
    assert_eq!(d.read(), "ne\n");
    assert!(!d.a.current().unwrap().dirty());
    keys(&mut d.a, "x:w\n");
    assert_eq!(d.read(), "e\n");
}

#[test]
fn a_deleted_file_is_recreated_only_by_force() {
    let mut d = disk("one\n");
    fs::remove_file(d.dir.path().join("a.txt")).unwrap();
    assert!(d.later());
    assert!(d.a.msg.contains("deleted on disk"), "{}", d.a.msg);
    keys(&mut d.a, ":w\n");
    assert!(!d.dir.path().join("a.txt").exists());
    keys(&mut d.a, ":wq!\n");
    assert_eq!(d.read(), "one\n");
    assert!(d.a.quit);
}

fn mouse_app(body: &str) -> (tempfile::TempDir, App) {
    let d = tempfile::tempdir().unwrap();
    fs::create_dir(d.path().join("sub")).unwrap();
    fs::write(d.path().join("sub/in.txt"), "in\n").unwrap();
    fs::write(d.path().join("a.txt"), body).unwrap();
    let mut a = App::new(&d.path().join("a.txt")).unwrap();
    draw(&mut a);
    (d, a)
}

// 80 columns: tree 0..30, gutter 30..35, text from 35.
#[test]
fn click_places_the_cursor() {
    let (_d, mut a) = mouse_app("hello\n\tx日本y\nab\n");
    a.focus = Focus::Tree;
    click(&mut a, 37, 0);
    assert_eq!((a.focus, cur(&a)), (Focus::Editor, (0, 2)));
    click(&mut a, 35 + 4, 1);
    assert_eq!(cur(&a), (1, 1), "after a tab");
    click(&mut a, 35 + 8, 1);
    assert_eq!(cur(&a), (1, 3), "after a wide grapheme");
    click(&mut a, 70, 2);
    assert_eq!(cur(&a), (2, 1), "normal mode stays on the last char");
    click(&mut a, 31, 1);
    assert_eq!(cur(&a), (1, 0), "gutter");
    click(&mut a, 40, 8);
    assert_eq!(cur(&a).0, 2, "below the text");
    keys(&mut a, "i");
    click(&mut a, 70, 0);
    assert_eq!((a.mode(), cur(&a)), (Mode::Insert, (0, 5)));
}

#[test]
fn click_follows_horizontal_scroll() {
    let (_d, mut a) = mouse_app(&format!("{}\n", "0123456789".repeat(10)));
    keys(&mut a, ":set nowrap\n");
    keys(&mut a, "$");
    let scrolled = a.current().unwrap().hscroll;
    assert!(scrolled > 0);
    click(&mut a, 35 + 2, 0);
    assert_eq!(cur(&a), (0, scrolled + 2));
}

#[test]
fn click_selects_tree_rows_and_wheel_scrolls() {
    let body: String = (0..50).map(|i| format!("l{i}\n")).collect();
    let (_d, mut a) = mouse_app(&body);
    // Row 0 is the root name, then sub/, a.txt.
    click(&mut a, 3, 1);
    assert_eq!((a.focus, a.tree_sel), (Focus::Tree, 0));
    assert!(draw(&mut a).contains("in.txt"), "directory opened");
    click(&mut a, 3, 2);
    assert_eq!(a.current().unwrap().path, a.root.join("sub/in.txt"));
    assert_eq!(a.focus, Focus::Editor);
    click(&mut a, 3, 1);
    assert!(!draw(&mut a).contains("│   in.txt"), "directory closed");

    click(&mut a, 3, 2);
    assert_eq!(a.current().unwrap().path, a.root.join("a.txt"));
    mouse(&mut a, MouseEventKind::ScrollDown, 50, 3);
    assert!(draw(&mut a).contains(" 4  l3"));
    assert!(!draw(&mut a).contains(" 1  l0"));
    mouse(&mut a, MouseEventKind::ScrollUp, 50, 3);
    assert!(draw(&mut a).contains(" 1  l0"));

    for i in 0..30 {
        fs::write(a.root.join(format!("z{i:02}")), "").unwrap();
    }
    a.tree.refresh();
    draw(&mut a);
    mouse(&mut a, MouseEventKind::ScrollDown, 3, 3);
    assert!(!draw(&mut a).contains("sub"));
    mouse(&mut a, MouseEventKind::ScrollUp, 3, 3);
    assert!(draw(&mut a).contains("sub"));
}

#[test]
fn mouse_is_ignored_under_a_prompt_and_scrolls_help() {
    let (_d, mut a) = mouse_app("hello\n");
    a.focus = Focus::Tree;
    keys(&mut a, "a");
    click(&mut a, 36, 0);
    assert!(matches!(a.overlay, Some(Overlay::Prompt(_))));
    assert_eq!((a.focus, cur(&a)), (Focus::Tree, (0, 0)));
    keys(&mut a, "\x1b?");
    let top = draw(&mut a);
    mouse(&mut a, MouseEventKind::ScrollDown, 10, 3);
    assert_ne!(draw(&mut a), top);
}
