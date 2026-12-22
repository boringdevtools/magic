//! The visual design: gutter, cursor line, tree, status line, tabs.

use cascivo_tui::{Theme, theme::ColorDepth};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::fs;
use vv::app::{App, Styles};

fn styles(depth: ColorDepth) -> Styles {
    Styles::from_theme(&Theme::default().quantize(depth))
}

fn fixture() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    fs::create_dir_all(d.path().join("src/deep")).unwrap();
    fs::write(d.path().join("src/deep/x.rs"), "x\n").unwrap();
    fs::write(d.path().join("src/main.rs"), "one\ntwo\nthree\nfour\n").unwrap();
    d
}

fn open(d: &tempfile::TempDir, p: &str) -> App {
    let mut a = App::new(&d.path().join(p)).unwrap();
    a.styles = styles(ColorDepth::TrueColor);
    render(&mut a, 80, 12);
    a
}

fn render(a: &mut App, w: u16, h: u16) -> Buffer {
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    t.draw(|f| a.draw(f)).unwrap();
    t.backend().buffer().clone()
}

fn row(b: &Buffer, y: u16) -> String {
    (0..b.area.width).map(|x| b[(x, y)].symbol()).collect()
}

fn keys(a: &mut App, s: &str) {
    for c in s.chars() {
        let code = match c {
            '\x1b' => KeyCode::Esc,
            '\n' => KeyCode::Enter,
            c => KeyCode::Char(c),
        };
        a.key(KeyEvent::new(code, KeyModifiers::NONE));
        render(a, 80, 12);
    }
}

#[test]
fn gutter_has_a_gap_and_the_cursor_line_is_lit() {
    let d = fixture();
    let mut a = open(&d, "src/main.rs");
    keys(&mut a, "j");
    let st = a.styles;
    let b = render(&mut a, 80, 12);
    assert!(row(&b, 1).contains("  2  two"), "{}", row(&b, 1));
    // Tree is 30 wide: the whole editor row from 30 to the edge.
    for x in 30..80 {
        assert_eq!(b[(x, 1)].bg, st.cursor_line.bg.unwrap(), "{x}");
        assert_ne!(b[(x, 0)].bg, st.cursor_line.bg.unwrap(), "{x}");
    }
    assert_eq!(b[(32, 1)].fg, st.line_nr_cur.fg.unwrap());
    assert_eq!(b[(32, 0)].fg, st.line_nr.fg.unwrap());
}

#[test]
fn tree_selection_is_a_bar_and_nesting_has_guides() {
    let d = fixture();
    let mut a = open(&d, ".");
    a.open_file(&d.path().join("src/deep/x.rs"));
    a.focus = vv::app::Focus::Editor;
    let st = a.styles;
    let b = render(&mut a, 80, 12);
    // root, src/, deep/, x.rs (selected, editor focused), main.rs
    assert!(row(&b, 2).starts_with(" │ ▾ deep"), "{}", row(&b, 2));
    assert!(row(&b, 3).starts_with("▌│ │   x.rs"), "{}", row(&b, 3));
    assert_eq!(b[(0, 3)].fg, st.bar.fg.unwrap());
    assert_eq!(b[(20, 3)].bg, st.sel_dim.bg.unwrap());
    assert_eq!(b[(29, 3)].fg, st.sep.fg.unwrap());
    assert_eq!(b[(3, 1)].fg, st.dir.fg.unwrap());
}

#[test]
fn status_line_is_the_last_row_until_a_bar_is_needed() {
    let d = fixture();
    let mut a = open(&d, ".");
    a.open_file(&d.path().join("src/main.rs"));
    a.focus = vv::app::Focus::Editor;
    let st = a.styles;
    let b = render(&mut a, 80, 12);
    let s = row(&b, 11);
    assert!(s.starts_with(" NORMAL  src/main.rs"), "{s}");
    assert!(s.ends_with("Rust  1:1  25% "), "{s}");
    assert_eq!(b[(1, 11)].bg, st.mode_normal.bg.unwrap());
    assert_eq!(b[(10, 11)].fg, st.muted.fg.unwrap());
    assert_eq!(b[(79, 11)].bg, st.status.bg.unwrap());

    keys(&mut a, ":");
    let b = render(&mut a, 80, 12);
    assert!(row(&b, 10).starts_with(" NORMAL "), "{}", row(&b, 10));
    assert!(row(&b, 11).starts_with(':'), "{}", row(&b, 11));

    keys(&mut a, "\x1bix");
    let b = render(&mut a, 80, 12);
    let s = row(&b, 11);
    assert!(s.starts_with(" INSERT  src/main.rs ●"), "{s}");
    assert!(!s.contains("[+]"), "{s}");

    // Narrow: the path stays, the extras go.
    let b = render(&mut a, 26, 12);
    let s = row(&b, 11);
    assert!(s.contains("src/main.rs ●"), "{s}");
    assert!(!s.contains("Rust") && !s.contains('%'), "{s}");
    for w in [4, 9, 15, 40, 70] {
        render(&mut a, w, 12);
    }
}

#[test]
fn active_tab_has_a_bar_and_the_line_is_filled() {
    let d = fixture();
    let mut a = open(&d, "src/main.rs");
    a.open_file(&d.path().join("src/deep/x.rs"));
    keys(&mut a, "ix\x1b");
    let st = a.styles;
    let b = render(&mut a, 80, 12);
    let top = row(&b, 0);
    assert!(top.contains(" main.rs ▎x.rs ● "), "{top}");
    let x = 30 + " main.rs ".len() as u16;
    assert_eq!(b[(x, 0)].fg, st.bar.fg.unwrap());
    assert_eq!(b[(32, 0)].bg, st.surface.bg.unwrap());
    assert_eq!(b[(79, 0)].bg, st.surface.bg.unwrap());
    assert_ne!(b[(x + 1, 0)].bg, st.surface.bg.unwrap());
}

#[test]
fn no_color_gutter_signs_stay_distinct() {
    let Some(d) = super::git::repo(&[("a.txt", "one\ntwo\nthree\nfour\nfive\nsix\n")]) else {
        return;
    };
    super::git::write(&d, "a.txt", "one\nTWO\nthree\nfive\nsix\nseven\n");
    let mut a = super::git::open(&d, "a.txt");
    a.styles = styles(ColorDepth::None);
    let plain: Vec<String> = (0..6).map(|y| row(&render(&mut a, 80, 12), y)).collect();
    a.styles = styles(ColorDepth::TrueColor);
    let b = render(&mut a, 80, 12);
    for (y, c, mark) in [(1, "~", "▎"), (3, "_", "▁"), (5, "+", "▎")] {
        assert!(plain[y].contains(&format!("{c} ")), "{}", plain[y]);
        assert!(row(&b, y as u16).contains(mark), "{}", row(&b, y as u16));
    }
    assert_eq!(b[(33, 5)].fg, a.styles.ok.fg.unwrap());
    // Changed files: the name takes the state colour.
    let y = (0..10)
        .find(|&y| row(&b, y).contains("a.txt"))
        .expect("tree row");
    a.focus = vv::app::Focus::Tree;
    a.tree_sel = 99;
    fs::write(d.path().join("b.txt"), "").unwrap();
    a.tree.refresh();
    let b = render(&mut a, 80, 12);
    assert_eq!(b[(3, y)].fg, a.styles.warn.fg.unwrap());
}
