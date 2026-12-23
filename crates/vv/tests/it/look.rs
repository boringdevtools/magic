//! The visual design: gutter, cursor line, tree, status line, tabs.

use cascivo_tui::{Theme, theme::ColorDepth};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::style::Modifier;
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

/// Cell of the first `needle` on screen (all symbols here are one cell wide).
fn find(b: &Buffer, needle: &str) -> (u16, u16) {
    (0..b.area.height)
        .find_map(|y| {
            let r = row(b, y);
            r.find(needle).map(|i| (r[..i].chars().count() as u16, y))
        })
        .unwrap_or_else(|| panic!("{needle}\n{}", all(b)))
}

fn all(b: &Buffer) -> String {
    (0..b.area.height)
        .map(|y| row(b, y))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn start_screen_is_a_centred_block() {
    let d = fixture();
    let mut a = open(&d, ".");
    a.recent = vec![a.root.join("src/main.rs")];
    let st = a.styles;
    let b = render(&mut a, 120, 30);
    let version = format!("vv {}", env!("CARGO_PKG_VERSION"));
    let (x, y) = find(&b, &version);
    // Editor area: columns 30..120, rows 0..29.
    let mid = x + version.len() as u16 / 2;
    assert!(mid.abs_diff(75) <= 2, "{mid}\n{}", all(&b));
    assert!((3..14).contains(&y), "{}", all(&b));
    assert_eq!(b[(x, y)].fg, st.muted.fg.unwrap());
    assert_eq!(b[find(&b, "\\_/")].fg, st.accent.fg.unwrap());
    let key = find(&b, "Space f");
    assert_eq!(b[key].fg, st.accent.fg.unwrap());
    // Two columns.
    assert_eq!(find(&b, "Space r").1, key.1, "{}", all(&b));
    let (x, y) = find(&b, "src/main.rs");
    let (x, y) = if x < 30 {
        find(&b, "1 src/")
    } else {
        (x - 2, y)
    };
    assert_eq!(b[(x, y)].fg, st.accent.fg.unwrap(), "{}", all(&b));
    assert_eq!(b[(x + 2, y)].fg, st.muted.fg.unwrap());

    // Tree open leaves 40 columns: nothing is cut.
    let s = all(&render(&mut a, 70, 20));
    for want in [
        "find file",
        "toggle tree",
        "run task",
        "quit",
        "src/main.rs",
    ] {
        assert!(s.contains(want), "{want}\n{s}");
    }
    let s = all(&render(&mut a, 50, 20));
    assert!(s.contains("toggle tree") && s.contains("run task"), "{s}");
}

#[test]
fn which_key_and_help_are_framed() {
    let d = fixture();
    let mut a = open(&d, "src/main.rs");
    let st = a.styles;
    keys(&mut a, " ");
    let b = render(&mut a, 80, 24);
    assert!(all(&b).contains("╭ Space "), "{}", all(&b));
    assert!(row(&b, 22).contains('╯'), "{}", all(&b));
    let (x, y) = find(&b, "find file");
    assert_eq!(b[(x - 2, y)].fg, st.accent.fg.unwrap());
    assert_eq!(b[(x, y)].fg, st.muted.fg.unwrap());

    keys(&mut a, "?");
    let b = render(&mut a, 80, 24);
    assert!(all(&b).contains("╭ Keys "), "{}", all(&b));
    assert!(row(&b, 1).contains("> "), "{}", all(&b));
    assert_eq!(b[find(&b, "Ctrl-s")].fg, st.accent.fg.unwrap());
    assert_eq!(b[find(&b, "save")].fg, st.muted.fg.unwrap());
    let head = find(&b, "General");
    assert!(b[head].modifier.contains(ratatui::style::Modifier::BOLD));
    // Wider screens get more columns.
    let narrow = all(&b);
    assert!(!narrow.contains("Pickers"), "{narrow}");
    let b = render(&mut a, 200, 40);
    assert_eq!(find(&b, "General").1, 2);
    let heads = row(&b, 2);
    assert!(heads.matches('│').count() == 2, "{heads}");
    let first: Vec<&str> = heads.split_whitespace().collect();
    assert!(first.len() > 3, "one column: {}", all(&b));
}

#[test]
fn help_filters_by_typing() {
    let d = fixture();
    let mut a = open(&d, ".");
    keys(&mut a, "?BLAME");
    let s = all(&render(&mut a, 80, 24));
    assert!(s.contains("> BLAME"), "{s}");
    assert!(s.contains("Space B") && s.contains("Leader"), "{s}");
    for gone in ["find file", "General", "Motion"] {
        assert!(!s.contains(gone), "{gone}\n{s}");
    }
    // j, k and q are text now.
    keys(&mut a, "qjk");
    let s = all(&render(&mut a, 80, 24));
    assert!(s.contains("> BLAMEqjk") && s.contains("no match"), "{s}");
    for _ in 0..3 {
        a.key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
    }
    assert!(all(&render(&mut a, 80, 24)).contains("Space B"));
    // Keys match too.
    keys(&mut a, "\x1bctrl-s");
    assert!(all(&render(&mut a, 80, 24)).contains("save"));
    // Esc clears, then closes.
    keys(&mut a, "\x1b");
    let s = all(&render(&mut a, 80, 24));
    assert!(s.contains("General"), "{s}");
    keys(&mut a, "\x1b");
    assert!(a.overlay.is_none());
}

#[test]
fn replace_rows_are_tinted_and_the_selection_is_full_width() {
    let d = fixture();
    let mut a = open(&d, ".");
    keys(&mut a, " Rtwo\nzwei\n");
    let t = std::time::Instant::now();
    while !all(&render(&mut a, 80, 12)).contains("1 hits") {
        a.tick();
        assert!(t.elapsed().as_secs() < 5);
    }
    let st = a.styles;
    let b = render(&mut a, 80, 12);
    assert!(all(&b).contains("╭ Replace "), "{}", all(&b));
    let (x, y) = find(&b, "[x] src/main.rs:2");
    assert_eq!(b[(x - 1, y)].symbol(), "▌");
    assert_eq!(b[(x - 1, y)].fg, st.bar.fg.unwrap());
    assert_eq!(b[(77, y)].bg, st.sel.bg.unwrap());
    let at = find(&b, "two -> zwei");
    assert_eq!(b[at].bg, st.del_bg.bg.unwrap());
    assert_eq!(b[(at.0 + 7, at.1)].bg, st.add_bg.bg.unwrap());
}

#[test]
fn output_marks_locations_status_and_selection() {
    let d = fixture();
    let mut a = open(&d, "src/main.rs");
    keys(&mut a, ":!echo at src/main.rs:2:1 end; echo two\n");
    let t = std::time::Instant::now();
    while {
        let s = all(&render(&mut a, 80, 20));
        !(s.contains("exit status: 0") && s.contains("\ntwo "))
    } {
        a.tick();
        assert!(t.elapsed().as_secs() < 5);
    }
    let st = a.styles;
    let b = render(&mut a, 80, 20);
    assert_eq!(b[find(&b, "exit status")].fg, st.ok.fg.unwrap());
    let y = (0..20)
        .find(|&y| row(&b, y).starts_with("at "))
        .unwrap_or_else(|| panic!("{}", all(&b)));
    let x = 3;
    assert_eq!(b[(x, y)].fg, st.accent.fg.unwrap(), "{}", all(&b));
    assert_ne!(b[(x + 16, y)].fg, st.accent.fg.unwrap());
    // The cursor follows the last line.
    assert_eq!(b[(79, y + 1)].bg, st.sel.bg.unwrap(), "{}", all(&b));
    assert_eq!(b[(79, y)].bg, st.surface.bg.unwrap());
}

#[test]
fn selected_tree_row_keeps_the_git_colour() {
    let Some(d) = super::git::repo(&[("a.txt", "one\n")]) else {
        return;
    };
    super::git::write(&d, "a.txt", "two\n");
    let mut a = super::git::open(&d, "a.txt");
    a.styles = styles(ColorDepth::TrueColor);
    a.focus = vv::app::Focus::Tree;
    a.tree_sel = 0;
    let b = render(&mut a, 80, 12);
    let (x, y) = find(&b, "a.txt");
    assert!(x < 30);
    assert_eq!(b[(x, y)].bg, a.styles.sel.bg.unwrap(), "{}", all(&b));
    assert_eq!(b[(x, y)].fg, a.styles.warn.fg.unwrap());
    assert_eq!(b[(27, y)].fg, a.styles.warn.fg.unwrap());
}

#[test]
fn messages_are_not_cut_by_a_long_path() {
    let d = tempfile::tempdir().unwrap();
    let dir = d
        .path()
        .join("a_rather_long_directory_name/and_another_one_below_it");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("x.rs"), "x\n").unwrap();
    let mut a = App::new(d.path()).unwrap();
    a.open_file(&dir.join("x.rs"));
    a.msg = "changed on disk, :w! overwrites".into();
    let s = row(&render(&mut a, 60, 12), 11);
    assert!(s.contains("changed on disk, :w! overwrites"), "{s}");
    assert!(s.contains("…") && s.contains("x.rs"), "{s}");
}

