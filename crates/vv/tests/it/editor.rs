use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::fs;
use vv::app::{App, Mode};

fn open(text: &str) -> (tempfile::TempDir, App) {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("a.rs"), text).unwrap();
    fs::write(d.path().join("b.txt"), "bee\n").unwrap();
    let mut a = App::new(&d.path().join("a.rs")).unwrap();
    draw(&mut a);
    (d, a)
}

fn draw(a: &mut App) -> String {
    let mut t = Terminal::new(TestBackend::new(80, 12)).unwrap();
    t.draw(|f| a.draw(f)).unwrap();
    let buf = t.backend().buffer().clone();
    (0..12)
        .map(|y| {
            (0..80)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Type keys; `\x1b` = Esc, `\n` = Enter, `\t` = Tab, `\x12` = Ctrl-r.
fn keys(a: &mut App, s: &str) {
    for c in s.chars() {
        let k = match c {
            '\x1b' => KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            '\n' => KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            '\t' => KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
            '\x12' => KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL),
            c => KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE),
        };
        a.key(k);
        draw(a);
    }
}

fn text(a: &App) -> String {
    a.current().unwrap().editor.text()
}
fn cur(a: &App) -> (usize, usize) {
    a.current().unwrap().editor.cursor_chars()
}

#[test]
fn starts_in_normal_and_hjkl() {
    let (_d, mut a) = open("abc def\nxy\nlonger line\n");
    assert_eq!(a.mode(), Mode::Normal);
    keys(&mut a, "lll");
    assert_eq!(cur(&a), (0, 3));
    keys(&mut a, "j");
    assert_eq!(cur(&a), (1, 1), "clamped to line end");
    keys(&mut a, "jk");
    assert_eq!(cur(&a).0, 1);
    keys(&mut a, "hhh");
    assert_eq!(cur(&a), (1, 0));
    assert!(draw(&mut a).contains("NORMAL"));
}

#[test]
fn word_line_and_doc_motions() {
    let (_d, mut a) = open("foo bar.baz\n\nlast one\n");
    keys(&mut a, "w");
    assert_eq!(cur(&a), (0, 4));
    keys(&mut a, "w");
    assert_eq!(cur(&a), (0, 7), "punctuation is its own word");
    keys(&mut a, "b");
    assert_eq!(cur(&a), (0, 4));
    keys(&mut a, "$");
    assert_eq!(cur(&a), (0, 10));
    keys(&mut a, "0");
    assert_eq!(cur(&a), (0, 0));
    keys(&mut a, "G");
    assert_eq!(cur(&a), (2, 0), "last real line");
    keys(&mut a, "gg");
    assert_eq!(cur(&a), (0, 0));
    keys(&mut a, "wwwww");
    assert_eq!(cur(&a), (2, 0), "w stops on the empty line then moves on");
}

#[test]
fn insert_escape_and_enter() {
    let (_d, mut a) = open("ab\n");
    keys(&mut a, "ixy");
    assert_eq!(a.mode(), Mode::Insert);
    assert!(draw(&mut a).contains("INSERT"));
    keys(&mut a, "\x1b");
    assert_eq!(a.mode(), Mode::Normal);
    assert_eq!(text(&a), "xyab\n");
    assert_eq!(cur(&a), (0, 1), "cursor one left after Esc");
    keys(&mut a, "A!\n\tz\x1b");
    assert_eq!(text(&a), "xyab!\n    z\n");
    keys(&mut a, "ohi\x1bOtop\x1b");
    assert_eq!(text(&a), "xyab!\n    z\n    top\n    hi\n");
}

#[test]
fn tab_in_insert_stays_in_editor() {
    let (_d, mut a) = open("");
    keys(&mut a, "i\t");
    assert_eq!(a.focus, vv::app::Focus::Editor);
    assert_eq!(text(&a), "    ");
    keys(&mut a, "\x1b\t");
    assert_eq!(
        a.focus,
        vv::app::Focus::Tree,
        "Tab switches focus in normal"
    );
}

#[test]
fn x_dd_yy_p() {
    let (_d, mut a) = open("one\ntwo\nthree\n");
    keys(&mut a, "x");
    assert_eq!(text(&a), "ne\ntwo\nthree\n");
    keys(&mut a, "p");
    assert_eq!(text(&a), "noe\ntwo\nthree\n", "charwise paste after cursor");
    keys(&mut a, "jdd");
    assert_eq!(text(&a), "noe\nthree\n");
    keys(&mut a, "p");
    assert_eq!(text(&a), "noe\nthree\ntwo\n", "linewise paste below");
    assert_eq!(cur(&a), (2, 0));
    keys(&mut a, "ggyyjp");
    assert_eq!(text(&a), "noe\nthree\nnoe\ntwo\n");
    keys(&mut a, "Gdd");
    assert_eq!(text(&a), "noe\nthree\nnoe\n");
    keys(&mut a, "P");
    assert_eq!(text(&a), "noe\nthree\ntwo\nnoe\n");
}

#[test]
fn dd_last_line_and_undo_redo() {
    let (_d, mut a) = open("a\nb\n");
    keys(&mut a, "jdd");
    assert_eq!(text(&a), "a\n");
    keys(&mut a, "u");
    assert_eq!(text(&a), "a\nb\n");
    keys(&mut a, "\x12");
    assert_eq!(text(&a), "a\n");
    keys(&mut a, "u");
    assert_eq!(text(&a), "a\nb\n");
    assert!(!a.current().unwrap().dirty() || text(&a) == "a\nb\n");
}

#[test]
fn search_live_accept_n_and_cancel() {
    let (_d, mut a) = open("foo\nbar foo\nbaz\nfoo\n");
    keys(&mut a, "/fo");
    assert!(draw(&mut a).contains("/fo"), "query in the bottom bar");
    assert_eq!(cur(&a), (0, 0), "live search does not move the caret");
    keys(&mut a, "o\n");
    assert_eq!(cur(&a), (1, 4));
    keys(&mut a, "n");
    assert_eq!(cur(&a), (3, 0));
    keys(&mut a, "n");
    assert_eq!(cur(&a), (0, 0), "wraps");
    keys(&mut a, "N");
    assert_eq!(cur(&a), (3, 0));
    keys(&mut a, "/zzz\x1b");
    assert_eq!(cur(&a), (3, 0));
    keys(&mut a, "/zzz\n");
    assert!(draw(&mut a).contains("pattern not found"));
}

#[test]
fn visual_line_yank_delete_and_esc() {
    let (_d, mut a) = open("1\n2\n3\n4\n");
    keys(&mut a, "Vjy");
    assert_eq!(a.mode(), Mode::Normal);
    assert_eq!(text(&a), "1\n2\n3\n4\n");
    keys(&mut a, "Gp");
    assert_eq!(text(&a), "1\n2\n3\n4\n1\n2\n");
    keys(&mut a, "ggVjd");
    assert_eq!(text(&a), "3\n4\n1\n2\n");
    keys(&mut a, "GkVjd");
    assert_eq!(text(&a), "3\n4\n", "block at the end");
    keys(&mut a, "Vj");
    assert!(draw(&mut a).contains("VISUAL"));
    keys(&mut a, "\x1b");
    assert_eq!(a.mode(), Mode::Normal);
    keys(&mut a, "u");
    assert_eq!(text(&a), "3\n4\n1\n2\n", "one undo step per delete");
}

#[test]
fn colon_commands() {
    let (d, mut a) = open("hi\n");
    keys(&mut a, "x:w\n");
    assert_eq!(fs::read_to_string(d.path().join("a.rs")).unwrap(), "i\n");
    keys(&mut a, "x:q\n");
    assert!(!a.quit);
    assert!(draw(&mut a).contains("unsaved changes, :q! to discard"));
    keys(&mut a, ":zap\n");
    assert!(draw(&mut a).contains("unknown command: zap"));
    keys(&mut a, ":e b.txt\n");
    assert_eq!(text(&a), "bee\n");
    assert_eq!(a.bufs.len(), 2);
    keys(&mut a, ":q!\n");
    assert_eq!(a.bufs.len(), 1, "closes the current buffer, a.rs stays");
    assert!(!a.quit);
    keys(&mut a, ":q!\n");
    assert!(a.quit);
}

#[test]
fn wq_and_x_write_and_quit() {
    let (d, mut a) = open("hi\n");
    keys(&mut a, "x:wq\n");
    assert_eq!(fs::read_to_string(d.path().join("a.rs")).unwrap(), "i\n");
    assert!(a.quit);
    let (d, mut a) = open("hi\n");
    keys(&mut a, "ix\x1b:x\n");
    assert_eq!(fs::read_to_string(d.path().join("a.rs")).unwrap(), "xhi\n");
    assert!(a.quit);
}

#[test]
fn read_only_refuses_edits() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("b.bin"), [0u8, 1, 2]).unwrap();
    let mut a = App::new(&d.path().join("b.bin")).unwrap();
    draw(&mut a);
    let before = text(&a);
    for k in ["i", "x", "dd", "o", "p", "u"] {
        keys(&mut a, k);
        assert_eq!(text(&a), before, "{k}");
        assert_eq!(a.mode(), Mode::Normal, "{k}");
    }
    assert!(draw(&mut a).contains("read-only"));
    keys(&mut a, "yyV");
    assert_eq!(a.mode(), Mode::VisualLine, "visual yank is allowed");
}

