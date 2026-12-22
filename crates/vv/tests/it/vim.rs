use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::fs;
use vv::app::{App, Mode};

fn draw(a: &mut App) -> String {
    let mut t = Terminal::new(TestBackend::new(80, 12)).unwrap();
    t.draw(|f| a.draw(f)).unwrap();
    let buf = t.backend().buffer().clone();
    (0..12)
        .flat_map(|y| (0..80).map(move |x| (x, y)))
        .map(|(x, y)| buf[(x, y)].symbol().to_string())
        .collect()
}

/// `\x1b` = Esc, `\n` = Enter, `\t` = Tab, `\x12` = Ctrl-r.
fn keys(a: &mut App, s: &str) {
    for c in s.chars() {
        let (code, mods) = match c {
            '\x1b' => (KeyCode::Esc, KeyModifiers::NONE),
            '\n' => (KeyCode::Enter, KeyModifiers::NONE),
            '\t' => (KeyCode::Tab, KeyModifiers::NONE),
            '\x12' => (KeyCode::Char('r'), KeyModifiers::CONTROL),
            c => (KeyCode::Char(c), KeyModifiers::NONE),
        };
        a.key(KeyEvent::new(code, mods));
        draw(a);
    }
}

fn open_as(name: &str, text: &str) -> (tempfile::TempDir, App) {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join(name), text).unwrap();
    let mut a = App::new(&d.path().join(name)).unwrap();
    draw(&mut a);
    (d, a)
}

/// The buffer with `|` before the cursor char.
fn state(a: &App) -> String {
    let e = &a.current().unwrap().editor;
    let (l, c) = e.cursor_chars();
    let mut lines: Vec<String> = e.text().split('\n').map(str::to_string).collect();
    let at = lines[l]
        .char_indices()
        .nth(c)
        .map_or(lines[l].len(), |(i, _)| i);
    lines[l].insert(at, '|');
    lines.join("\n")
}

/// Open `before` (`|` = cursor) as `name`, type `input`, expect `after`.
#[track_caller]
fn check_in(name: &str, before: &str, input: &str, after: &str) {
    let at = before.find('|').expect("cursor marker");
    let line = before[..at].matches('\n').count();
    let col = before[..at].rsplit('\n').next().unwrap().chars().count();
    let (_d, mut a) = open_as(name, &before.replacen('|', "", 1));
    a.current_mut().unwrap().editor.set_cursor_chars(line, col);
    keys(&mut a, input);
    assert_eq!(state(&a), after, "{input:?} on {before:?}");
}

#[track_caller]
fn check(before: &str, input: &str, after: &str) {
    check_in("a.rs", before, input, after);
}

#[test]
fn counts_and_motions() {
    check("|a b c d e", "3w", "a b c |d e");
    check("|one\ntwo\nthree\n", "2j", "one\ntwo\n|three\n");
    check("|abcabc", "2fc", "abcab|c");
    check("|a.a.a.", "f.;", "a.a|.a.");
    check("a.a.a|.", "F.,", "a.a.a|.");
    check("|a.a.a.", "t.;", "a.|a.a.");
    check("|longer\nx\nlonger", "$jj", "longer\nx\nlonge|r");
    check("abcd|e\nx\nabcde", "jj", "abcde\nx\nabcd|e");
}

#[test]
fn operators_with_motions() {
    check("|a b c d e f g h", "2d3w", "|g h");
    check("|foo bar\nbaz", "dw", "|bar\nbaz");
    check("foo |bar\nbaz", "dw", "foo| \nbaz");
    check("|\n  foo\n", "dw", "  |foo\n");
    check("|foo bar", "cwX\x1b", "|X bar");
    check("|foo bar baz", "c2wX\x1b", "|X baz");
    check("fo|o bar", "d$", "f|o");
    check("fo|o bar", "d0", "|o bar");
    check("|one\ntwo\nthree", "dj", "|three");
    check("one\ntwo\n|three", "dk", "|one");
    check("one\n|two\nthree", "dG", "|one");
    check("one\n|two\nthree", "dgg", "|three");
    check("a (b c) |d", "d0", "|d");
    check("x |(a b) y", "d%", "x | y");
    check("abc|x,def", "df,", "abc|def");
    check("|abc,def", "dt,", "|,def");
    // Exclusive motion ending in column 0: whole lines from the indent, else to the line end.
    check("  |a\n\nb\n", "d}", "|\nb\n");
    check("x |a\n\nb\n", "d}", "x| \n\nb\n");
    check("|ab\ncd", "dl", "|b\ncd");
    check("a|b", "dl", "|a");
}