#[test]
fn plain_text_on_the_cursor_line_takes_the_theme_fg() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("a.rs"), "let two\n").unwrap();
    let mut a = App::new(&d.path().join("a.rs")).unwrap();
    a.styles = styles(ColorDepth::TrueColor);
    let st = a.styles;
    let b = render(&mut a, 80, 12);
    let (x, y) = find(&b, "two");
    assert_eq!(b[(x, y)].bg, st.cursor_line.bg.unwrap());
    assert_ne!(b[(x, y)].fg, ratatui::style::Color::Reset);
    // Token and gutter colours stay.
    let kw = st.tok(vv::hl::Tok::Keyword).fg.unwrap();
    assert_eq!(b[find(&b, "let")].fg, kw);
    assert_eq!(b[(x - 6, y)].fg, st.line_nr_cur.fg.unwrap());
}

#[test]
fn preview_does_not_highlight_very_long_lines() {
    let d = tempfile::tempdir().unwrap();
    let long = format!("fn long() {{}} // {}\nfn short() {{}}\n", "a".repeat(3000));
    fs::write(d.path().join("a.rs"), long).unwrap();
    let mut a = open(&d, ".");
    keys(&mut a, " f");
    let t = std::time::Instant::now();
    while !all(&render(&mut a, 140, 30)).contains("fn short") {
        a.tick();
        assert!(t.elapsed().as_secs() < 5);
    }
    let kw = a.styles.tok(vv::hl::Tok::Keyword).fg.unwrap();
    let b = render(&mut a, 140, 30);
    assert_eq!(b[find(&b, "fn short")].fg, kw);
    assert_ne!(b[find(&b, "fn long")].fg, kw);
}

