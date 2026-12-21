//! JSON (with `//` and `/* */` comments, so JSONC works too).

use super::lang::{Kind, Span, State, Tok};
use super::util::{block, char_len, id_end, is_id_start, num_end, push, scan_quoted};

pub fn lex(st: &mut State, s: &str, out: &mut Vec<Span>) {
    let b = s.as_bytes();
    let n = b.len();
    let mut i = 0;
    match st.kind {
        Kind::Block => i = block(st, s, 0, 0, false, out),
        Kind::Normal => {}
        _ => *st = State::default(),
    }
    while i < n {
        let c = b[i];
        if c == b'/' && b.get(i + 1) == Some(&b'/') {
            push(out, i, n, Tok::Comment);
            break;
        } else if c == b'/' && b.get(i + 1) == Some(&b'*') {
            st.kind = Kind::Block;
            st.n = 1;
            i = block(st, s, i, i + 2, false, out);
        } else if c == b'"' {
            let (e, _) = scan_quoted(s, i + 1, b'"', true);
            let mut j = e;
            while j < n && (b[j] == b' ' || b[j] == b'\t') {
                j += 1;
            }
            let tok = if b.get(j) == Some(&b':') {
                Tok::Key
            } else {
                Tok::String
            };
            push(out, i, e, tok);
            i = e;
        } else if c.is_ascii_digit() || (c == b'-' && b.get(i + 1).is_some_and(u8::is_ascii_digit))
        {
            let e = num_end(b, if c == b'-' { i + 1 } else { i });
            push(out, i, e, Tok::Number);
            i = e;
        } else if is_id_start(c) {
            let e = id_end(b, i, 0);
            if matches!(&s[i..e], "true" | "false" | "null") {
                push(out, i, e, Tok::Const);
            }
            i = e;
        } else if matches!(c, b'{' | b'}' | b'[' | b']' | b',' | b':') {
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
    fn object() {
        assert_eq!(
            toks(
                Lang::Json,
                "{\"a\": [1, -2.5e3, true, null], \"b\" : \"x\\\"y\"}"
            ),
            vec![
                t("{", Tok::Punct),
                t("\"a\"", Tok::Key),
                t(":", Tok::Punct),
                t("[", Tok::Punct),
                t("1", Tok::Number),
                t(",", Tok::Punct),
                t("-2.5e3", Tok::Number),
                t(",", Tok::Punct),
                t("true", Tok::Const),
                t(",", Tok::Punct),
                t("null", Tok::Const),
                t("],", Tok::Punct),
                t("\"b\"", Tok::Key),
                t(":", Tok::Punct),
                t("\"x\\\"y\"", Tok::String),
                t("}", Tok::Punct),
            ]
        );
    }

    #[test]
    fn jsonc_comments() {
        let mut st = State::default();
        assert_eq!(
            toks_st(Lang::Json, &mut st, "1 // c"),
            vec![t("1", Tok::Number), t("// c", Tok::Comment)]
        );
        assert_eq!(
            toks_st(Lang::Json, &mut st, "/* a"),
            vec![t("/* a", Tok::Comment)]
        );
        assert_eq!(
            toks_st(Lang::Json, &mut st, "*/ 2"),
            vec![t("*/", Tok::Comment), t("2", Tok::Number)]
        );
    }
}