#[test]
fn doubled_operators_and_single_keys() {
    check("|a\nb\nc\nd\n", "2dd", "|c\nd\n");
    check("|a\nb\nc\n", "d2d", "|c\n");
    check("|a\nb\n", "2yyP", "|a\nb\na\nb\n");
    check("  |foo\nbar", "ccX\x1b", "  |X\nbar");
    check("  |foo\nbar", "SX\x1b", "  |X\nbar");
    check("ab|cd\nef", "D", "a|b\nef");
    check("ab|cd\nef", "CX\x1b", "ab|X\nef");
    check("a|bcdef", "3x", "a|ef");
    check("abc|def", "2X", "a|def");
    check("|abc", "sX\x1b", "|Xbc");
    check("|", "sX\x1b", "|X");
    check("|abc", "3rz", "zz|z");
    check("|ab", "3rz", "|ab");
    check("a|bcd", "r\n", "a\n|cd");
    check("|abC", "3~", "AB|c");
    check("|a\n  b\nc", "J", "a| b\nc");
    check("|a\nb\nc", "3J", "a b| c");
    check("fo|o", "Ix\x1b", "|xfoo");
    check("  fo|o", "Ix\x1b", "  |xfoo");
    check("|foo", "A!\x1b", "foo|!");
    check("|foo", "a-\x1b", "f|-oo");
    check("|ab", "xp", "b|a");
    check("|ab cd", "yw$p", "ab cdab| ");
    check("|a", "3p", "|a");
    check("|ab", "x3p", "baa|a");
    check("|a\nb", "yy2p", "a\n|a\na\nb");
    check("|a", "yyp", "a\n|a");
}

#[test]
fn text_objects() {
    check("foo ba|r baz", "diw", "foo | baz");
    check("foo ba|r baz", "daw", "foo |baz");
    check("say \"he|llo\" now", "ci\"x\x1b", "say \"|x\" now");
    check("say \"he|llo\" now", "da\"", "say |now");
    check("f(a, |b)", "di(", "f(|)");
    check("f(a, |b)", "da(", "|f");
    check("[1, |2]", "ci[\x1b", "|[]");
    check("fn x() {\n    a|;\n}\n", "di{", "fn x() {\n|}\n");
    check_in("a.html", "<p>he|y</p>", "cit!\x1b", "<p>|!</p>");
    check_in("a.html", "<p>he|y</p>", "dat", "|");
    check("a\n|b\n\nc", "dip", "|\nc");
    check("`a|b`", "yi`P", "`a|bab`");
}

#[test]
fn indent_operators_follow_the_file() {
    check("|a\nb\nc", ">j", "    |a\n    b\nc");
    check("    |a\n    b", "<<", "|a\n    b");
    check("if x:\n  y\n|z", ">>", "if x:\n  y\n  |z");
    check("x {\n\ty\n}\n|z", ">>", "x {\n\ty\n}\n\t|z");
    check_in("a.json", "|{}", ">>", "  |{}");
    check("|a\n\nb", "3>>", "    |a\n\n    b");
}

#[test]
fn auto_indent_and_tab() {
    check("|fn a() {\n}", "ox\x1b", "fn a() {\n    |x\n}");
    check("    |a", "Ob\x1b", "    |b\n    a");
    check("    |a", "ob\x1b", "    a\n    |b");
    check("    |a", "A\n\nc\x1b", "    a\n\n    |c");
    check("    |a\n", "o\x1b", "    a\n|\n");
    check("|", "i[\nx\x1b", "[\n    |x\n]");
    check_in("a.yaml", "|a:", "ob: 1\x1b", "a:\n  b: |1");
    check("  a\n|", "i\tx\x1b", "  a\n  |x");
}