#[test]
fn output_locations_are_read_from_the_whole_line_once() {
    let d = fixture();
    let mut a = open(&d, "src/main.rs");
    // 80 columns cut the line right after `src/main.rs:`.
    let pad = "-".repeat(67);
    keys(&mut a, &format!(":!echo {pad} src/main.rs:123; echo two\n"));
    let t = std::time::Instant::now();
    while {
        let s = all(&render(&mut a, 80, 20));
        !(s.contains("exit status: 0") && s.contains("\ntwo "))
    } {
        a.tick();
        assert!(t.elapsed().as_secs() < 5);
    }
    let accent = a.styles.accent.fg.unwrap();
    let b = render(&mut a, 80, 20);
    let at = find(&b, "src/main.rs:");
    assert_eq!(b[at].fg, accent, "{}", all(&b));
    // No filesystem lookup per frame.
    fs::remove_file(d.path().join("src/main.rs")).unwrap();
    let b = render(&mut a, 80, 20);
    assert_eq!(b[at].fg, accent, "{}", all(&b));
}

#[test]
fn start_screen_keeps_a_margin_beside_the_tree() {
    let d = fixture();
    let mut a = open(&d, ".");
    let b = render(&mut a, 70, 20);
    // Two columns would touch the separator: one column.
    assert_ne!(find(&b, "Space r").1, find(&b, "Space f").1, "{}", all(&b));
    assert!(find(&b, "Space f").0 >= 32, "{}", all(&b));
}