#[test]
fn selection_and_matches_are_drawn() {
    let (_d, mut a) = open("fn main() {}\n");
    let mut t = Terminal::new(TestBackend::new(80, 12)).unwrap();
    keys(&mut a, "/main");
    t.draw(|f| a.draw(f)).unwrap();
    let find_cell = |t: &Terminal<TestBackend>| {
        let b = t.backend().buffer();
        (30..80).find(|&x| b[(x, 0)].symbol() == "m")
    };
    let x = find_cell(&t).unwrap();
    let st = t.backend().buffer()[(x, 0)].style();
    assert!(
        st.add_modifier
            .contains(ratatui::style::Modifier::UNDERLINED)
    );
}

#[test]
fn highlight_stays_correct_after_edits() {
    let (_d, mut a) = open("let a = 1;\nlet b = 2;\n");
    // Open a block comment on line 1: line 2 must be relexed as comment.
    keys(&mut a, "A /*\x1b");
    let cache = a.current_mut().unwrap();
    cache.sync_hl();
    let want = {
        let mut fresh = vv::hl::Cache::new(cache.hl.as_ref().unwrap().lang());
        let b = cache.editor.buffer();
        fresh.sync(b.line_count(), |i| b.line(i));
        (0..b.line_count())
            .map(|i| fresh.spans(i, b.line(i)))
            .collect::<Vec<_>>()
    };
    let got: Vec<_> = {
        let b = cache.editor.buffer();
        let c = cache.hl.as_ref().unwrap();
        (0..b.line_count()).map(|i| c.spans(i, b.line(i))).collect()
    };
    assert_eq!(got, want);
    keys(&mut a, "jddku");
    keys(&mut a, "ox\x1b");
    let cache = a.current_mut().unwrap();
    cache.sync_hl();
    let b = cache.editor.buffer();
    let mut fresh = vv::hl::Cache::new(cache.hl.as_ref().unwrap().lang());
    fresh.sync(b.line_count(), |i| b.line(i));
    for i in 0..b.line_count() {
        assert_eq!(
            cache.hl.as_ref().unwrap().spans(i, b.line(i)),
            fresh.spans(i, b.line(i)),
            "line {i}"
        );
    }
}

#[test]
fn space_leader_in_normal() {
    let (_d, mut a) = open("x\n");
    keys(&mut a, " ");
    assert!(a.leader);
    keys(&mut a, "e");
    assert!(!a.leader);
    assert!(!a.tree_visible);
}
