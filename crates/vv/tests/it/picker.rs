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

fn render(a: &mut App, w: u16, h: u16) -> ratatui::buffer::Buffer {
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    t.draw(|f| a.draw(f)).unwrap();
    t.backend().buffer().clone()
}

fn rows(b: &ratatui::buffer::Buffer) -> Vec<Vec<String>> {
    (0..b.area.height)
        .map(|y| {
            (0..b.area.width)
                .map(|x| b[(x, y)].symbol().to_string())
                .collect()
        })
        .collect()
}

fn find(b: &ratatui::buffer::Buffer, needle: &str) -> Option<(u16, u16)> {
    rows(b).iter().enumerate().find_map(|(y, r)| {
        let s = r.concat();
        let i = s.find(needle)?;
        Some((s[..i].chars().count() as u16, y as u16))
    })
}

fn wait_walk(a: &mut App, needle: &str) {
    let t = Instant::now();
    loop {
        a.tick();
        let b = render(a, 120, 20);
        if find(&b, needle).is_some() && find(&b, "indexing").is_none() {
            return;
        }
        assert!(
            t.elapsed() < Duration::from_secs(2),
            "never showed {needle}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The popup's left, top, right and bottom border cells.
fn frame(b: &ratatui::buffer::Buffer) -> (u16, u16, u16, u16) {
    let (l, t) = find(b, "╭").expect("top left");
    let (r, bot) = find(b, "╯").expect("bottom right");
    (l, t, r, bot)
}

#[test]
fn picker_is_a_frame_that_covers_the_code() {
    let d = fixture();
    let behind = format!("{}\n{}\n", "Z".repeat(200), "世".repeat(100)).repeat(20);
    fs::write(d.path().join("z.txt"), behind).unwrap();
    let mut a = app(&d);
    a.open_file(&d.path().join("z.txt"));
    a.key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL));
    typ(&mut a, " f");
    wait_walk(&mut a, "README.md");
    for (w, h) in [(70, 20), (71, 20), (120, 30)] {
        let b = render(&mut a, w, h);
        let (l, t, r, bot) = frame(&b);
        let g = rows(&b);
        for y in t..=bot {
            let inner = g[y as usize][l as usize..=r as usize].concat();
            assert!(!inner.contains('Z') && !inner.contains('世'), "{inner}");
            // A wide character behind may not run into the border.
            assert_ne!(g[y as usize][l as usize - 1], "世");
        }
        for y in t + 1..bot {
            for x in [l + 1, r - 1] {
                let c = g[y as usize][x as usize].as_str();
                assert!(c == " " || c == "─", "padding {c}");
            }
        }
        let top = g[t as usize].concat();
        assert!(top.contains("Find file"), "{top}");
        let bottom = g[bot as usize].concat();
        assert!(bottom.contains("Esc close"), "{bottom}");
        let prompt = g[t as usize + 1].concat();
        assert!(prompt.contains("> ") && prompt.contains("3/3"), "{prompt}");
        assert!(g[t as usize + 2].concat().contains("───"));
    }
    for (w, h) in [(8, 4), (4, 3), (12, 5), (30, 8)] {
        render(&mut a, w, h);
    }
}

#[test]
fn picker_selected_row_and_matched_chars() {
    let d = fixture();
    let mut a = app(&d);
    typ(&mut a, " f");
    wait_walk(&mut a, "README.md");
    typ(&mut a, "mrs");
    let b = render(&mut a, 70, 20);
    let (l, _, r, _) = frame(&b);
    // The tree has its own bar in column 0: look inside the frame.
    let bx = l + 2;
    let y = (0..b.area.height)
        .find(|&y| b[(bx, y)].symbol() == "▌")
        .expect("bar");
    let bg = b[(bx, y)].style().bg;
    let mods = b[(bx, y)].modifier;
    for x in bx..r - 1 {
        assert_eq!(b[(x, y)].style().bg, bg, "{x}");
        assert_eq!(
            b[(x, y)]
                .modifier
                .contains(ratatui::style::Modifier::REVERSED),
            mods.contains(ratatui::style::Modifier::REVERSED)
        );
    }
    let (x, _) = find(&b, "main.rs").unwrap();
    // `m` matches, `a` does not.
    assert_ne!(b[(x, y)].style(), b[(x + 1, y)].style());
}

#[test]
fn picker_preview_is_highlighted_and_separated() {
    let d = fixture();
    fs::write(
        d.path().join("src/main.rs"),
        "fn main() {\n\tlet needle = \"世界\";\n}\n",
    )
    .unwrap();
    let mut a = app(&d);
    typ(&mut a, " /");
    typ(&mut a, "needle");
    wait_walk(&mut a, "main.rs:2");
    let b = render(&mut a, 120, 20);
    let (x, y) = find(&b, "    let needle = \"").expect("tab expanded");
    let (_, ky) = find(&b, "2     let").unwrap();
    assert_eq!(y, ky);
    // Keyword and plain identifier differ, also on the hit line.
    assert_ne!(b[(x + 4, y)].style(), b[(x + 8, y)].style());
    assert_eq!(b[(x, y)].style().bg, b[(x + 40, y)].style().bg);
    assert_eq!(b[(x - 7, y)].symbol(), "│");
    let (_, _, r, _) = frame(&b);
    assert_eq!(b[(r, y)].symbol(), "│", "wide chars keep the frame");
}