#[test]
fn visual_modes_have_the_block_and_light_the_cursor_end() {
    let d = fixture();
    let mut a = open(&d, "src/main.rs");
    let st = a.styles;
    for (k, label) in [("v", " VISUAL "), ("\x1bV", " VISUAL LINE ")] {
        keys(&mut a, k);
        let b = render(&mut a, 80, 12);
        assert!(row(&b, 11).starts_with(label), "{}", row(&b, 11));
        assert_eq!(b[(0, 11)].bg, st.mode_visual.bg.unwrap(), "{label}");
    }
    // Linewise: the editor caret is past the newline, the highlight stays on the line.
    keys(&mut a, "j");
    let b = render(&mut a, 80, 12);
    let line = st.cursor_line.bg.unwrap();
    assert_eq!(b[(70, 1)].bg, line);
    assert_ne!(b[(70, 2)].bg, line);
    assert_eq!(b[(32, 1)].fg, st.line_nr_cur.fg.unwrap());
    assert_eq!(b[(32, 2)].fg, st.line_nr.fg.unwrap());
    // Text starts after number, sign and blank; the selection shows on the lit row.
    assert_eq!(b[(35, 1)].bg, st.selection.bg.unwrap());
}

#[test]
fn matching_bracket_stands_out_on_the_cursor_line() {
    for depth in [ColorDepth::TrueColor, ColorDepth::None] {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("a.txt"), "(a)\n").unwrap();
        let mut a = open(&d, "a.txt");
        a.styles = styles(depth);
        let b = render(&mut a, 80, 12);
        let x = (30..80).find(|&x| b[(x, 0)].symbol() == ")").unwrap();
        let m = b[(x, 0)].modifier;
        assert!(m.contains(Modifier::BOLD | Modifier::UNDERLINED));
        if depth == ColorDepth::TrueColor {
            assert_ne!(b[(x, 0)].bg, b[(x - 1, 0)].bg);
        }
    }
}

#[test]
fn wrapped_rows_align_and_clicks_land_on_them() {
    let d = tempfile::tempdir().unwrap();
    let long: String = ('a'..='z').cycle().take(70).collect();
    fs::write(d.path().join("a.txt"), format!("{long}\nend\n")).unwrap();
    let mut a = open(&d, "a.txt");
    keys(&mut a, ":set wrap\n");
    let b = render(&mut a, 80, 12);
    // Editor at 30, gutter of 5: 45 cells of text.
    assert!(row(&b, 0).contains("  1  abc"), "{}", row(&b, 0));
    let next: String = row(&b, 1).chars().skip(30).collect();
    assert!(next.starts_with(&format!("     {}", &long[45..])), "{next}");
    a.mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 37,
        row: 1,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(a.current().unwrap().editor.cursor_chars(), (0, 47));
}

#[test]
fn visual_shows_empty_lines_and_the_newline() {
    let d = fixture();
    fs::write(d.path().join("src/e.txt"), "ab\n\ncd\n\n").unwrap();
    let mut a = open(&d, "src/e.txt");
    let sel = a.styles.selection.bg.unwrap();
    // Text starts at x = 35 (tree 30, gutter 5).
    let lit = |a: &mut App, x: u16, y: u16| render(a, 80, 12)[(x, y)].bg == sel;
    keys(&mut a, "Vj");
    assert!(lit(&mut a, 35, 0) && lit(&mut a, 37, 0) && !lit(&mut a, 38, 0));
    assert!(lit(&mut a, 35, 1), "empty line");
    assert!(!lit(&mut a, 35, 2));
    keys(&mut a, "\x1bggvj");
    assert!(lit(&mut a, 37, 0), "newline inside a charwise selection");
    keys(&mut a, "\x1bggv");
    assert!(!lit(&mut a, 37, 0), "newline not selected");
    keys(&mut a, "\x1bGV");
    let y = (0..12).rfind(|&y| lit(&mut a, 35, y));
    assert_eq!(y, Some(3), "last line, empty");
}

#[test]
fn visual_scrolls_only_when_the_cursor_leaves_the_view() {
    let d = fixture();
    // On an empty line a charwise selection ends at the start of the next line.
    fs::write(d.path().join("src/long.txt"), "\n".repeat(40)).unwrap();
    let mut a = open(&d, "src/long.txt");
    keys(&mut a, "v");
    // 12 rows, the last one is the status line.
    keys(&mut a, &"j".repeat(10));
    let b = render(&mut a, 80, 12);
    assert!(row(&b, 0).contains("  1 "), "{}", row(&b, 0));
    keys(&mut a, "j");
    let b = render(&mut a, 80, 12);
    assert!(row(&b, 0).contains("  2 "), "{}", row(&b, 0));
}