#[test]
fn insert_counts() {
    check("|", "3iab\x1b", "ababa|b");
    check("|a", "2ob\x1b", "a\nb\n|b");
    check("  |a", "2Ob\x1b", "  b\n  |b\n  a");
}

#[test]
fn dot_repeats_the_last_change() {
    check("|one two three", "cwX\x1bw.", "X |X three");
    check("|a\nb\nc\nd", "dd.", "|c\nd");
    check("|abcdefgh", "2x.", "|efgh");
    check("|abcdefgh", "2x3.", "|fgh");
    check("|a\nb", "A!\x1bj.", "a!\nb|!");
    check("|x", "3iab\x1b.", "ababaababa|bbx");
    check("|a\nb", "o-\x1b.", "a\n-\n|-\nb");
    check("|abc abc", "rxw.", "xbc |xbc");
    check("|foo bar", "dwu.", "|bar");
    // Neither yanks nor motions replace it.
    check("|abcd", "xyyl.", "b|d");
    check("|a\nb\nc\nd\ne", "Vjd.", "|e");
    check("|abcdef", "vld.", "|ef");
    check("|ab\nab", "vUj0.", "Ab\n|Ab");
}

#[test]
fn one_change_is_one_undo_step() {
    check("|one two", "cwX y z\x1bu", "|one two");
    check("|one two", "cwX\x1bu\x12", "|X two");
    check("    |a", "ofoo\nbar\x1bu", "    |a");
    check("|a", "3ox\x1bu", "|a");
    check("|abc", "xx2u", "|abc");
    check("|abc", "xx2u2\x12", "|c");
}

#[test]
fn charwise_visual() {
    check("a|bcdef", "vlld", "a|ef");
    check("abc|def", "vhhd", "a|ef");
    check("a|bc\ndef", "v$d", "a|def");
    check("|foo bar", "veyP", "fo|ofoo bar");
    check("|foo bar", "vecX\x1b", "|X bar");
    check("foo b|ar baz", "viwd", "foo | baz");
    check("f(a, |b)", "vi(d", "f(|)");
    check("a|bc", "vlU", "a|BC");
    check("A|BC", "vlu", "A|bc");
    check("a|Bc", "vl~", "a|bC");
    check("ab|cde", "vlohd", "a|e");
    check("|foo bar", "yiwwviwp", "foo fo|o");
    check("|foo bar", "yiwwviwpbviwp", "foo ba|r");
    check("|a\nb", "v>", "    |a\nb");
    check("|abc", "v\x1bx", "|bc");
}

#[test]
fn linewise_visual() {
    check("|a\nb\nc", "Vjd", "|c");
    check("|a\nb\nc", "2Vd", "|c");
    check("|a\nb\nc", "Vj>", "    |a\n    b\nc");
    check("    |a\n    b", "Vj2<", "|a\nb");
    check("|a\nb", "Vyjp", "a\nb\n|a");
    check("|a\nb\nc", "yyjVp", "a\n|a\nc");
    check("|a\nb\nc", "vjVd", "|c");
    check("|abc\nd", "Vvld", "|c\nd");
}

#[test]
fn visual_status_and_modes() {
    let (_d, mut a) = open_as("a.rs", "abcd\n");
    keys(&mut a, "vll");
    assert_eq!(a.mode(), Mode::Visual);
    let screen = draw(&mut a);
    assert!(screen.contains("VISUAL"), "{screen}");
    assert!(
        screen.contains("1:3"),
        "cursor is on the last selected char"
    );
    keys(&mut a, "V");
    assert_eq!(a.mode(), Mode::VisualLine);
    assert!(draw(&mut a).contains("VISUAL LINE"));
    keys(&mut a, "V");
    assert_eq!(a.mode(), Mode::Normal);
}

