//! HTML lexer. `<script>` / `<style>` bodies are lexed with the JS / CSS lexer
//! line by line with a fresh state (multi-line constructs inside do not carry).

use super::lang::{Kind, Span, State, Tok};
use super::util::{Quote, char_len, id_end, push, quote};
use super::{lex_css, lex_js};

fn attr_quote(
    st: &mut State,
    s: &str,
    start: usize,
    from: usize,
    ch: u8,
    tag_n: u32,
    out: &mut Vec<Span>,
) -> usize {
    let e = quote(
        st,
        s,
        start,
        from,
        Quote {
            ch,
            esc: false,
            carry: true,
        },
        out,
    );
    if st.kind == Kind::Str {
        st.hl = tag_n as u8;
    } else {
        st.kind = Kind::HtmlTag;
        st.n = tag_n;
    }
    e
}

fn find_ci(s: &str, from: usize, pat: &str) -> Option<usize> {
    let b = s.as_bytes();
    let p = pat.as_bytes();
    if b.len() < p.len() {
        return None;
    }
    (from..=b.len() - p.len()).find(|&i| b[i..i + p.len()].eq_ignore_ascii_case(p))
}

pub fn lex(st: &mut State, s: &str, out: &mut Vec<Span>) {
    let b = s.as_bytes();
    let n = b.len();
    let mut i = 0;
    match st.kind {
        Kind::Str => {
            let (ch, tn) = (st.n as u8, u32::from(st.hl));
            st.hl = 0;
            i = attr_quote(st, s, 0, 0, ch, tn, out);
        }
        Kind::HtmlComment | Kind::HtmlScript | Kind::HtmlStyle | Kind::HtmlTag | Kind::Normal => {}
        _ => *st = State::default(),
    }
    while i < n {
        match st.kind {
            Kind::HtmlComment => match s[i..].find("-->") {
                Some(p) => {
                    let e = i + p + 3;
                    push(out, i, e, Tok::Comment);
                    st.kind = Kind::Normal;
                    i = e;
                }
                None => {
                    push(out, i, n, Tok::Comment);
                    i = n;
                }
            },
            Kind::HtmlScript | Kind::HtmlStyle => {
                let script = st.kind == Kind::HtmlScript;
                let p = find_ci(s, i, if script { "</script" } else { "</style" });
                let end = p.unwrap_or(n);
                let mut fresh = State::default();
                let mut tmp = Vec::new();
                if script {
                    lex_js::lex(false, &mut fresh, &s[i..end], &mut tmp);
                } else {
                    lex_css::lex(&mut fresh, &s[i..end], &mut tmp);
                }
                for sp in tmp {
                    push(out, sp.start + i, sp.end + i, sp.tok);
                }
                i = end;
                if p.is_some() {
                    st.kind = Kind::Normal;
                }
            }
            Kind::HtmlTag => i = tag_part(st, s, i, out),
            _ => i = text(st, s, i, out),
        }
    }
}

fn text(st: &mut State, s: &str, i: usize, out: &mut Vec<Span>) -> usize {
    let b = s.as_bytes();
    let n = b.len();
    let c = b[i];
    if c == b'&' {
        let mut e = i + 1;
        while e < n && e < i + 10 && (b[e].is_ascii_alphanumeric() || b[e] == b'#') {
            e += 1;
        }
        if b.get(e) == Some(&b';') && e > i + 1 {
            push(out, i, e + 1, Tok::Const);
            return e + 1;
        }
        return i + 1;
    }
    if c != b'<' {
        let mut e = i + 1;
        while e < n && b[e] != b'<' && b[e] != b'&' {
            e += 1;
        }
        return e;
    }
    let next = b.get(i + 1).copied().unwrap_or(0);
    if s[i..].starts_with("<!--") {
        st.kind = Kind::HtmlComment;
        return match s[i + 4..].find("-->") {
            Some(p) => {
                let e = i + 4 + p + 3;
                push(out, i, e, Tok::Comment);
                st.kind = Kind::Normal;
                e
            }
            None => {
                push(out, i, n, Tok::Comment);
                n
            }
        };
    }
    if next == b'!' || next == b'?' {
        let e = s[i..].find('>').map_or(n, |p| i + p + 1);
        push(out, i, e, Tok::Keyword);
        return e;
    }
    let closing = next == b'/';
    let name_at = if closing { i + 2 } else { i + 1 };
    if b.get(name_at).is_some_and(u8::is_ascii_alphabetic) {
        push(out, i, name_at, Tok::Punct);
        let e = id_end(b, name_at, b'-');
        push(out, name_at, e, Tok::Tag);
        let name = &s[name_at..e];
        st.kind = Kind::HtmlTag;
        st.n = if closing {
            0
        } else if name.eq_ignore_ascii_case("script") {
            1
        } else if name.eq_ignore_ascii_case("style") {
            2
        } else {
            0
        };
        return e;
    }
    i + 1
}

