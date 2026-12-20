//! TOML lexer.

use super::lang::{Kind, Span, State, Tok};
use super::util::{char_len, id_end, is_id_start, push, scan_quoted};

/// Multi-line string scan; `ch` is the quote byte, `st.kind` becomes `Ml` when unclosed.
fn ml(st: &mut State, s: &str, start: usize, from: usize, ch: u8, out: &mut Vec<Span>) -> usize {
    let b = s.as_bytes();
    let mut i = from;
    while i < b.len() {
        if ch == b'"' && b[i] == b'\\' {
            i += 1;
            if i < b.len() {
                i += char_len(s, i);
            }
            continue;
        }
        if b[i] == ch && b.get(i + 1) == Some(&ch) && b.get(i + 2) == Some(&ch) {
            let mut e = i + 3;
            while e < b.len() && e < i + 5 && b[e] == ch {
                e += 1;
            }
            push(out, start, e, Tok::String);
            *st = State::default();
            return e;
        }
        i += 1;
    }
    push(out, start, b.len(), Tok::String);
    st.kind = Kind::Ml;
    st.n = u32::from(ch);
    b.len()
}

/// End of a `[table]` / `[[table]]` header starting at `f`, if it is one.
fn header_end(s: &str, f: usize) -> Option<usize> {
    let b = s.as_bytes();
    let mut i = f;
    while b.get(i) == Some(&b'[') && i < f + 2 {
        i += 1;
    }
    while i < b.len() && b[i] != b']' {
        let c = b[i];
        if !(c.is_ascii_alphanumeric()
            || matches!(c, b'_' | b'-' | b'.' | b' ' | b'"' | b'\'')
            || c >= 0x80)
        {
            return None;
        }
        i += 1;
    }
    if i >= b.len() {
        return None;
    }
    while b.get(i) == Some(&b']') {
        i += 1;
    }
    Some(i)
}

fn followed_by_eq(b: &[u8], mut j: usize) -> bool {
    while j < b.len() && (b[j] == b' ' || b[j] == b'\t') {
        j += 1;
    }
    b.get(j) == Some(&b'=')
}

pub fn lex(st: &mut State, s: &str, out: &mut Vec<Span>) {
    let b = s.as_bytes();
    let n = b.len();
    let mut i = 0;
    match st.kind {
        Kind::Ml => {
            let ch = st.n as u8;
            i = ml(st, s, 0, 0, ch, out);
        }
        Kind::Normal => {
            let f = s.len() - s.trim_start().len();
            if b.get(f) == Some(&b'[')
                && let Some(e) = header_end(s, f)
            {
                push(out, f, e, Tok::Key);
                i = e;
            }
        }
        _ => *st = State::default(),
    }
    while i < n {
        let c = b[i];
        if c == b'#' {
            push(out, i, n, Tok::Comment);
            break;
        } else if c == b'"' || c == b'\'' {
            if b.get(i + 1) == Some(&c) && b.get(i + 2) == Some(&c) {
                st.kind = Kind::Ml;
                i = ml(st, s, i, i + 3, c, out);
            } else {
                let (e, _) = scan_quoted(s, i + 1, c, c == b'"');
                let tok = if followed_by_eq(b, e) {
                    Tok::Key
                } else {
                    Tok::String
                };
                push(out, i, e, tok);
                i = e;
            }
        } else if c.is_ascii_digit()
            || ((c == b'+' || c == b'-') && b.get(i + 1).is_some_and(u8::is_ascii_digit))
        {
            let mut e = i + 1;
            while e < n
                && (b[e].is_ascii_alphanumeric()
                    || matches!(b[e], b'_' | b'-' | b':' | b'.' | b'+'))
            {
                e += 1;
            }
            if followed_by_eq(b, e) {
                push(out, i, e, Tok::Key);
            } else {
                push(out, i, e, Tok::Number);
            }
            i = e;
        } else if is_id_start(c) {
            let mut e = i;
            while e < n
                && (b[e].is_ascii_alphanumeric()
                    || matches!(b[e], b'_' | b'-' | b'.')
                    || b[e] >= 0x80)
            {
                e += 1;
            }
            if followed_by_eq(b, e) {
                push(out, i, e, Tok::Key);
            } else {
                let w = &s[i..id_end(b, i, 0)];
                let e = i + w.len();
                if matches!(w, "true" | "false" | "inf" | "nan") {
                    push(out, i, e, Tok::Const);
                }
                i = e;
                continue;
            }
            i = e;
        } else if matches!(c, b'=' | b',' | b'{' | b'}' | b'[' | b']') {
            push(out, i, i + 1, Tok::Punct);
            i += 1;
        } else {
            i += char_len(s, i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::util::{t, toks, toks_st};
    use super::super::{Lang, State, Tok};

    #[test]
    fn table_and_pairs() {
        assert_eq!(
            toks(Lang::Toml, "[package.x]"),
            vec![t("[package.x]", Tok::Key)]
        );
        assert_eq!(
            toks(Lang::Toml, "[[bin]] # c"),
            vec![t("[[bin]]", Tok::Key), t("# c", Tok::Comment)]
        );
        assert_eq!(
            toks(Lang::Toml, "name = \"vv\" # n"),
            vec![
                t("name", Tok::Key),
                t("=", Tok::Punct),
                t("\"vv\"", Tok::String),
                t("# n", Tok::Comment)
            ]
        );
        assert_eq!(
            toks(Lang::Toml, "a.b = [1, 2.5, true]"),
            vec![
                t("a.b", Tok::Key),
                t("=", Tok::Punct),
                t("[", Tok::Punct),
                t("1", Tok::Number),
                t(",", Tok::Punct),
                t("2.5", Tok::Number),
                t(",", Tok::Punct),
                t("true", Tok::Const),
                t("]", Tok::Punct),
            ]
        );
        // array continuation lines are not tables
        assert_eq!(
            toks(Lang::Toml, "  [\"a\", \"b\"],"),
            vec![
                t("[", Tok::Punct),
                t("\"a\"", Tok::String),
                t(",", Tok::Punct),
                t("\"b\"", Tok::String),
                t("],", Tok::Punct)
            ]
        );
    }

    #[test]
    fn dates_and_inline_tables() {
        assert_eq!(
            toks(Lang::Toml, "t = { d = 1979-05-27T07:32:00Z }"),
            vec![
                t("t", Tok::Key),
                t("=", Tok::Punct),
                t("{", Tok::Punct),
                t("d", Tok::Key),
                t("=", Tok::Punct),
                t("1979-05-27T07:32:00Z", Tok::Number),
                t("}", Tok::Punct),
            ]
        );
    }

    #[test]
    fn multiline_strings() {
        let mut st = State::default();
        assert_eq!(
            toks_st(Lang::Toml, &mut st, "d = \"\"\"abc"),
            vec![
                t("d", Tok::Key),
                t("=", Tok::Punct),
                t("\"\"\"abc", Tok::String)
            ]
        );
        assert_ne!(st, State::default());
        assert_eq!(
            toks_st(Lang::Toml, &mut st, "[not a table]"),
            vec![t("[not a table]", Tok::String)]
        );
        assert_eq!(
            toks_st(Lang::Toml, &mut st, "x\"\"\" # c"),
            vec![t("x\"\"\"", Tok::String), t("# c", Tok::Comment)]
        );
        assert_eq!(st, State::default());
        assert_eq!(
            toks_st(Lang::Toml, &mut st, "l = '''a'''"),
            vec![
                t("l", Tok::Key),
                t("=", Tok::Punct),
                t("'''a'''", Tok::String)
            ]
        );
        assert_eq!(st, State::default());
    }
}