#[test]
fn star_and_hash_match_whole_words() {
    check("|foo foobar Foo foo", "*", "foo foobar Foo |foo");
    check("|foo foobar foo x foo", "*n", "foo foobar foo x |foo");
    check("foo foobar fo|o", "#", "|foo foobar foo");
    check("foo x foo x fo|o", "#n", "|foo x foo x foo");
    check("foo x f|oo x foo", "#N", "foo x |foo x foo");
    check("  |ab ab", "*", "  ab |ab");
    // `/` goes back to plain substring search.
    check("|foo foobar", "*/foo\n", "foo |foobar");
}

#[test]
fn escape_and_buffer_switch_drop_pending_keys() {
    check("|abc", "d\x1bl", "a|bc");
    check("|abc", "2\x1bx", "|bc");
    let (d, mut a) = open_as("a.rs", "abc\n");
    fs::write(d.path().join("b.rs"), "xyz\n").unwrap();
    keys(&mut a, "d");
    a.open_file(&d.path().join("b.rs"));
    keys(&mut a, "l");
    assert_eq!(state(&a), "x|yz\n");
    // Switching while inserting closes the undo group of the left buffer.
    keys(&mut a, "iQ");
    a.open_file(&d.path().join("a.rs"));
    assert_eq!(a.mode(), Mode::Normal);
    a.open_file(&d.path().join("b.rs"));
    keys(&mut a, "u");
    assert_eq!(state(&a), "x|yz\n");
}

#[test]
fn paste_while_inserting_is_repeated() {
    let (_d, mut a) = open_as("a.rs", "\n");
    keys(&mut a, "i");
    a.paste("hi");
    keys(&mut a, "\x1b.");
    assert_eq!(state(&a), "hh|ii\n");
}

#[test]
fn read_only_changes_nothing() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("b.bin"), [0u8, 1, 2]).unwrap();
    let mut a = App::new(&d.path().join("b.bin")).unwrap();
    draw(&mut a);
    let before = state(&a);
    for k in [
        "cw", "D", ">>", "J", "~", "rx", "S", "p", ".", "vd\x1b", "Vc\x1b",
    ] {
        keys(&mut a, k);
        assert_eq!(state(&a), before, "{k}");
    }
    keys(&mut a, "D");
    assert!(draw(&mut a).contains("read-only"));
}

#[test]
fn single_keys_act_on_whole_graphemes() {
    let thumb = "|\u{1f44d}\u{1f3fd}bc";
    check(thumb, "x", "|bc");
    check(thumb, "vd", "|bc");
    check(thumb, "rq", "|qbc");
    check(thumb, "lh", thumb);
    check("|e\u{301}bc", "~", "E\u{301}|bc");
    check("|e\u{301}bc", "aX\x1b", "e\u{301}|Xbc");
}

#[test]
fn a_huge_join_count_is_fast() {
    let (_d, mut a) = open_as("a.rs", &"a\n".repeat(30_000));
    let start = std::time::Instant::now();
    keys(&mut a, "99999J");
    assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    let text = a.current().unwrap().editor.text();
    assert_eq!(text, format!("{}\n", vec!["a"; 30_000].join(" ")));
}

#[test]
fn multi_line_delete_from_the_indent_takes_whole_lines() {
    check("|{\n  a\n}\nb\n", "d%", "|b\n");
    check("x\n\n|a\nb\n", "d}", "x\n|\n");
}

#[test]
fn change_with_a_stuck_h_or_l_still_inserts() {
    check("|ab", "chX\x1b", "|Xab");
    check("|", "clX\x1b", "|X");
}

#[test]
fn e_operators_take_the_last_char_of_the_buffer() {
    check("ab |c", "de", "ab| ");
    check("ab|c\n", "de", "a|b\n");
}

#[test]
fn counted_line_commands_refuse_on_the_last_line() {
    check("a\n|bc\n", "2dd", "a\n|bc\n");
    check("a\n|bc\n", "3D", "a\n|bc\n");
    check("a\n|bc\n", "2>>", "a\n|bc\n");
}