fn tag_part(st: &mut State, s: &str, mut i: usize, out: &mut Vec<Span>) -> usize {
    let b = s.as_bytes();
    let n = b.len();
    let mut after_eq = false;
    while i < n {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
        } else if c == b'>' {
            push(out, i, i + 1, Tok::Punct);
            st.kind = match st.n {
                1 => Kind::HtmlScript,
                2 => Kind::HtmlStyle,
                _ => Kind::Normal,
            };
            st.n = 0;
            return i + 1;
        } else if c == b'/' || c == b'=' {
            push(out, i, i + 1, Tok::Punct);
            after_eq = c == b'=';
            i += 1;
        } else if c == b'"' || c == b'\'' {
            let tn = st.n;
            i = attr_quote(st, s, i, i + 1, c, tn, out);
            if st.kind == Kind::Str {
                return i;
            }
            after_eq = false;
        } else {
            let mut e = i;
            while e < n && !matches!(b[e], b' ' | b'\t' | b'=' | b'>' | b'/' | b'"' | b'\'') {
                e += 1;
            }
            if e == i {
                e = i + char_len(s, i);
            }
            push(out, i, e, if after_eq { Tok::String } else { Tok::Attr });
            after_eq = false;
            i = e;
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::super::util::{t, toks, toks_st};
    use super::super::{Lang, State, Tok};

    #[test]
    fn tag_attrs_text_entity() {
        assert_eq!(
            toks(Lang::Html, "<a href=\"x\" disabled>hi &amp; bye</a>"),
            vec![
                t("<", Tok::Punct),
                t("a", Tok::Tag),
                t("href", Tok::Attr),
                t("=", Tok::Punct),
                t("\"x\"", Tok::String),
                t("disabled", Tok::Attr),
                t(">", Tok::Punct),
                t("&amp;", Tok::Const),
                t("</", Tok::Punct),
                t("a", Tok::Tag),
                t(">", Tok::Punct),
            ]
        );
    }

    #[test]
    fn comment_and_doctype() {
        let mut st = State::default();
        assert_eq!(
            toks_st(Lang::Html, &mut st, "<!DOCTYPE html>"),
            vec![t("<!DOCTYPE html>", Tok::Keyword)]
        );
        assert_eq!(
            toks_st(Lang::Html, &mut st, "x <!-- a"),
            vec![t("<!-- a", Tok::Comment)]
        );
        assert_ne!(st, State::default());
        assert_eq!(
            toks_st(Lang::Html, &mut st, "b --> <b>"),
            vec![
                t("b -->", Tok::Comment),
                t("<", Tok::Punct),
                t("b", Tok::Tag),
                t(">", Tok::Punct),
            ]
        );
        assert_eq!(st, State::default());
    }

    #[test]
    fn multiline_tag_and_attr_string() {
        let mut st = State::default();
        assert_eq!(
            toks_st(Lang::Html, &mut st, "<div class=\"a"),
            vec![
                t("<", Tok::Punct),
                t("div", Tok::Tag),
                t("class", Tok::Attr),
                t("=", Tok::Punct),
                t("\"a", Tok::String),
            ]
        );
        assert_eq!(
            toks_st(Lang::Html, &mut st, "b\" id=x>"),
            vec![
                t("b\"", Tok::String),
                t("id", Tok::Attr),
                t("=", Tok::Punct),
                t("x", Tok::String),
                t(">", Tok::Punct),
            ]
        );
        assert_eq!(st, State::default());
    }

    #[test]
    fn script_and_style_bodies() {
        let mut st = State::default();
        toks_st(Lang::Html, &mut st, "<script>");
        assert_ne!(st, State::default());
        assert_eq!(
            toks_st(Lang::Html, &mut st, "const a = 1; </script>"),
            vec![
                t("const", Tok::Keyword),
                t("=", Tok::Punct),
                t("1", Tok::Number),
                t(";", Tok::Punct),
                t("</", Tok::Punct),
                t("script", Tok::Tag),
                t(">", Tok::Punct),
            ]
        );
        assert_eq!(st, State::default());
        toks_st(Lang::Html, &mut st, "<style>");
        assert_eq!(
            toks_st(Lang::Html, &mut st, "a { color: red }"),
            vec![
                t("a", Tok::Tag),
                t("{", Tok::Punct),
                t("color", Tok::Key),
                t(":", Tok::Punct),
                t("}", Tok::Punct),
            ]
        );
    }
}
