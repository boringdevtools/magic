//! CSS lexer. Brace depth lives in `State::hl` so selectors and properties differ.

use super::lang::{Kind, Span, State, Tok};
use super::util::{Quote, block, char_len, id_end, is_id_start, is_punct, num_end, push, quote};

pub fn lex(st: &mut State, s: &str, out: &mut Vec<Span>) {
    let b = s.as_bytes();
    let n = b.len();
    let mut i = 0;
    match st.kind {
        Kind::Block => i = block(st, s, 0, 0, false, out),
        Kind::Normal => {}
        _ => st.kind = Kind::Normal,
    }
    while i < n {
        let c = b[i];
        let depth = st.hl;
        if c == b'/' && b.get(i + 1) == Some(&b'*') {
            st.kind = Kind::Block;
            st.n = 1;
            i = block(st, s, i, i + 2, false, out);
        } else if c == b'"' || c == b'\'' {
            i = quote(
                st,
                s,
                i,
                i + 1,
                Quote {
                    ch: c,
                    esc: true,
                    carry: false,
                },
                out,
            );
        } else if c == b'{' {
            st.hl = st.hl.saturating_add(1);
            push(out, i, i + 1, Tok::Punct);
            i += 1;
        } else if c == b'}' {
            st.hl = st.hl.saturating_sub(1);
            push(out, i, i + 1, Tok::Punct);
            i += 1;
        } else if c == b'@' || (c == b'!' && b.get(i + 1).is_some_and(|&d| is_id_start(d))) {
            let e = id_end(b, i + 1, b'-');
            push(out, i, e, Tok::Keyword);
            i = e;
        } else if c == b'#' && b.get(i + 1).is_some_and(|&d| d.is_ascii_alphanumeric()) {
            let e = id_end(b, i + 1, b'-');
            push(out, i, e, if depth > 0 { Tok::Number } else { Tok::Type });
            i = e;
        } else if c == b'.' && depth == 0 && b.get(i + 1).is_some_and(|&d| is_id_start(d)) {
            let e = id_end(b, i + 1, b'-');
            push(out, i, e, Tok::Type);
            i = e;
        } else if c.is_ascii_digit() || (c == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit))
        {
            let mut e = num_end(b, if c == b'.' { i + 1 } else { i });
            if b.get(e) == Some(&b'%') {
                e += 1;
            }
            push(out, i, e, Tok::Number);
            i = e;
        } else if is_id_start(c)
            || (c == b'-' && b.get(i + 1).is_some_and(|&d| is_id_start(d) || d == b'-'))
        {
            let e = id_end(b, i, b'-');
            let mut j = e;
            while j < n && (b[j] == b' ' || b[j] == b'\t') {
                j += 1;
            }
            let tok = if depth > 0 && b.get(j) == Some(&b':') && b.get(j + 1) != Some(&b':') {
                Tok::Key
            } else if b.get(e) == Some(&b'(') {
                Tok::Func
            } else if depth == 0 && i > 0 && b[i - 1] == b':' {
                Tok::Keyword
            } else if depth == 0 {
                Tok::Tag
            } else {
                Tok::Plain
            };
            push(out, i, e, tok);
            i = e;
        } else if is_punct(c) {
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
    fn rule() {
        let mut st = State::default();
        assert_eq!(
            toks_st(Lang::Css, &mut st, "a.big:hover {"),
            vec![
                t("a", Tok::Tag),
                t(".big", Tok::Type),
                t(":", Tok::Punct),
                t("hover", Tok::Keyword),
                t("{", Tok::Punct),
            ]
        );
        assert_eq!(
            toks_st(
                Lang::Css,
                &mut st,
                "  color: #fff; margin: 10px 50% !important; width: calc(1em)"
            ),
            vec![
                t("color", Tok::Key),
                t(":", Tok::Punct),
                t("#fff", Tok::Number),
                t(";", Tok::Punct),
                t("margin", Tok::Key),
                t(":", Tok::Punct),
                t("10px", Tok::Number),
                t("50%", Tok::Number),
                t("!important", Tok::Keyword),
                t(";", Tok::Punct),
                t("width", Tok::Key),
                t(":", Tok::Punct),
                t("calc", Tok::Func),
                t("(", Tok::Punct),
                t("1em", Tok::Number),
                t(")", Tok::Punct),
            ]
        );
        assert_eq!(toks_st(Lang::Css, &mut st, "}"), vec![t("}", Tok::Punct)]);
        assert_eq!(st, State::default());
    }

    #[test]
    fn comments_strings_at_rules() {
        let mut st = State::default();
        assert_eq!(
            toks_st(Lang::Css, &mut st, "/* a"),
            vec![t("/* a", Tok::Comment)]
        );
        assert_eq!(
            toks_st(Lang::Css, &mut st, "b */ @media"),
            vec![t("b */", Tok::Comment), t("@media", Tok::Keyword)]
        );
        assert_eq!(
            toks(Lang::Css, "\"x\" 'y"),
            vec![t("\"x\"", Tok::String), t("'y", Tok::String)]
        );
    }
}
