use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use std::fs;
use std::time::{Duration, Instant};
use vv::app::{App, Focus, Overlay};

fn fixture() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    fs::write(
        d.path().join("a.rs"),
        "mod b;\n\nfn main() {\n    helper();\n    twice();\n}\n",
    )
    .unwrap();
    fs::write(
        d.path().join("b.rs"),
        "pub fn helper() {}\npub fn twice() {}\n",
    )
    .unwrap();
    fs::write(d.path().join("c.rs"), "struct S;\nfn twice() {}\n").unwrap();
    d
}

fn open(d: &tempfile::TempDir, files: &[&str]) -> App {
    let mut a = App::new(d.path()).unwrap();
    for f in files {
        a.open_file(&d.path().join(f));
    }
    if !files.is_empty() {
        a.key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL));
    }
    screen(&mut a);
    a
}

fn screen_w(a: &mut App, w: u16) -> String {
    let mut t = Terminal::new(TestBackend::new(w, 16)).unwrap();
    t.draw(|f| a.draw(f)).unwrap();
    let b = t.backend().buffer().clone();
    (0..16)
        .map(|y| {
            (0..w)
                .map(|x| b[(x, y)].symbol().to_string())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn screen(a: &mut App) -> String {
    screen_w(a, 80)
}

fn code(a: &mut App, c: KeyCode) {
    a.key(KeyEvent::new(c, KeyModifiers::NONE));
}
fn typ(a: &mut App, s: &str) {
    for c in s.chars() {
        code(a, KeyCode::Char(c));
    }
}
fn ctrl(a: &mut App, c: char) {
    a.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
}

fn wait(a: &mut App, what: &str, ok: impl Fn(&mut App) -> bool) {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(3) {
        a.tick();
        if ok(a) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("timeout: {what}\n{}", screen(a));
}

fn name(a: &App) -> String {
    let p = &a.current().unwrap().path;
    p.file_name().unwrap().to_string_lossy().into_owned()
}

fn line(a: &App) -> usize {
    a.current().unwrap().editor.cursor_chars().0
}

/// Put the cursor on the first `word` of the current buffer.
fn on(a: &mut App, word: &str) {
    let text = a.current().unwrap().editor.text();
    let (l, c) = text
        .lines()
        .enumerate()
        .find_map(|(l, s)| Some((l, s.find(word)?)))
        .unwrap();
    a.current_mut().unwrap().editor.set_cursor_chars(l, c);
}

#[test]
fn tab_line_only_with_two_buffers_and_click_switches() {
    let d = fixture();
    let mut a = open(&d, &["a.rs"]);
    assert!(screen(&mut a).starts_with(&format!(
        " {}/",
        a.root.file_name().unwrap().to_string_lossy()
    )));
    let first = screen(&mut a).lines().next().unwrap().to_string();
    assert!(first.contains("mod b;"), "{first}");
    a.open_file(&d.path().join("b.rs"));
    let s = screen(&mut a);
    let top = s.lines().next().unwrap();
    assert!(top.contains("a.rs") && top.contains("b.rs"), "{s}");
    let x = top[..top.find("a.rs").unwrap()].chars().count() as u16;
    a.mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: x,
        row: 0,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(name(&a), "a.rs");
}

#[test]
fn shift_h_l_cycle_buffers() {
    let d = fixture();
    let mut a = open(&d, &["a.rs", "b.rs", "c.rs"]);
    typ(&mut a, "L");
    assert_eq!(name(&a), "a.rs");
    typ(&mut a, "H");
    assert_eq!(name(&a), "c.rs");
    typ(&mut a, "H");
    assert_eq!(name(&a), "b.rs");
}

#[test]
fn space_x_guards_unsaved_and_last_goes_to_tree() {
    let d = fixture();
    let mut a = open(&d, &["a.rs", "b.rs"]);
    typ(&mut a, "x"); // dirty b.rs
    typ(&mut a, " x");
    assert_eq!(a.bufs.len(), 2);
    assert!(a.msg.contains("unsaved"), "{}", a.msg);
    typ(&mut a, "j x"); // another key in between disarms
    assert_eq!(a.bufs.len(), 2);
    typ(&mut a, " x");
    assert_eq!(a.bufs.len(), 1);
    assert_eq!(name(&a), "a.rs");
    typ(&mut a, " x");
    assert!(a.bufs.is_empty() && !a.quit);
    assert_eq!(a.focus, Focus::Tree);
}

#[test]
fn space_x_remembers_the_cursor() {
    let d = fixture();
    let state = tempfile::tempdir().unwrap();
    let mut a = App::new(d.path()).unwrap();
    a.enable_session(state.path().to_path_buf());
    a.open_file(&d.path().join("a.rs"));
    ctrl(&mut a, 'l');
    typ(&mut a, "jj x");
    a.open_file(&d.path().join("a.rs"));
    assert_eq!(line(&a), 2);
}

#[test]
fn preview_when_wide_bounded_for_big_and_binary() {
    let d = fixture();
    fs::write(d.path().join("bin"), b"zz\0zz").unwrap();
    fs::write(d.path().join("big"), "bigline\n".repeat(400_000)).unwrap();
    let mut a = open(&d, &[]);
    typ(&mut a, " f");
    typ(&mut a, "b.rs");
    wait(&mut a, "walk", |a| !screen(a).contains("indexing"));
    assert!(!screen(&mut a).contains("pub fn helper"));
    assert!(screen_w(&mut a, 120).contains("pub fn helper"));
    code(&mut a, KeyCode::Esc);
    for (q, want) in [("bin", "[binary file]"), ("big", "bigline")] {
        typ(&mut a, " f");
        typ(&mut a, q);
        wait(&mut a, q, |a| screen_w(a, 120).contains(want));
        code(&mut a, KeyCode::Esc);
    }
    // The hit line is shown with the lines around it.
    typ(&mut a, " /");
    typ(&mut a, "twice();");
    wait(&mut a, "grep", |a| screen_w(a, 120).contains("helper();"));
}

#[test]
fn space_f_lists_recent_first() {
    let d = fixture();
    let mut a = open(&d, &[]);
    a.recent = vec![a.root.join("c.rs"), "/elsewhere/x".into()];
    typ(&mut a, " f");
    wait(&mut a, "walk", |a| !screen(a).contains("indexing"));
    let s = screen(&mut a);
    assert!(s.contains("▌ c.rs"), "{s}");
    // Once in the tree, once in the list.
    assert_eq!(s.matches("c.rs").count(), 2, "{s}");
    code(&mut a, KeyCode::Enter);
    assert_eq!(name(&a), "c.rs");
}

#[test]
fn space_s_lists_buffer_symbols_including_unsaved() {
    let d = fixture();
    let mut a = open(&d, &["b.rs"]);
    typ(&mut a, "Ofn fresh() {}");
    code(&mut a, KeyCode::Esc);
    typ(&mut a, " s");
    let s = screen(&mut a);
    for want in ["fresh", "helper", "twice"] {
        assert!(s.contains(want), "{want}\n{s}");
    }
    typ(&mut a, "twi");
    code(&mut a, KeyCode::Enter);
    assert_eq!((name(&a).as_str(), line(&a)), ("b.rs", 2));
}

#[test]
fn space_shift_s_lists_project_symbols() {
    let d = fixture();
    let mut a = open(&d, &["a.rs"]);
    typ(&mut a, " S");
    typ(&mut a, "helper");
    wait(&mut a, "symbols", |a| screen(a).contains("b.rs:1"));
    code(&mut a, KeyCode::Enter);
    assert_eq!((name(&a).as_str(), line(&a)), ("b.rs", 0));
}

#[test]
fn gd_jumps_and_ctrl_o_tab_walk_the_jump_list() {
    let d = fixture();
    let mut a = open(&d, &["a.rs"]);
    on(&mut a, "helper");
    typ(&mut a, "gd");
    wait(&mut a, "gd", |a| name(a) == "b.rs");
    assert_eq!(line(&a), 0);
    ctrl(&mut a, 'o');
    assert_eq!((name(&a).as_str(), line(&a)), ("a.rs", 3));
    code(&mut a, KeyCode::Tab);
    assert_eq!(name(&a), "b.rs");
    assert_eq!(a.focus, Focus::Editor);
    // No forward history: Tab toggles focus again.
    code(&mut a, KeyCode::Tab);
    assert_eq!(a.focus, Focus::Tree);
}

#[test]
fn gg_and_g_record_jumps() {
    let d = fixture();
    let mut a = open(&d, &["a.rs"]);
    typ(&mut a, "jjG");
    assert_eq!(line(&a), 5);
    ctrl(&mut a, 'o');
    assert_eq!(line(&a), 2);
    ctrl(&mut a, 'i');
    assert_eq!(line(&a), 5);
    typ(&mut a, "gg");
    ctrl(&mut a, 'o');
    assert_eq!(line(&a), 5);
}

#[test]
fn gd_with_several_hits_opens_a_picker() {
    let d = fixture();
    let mut a = open(&d, &["a.rs"]);
    on(&mut a, "twice");
    typ(&mut a, "gd");
    wait(&mut a, "picker", |a| {
        matches!(a.overlay, Some(Overlay::Picker(_)))
    });
    let s = screen(&mut a);
    assert!(s.contains("b.rs:2") && s.contains("c.rs:2"), "{s}");
    code(&mut a, KeyCode::Enter);
    assert_eq!((name(&a).as_str(), line(&a)), ("b.rs", 1));
}

#[test]
fn gd_without_a_hit_says_so_and_moving_cancels_it() {
    let d = fixture();
    let mut a = open(&d, &["a.rs"]);
    on(&mut a, "main");
    typ(&mut a, "l");
    a.current_mut().unwrap().editor.set_cursor_chars(0, 0); // "mod"
    typ(&mut a, "gd");
    wait(&mut a, "none", |a| a.msg.contains("no definition"));
    on(&mut a, "helper");
    typ(&mut a, "gdj");
    std::thread::sleep(Duration::from_millis(200));
    a.tick();
    assert_eq!(name(&a), "a.rs");
}

#[test]
fn gr_greps_the_whole_word() {
    let d = fixture();
    fs::write(d.path().join("d.rs"), "// helpers helper_x\n").unwrap();
    let mut a = open(&d, &["a.rs"]);
    on(&mut a, "helper");
    typ(&mut a, "gr");
    wait(&mut a, "refs", |a| screen(a).contains("b.rs:1"));
    std::thread::sleep(Duration::from_millis(100));
    a.tick();
    let s = screen(&mut a);
    assert!(s.contains("a.rs:4") && !s.contains("d.rs:"), "{s}");
}

#[test]
fn gr_searches_unsaved_buffers_in_memory() {
    let d = fixture();
    let mut a = open(&d, &["b.rs", "a.rs"]);
    // Unsaved: a new use in a.rs, and b.rs no longer mentions it.
    typ(&mut a, "ggOfn x() { helper() }");
    code(&mut a, KeyCode::Esc);
    a.open_file(&d.path().join("b.rs"));
    typ(&mut a, "ggdd");
    a.open_file(&d.path().join("a.rs"));
    on(&mut a, "helper");
    typ(&mut a, "gr");
    wait(&mut a, "refs", |a| screen(a).contains("a.rs:5"));
    std::thread::sleep(Duration::from_millis(100));
    a.tick();
    let s = screen(&mut a);
    assert!(s.contains("a.rs:1: fn x()") && !s.contains("b.rs:"), "{s}");
}
