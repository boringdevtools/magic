//! Rust lexer.

use super::lang::{Kind, Span, State, Tok};
use super::util::{
    Quote, block, call_next, char_len, id_end, is_id_start, is_punct, num_end, push, quote,
    scan_quoted,
};

const KW: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
    "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref",
    "return", "self", "static", "struct", "super", "trait", "type", "unsafe", "use", "where",
    "while",
];
const PRIM: &[&str] = &[
    "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize", "f32",
    "f64", "bool", "char", "str",
];

fn classify(w: &str, call: bool) -> Tok {
    if KW.contains(&w) {
        Tok::Keyword
    } else if w == "true" || w == "false" {
        Tok::Const
    } else if PRIM.contains(&w) {
        Tok::Type
    } else if call {
        Tok::Func
    } else if w.as_bytes()[0].is_ascii_uppercase() {
        Tok::Type
    } else {
        Tok::Plain
    }
}

/// Scan a raw string body (`st.n` = hashes); span starts at `start`.
fn raw(st: &mut State, s: &str, start: usize, from: usize, out: &mut Vec<Span>) -> usize {
    let b = s.as_bytes();
    let h = st.n as usize;
    let mut i = from;
    while i < b.len() {
        if b[i] == b'"' && i + 1 + h <= b.len() && b[i + 1..i + 1 + h].iter().all(|&c| c == b'#') {
            let e = i + 1 + h;
            push(out, start, e, Tok::String);
            *st = State::default();
            return e;
        }
        i += 1;
    }
    push(out, start, b.len(), Tok::String);
    b.len()
}

pub fn lex(st: &mut State, s: &str, out: &mut Vec<Span>) {
    let b = s.as_bytes();
    let n = b.len();
    let mut i = 0;
    let dq = Quote {
        ch: b'"',
        esc: true,
        carry: true,
    };
    match st.kind {
        Kind::Block => i = block(st, s, 0, 0, true, out),
        Kind::Str => i = quote(st, s, 0, 0, dq, out),
        Kind::Raw => i = raw(st, s, 0, 0, out),
        Kind::Normal => {}
        _ => *st = State::default(),
    }
    while i < n {
        let c = b[i];
        if c == b'/' && b.get(i + 1) == Some(&b'/') {
            push(out, i, n, Tok::Comment);
            break;
        }
        if c == b'/' && b.get(i + 1) == Some(&b'*') {
            st.kind = Kind::Block;
            st.n = 1;
            i = block(st, s, i, i + 2, true, out);
        } else if c == b'"' {
            i = quote(st, s, i, i + 1, dq, out);
        } else if c == b'\'' {
            i = quote_or_lifetime(s, i, out);
        } else if c.is_ascii_digit() {
            let e = num_end(b, i);
            push(out, i, e, Tok::Number);
            i = e;
        } else if is_id_start(c) {
            let e = id_end(b, i, 0);
            let w = &s[i..e];
            if matches!(w, "r" | "br" | "cr") {
                let mut j = e;
                while b.get(j) == Some(&b'#') {
                    j += 1;
                }
                if b.get(j) == Some(&b'"') {
                    st.kind = Kind::Raw;
                    st.n = (j - e) as u32;
                    i = raw(st, s, i, j + 1, out);
                    continue;
                }
            }
            if matches!(w, "b" | "c") && b.get(e) == Some(&b'"') {
                i = quote(st, s, i, e + 1, dq, out);
                continue;
            }
            let macro_call =
                b.get(e) == Some(&b'!') && matches!(b.get(e + 1), Some(b'(' | b'[' | b'{'));
            let tok = classify(w, macro_call || call_next(b, e));
            push(out, i, e, tok);
            i = e;
        } else if is_punct(c) || c == b'#' {
            push(out, i, i + 1, Tok::Punct);
            i += 1;
        } else {
            i += char_len(s, i);
        }
    }
}

fn quote_or_lifetime(s: &str, i: usize, out: &mut Vec<Span>) -> usize {
    let b = s.as_bytes();
    let n = b.len();
    if i + 1 >= n {
        return i + 1;
    }
    if b[i + 1] == b'\\' {
        let (e, _) = scan_quoted(s, i + 1, b'\'', true);
        push(out, i, e, Tok::String);
        return e;
    }
    let cl = char_len(s, i + 1);
    if b.get(i + 1 + cl) == Some(&b'\'') {
        push(out, i, i + 2 + cl, Tok::String);
        return i + 2 + cl;
    }
    if is_id_start(b[i + 1]) {
        let e = id_end(b, i + 1, 0);
        push(out, i, e, Tok::Type);
        return e;
    }
    i + 1
}

#[cfg(test)]
mod tests {
    use super::super::util::{t, toks, toks_st};
    use super::super::{Lang, State, Tok};

    #[test]
    fn basics() {
        assert_eq!(
            toks(
                Lang::Rust,
                "pub fn main() -> u32 { println!(\"hi\"); 0x1F }"
            ),
            vec![
                t("pub", Tok::Keyword),
                t("fn", Tok::Keyword),
                t("main", Tok::Func),
                t("()", Tok::Punct),
                t("->", Tok::Punct),
                t("u32", Tok::Type),
                t("{", Tok::Punct),
                t("println", Tok::Func),
                t("!(", Tok::Punct),
                t("\"hi\"", Tok::String),
                t(");", Tok::Punct),
                t("0x1F", Tok::Number),
                t("}", Tok::Punct),
            ]
        );
    }

    #[test]
    fn chars_and_lifetimes() {
        assert_eq!(
            toks(Lang::Rust, "x: &'a str = 'b' ; '\\n'"),
            vec![
                t(":", Tok::Punct),
                t("&", Tok::Punct),
                t("'a", Tok::Type),
                t("str", Tok::Type),
                t("=", Tok::Punct),
                t("'b'", Tok::String),
                t(";", Tok::Punct),
                t("'\\n'", Tok::String),
            ]
        );
    }

    #[test]
    fn nested_block_comment() {
        let mut st = State::default();
        assert_eq!(
            toks_st(Lang::Rust, &mut st, "/* a /* b"),
            vec![t("/* a /* b", Tok::Comment)]
        );
        assert_eq!(
            toks_st(Lang::Rust, &mut st, "*/ still"),
            vec![t("*/ still", Tok::Comment)]
        );
        assert_eq!(
            toks_st(Lang::Rust, &mut st, "*/ fn"),
            vec![t("*/", Tok::Comment), t("fn", Tok::Keyword)]
        );
        assert_eq!(st, State::default());
    }

    #[test]
    fn raw_strings() {
        let mut st = State::default();
        assert_eq!(
            toks_st(Lang::Rust, &mut st, "let a = r#\"x\"y"),
            vec![
                t("let", Tok::Keyword),
                t("=", Tok::Punct),
                t("r#\"x\"y", Tok::String)
            ]
        );
        assert_ne!(st, State::default());
        assert_eq!(
            toks_st(Lang::Rust, &mut st, "\"# + 1"),
            vec![
                t("\"#", Tok::String),
                t("+", Tok::Punct),
                t("1", Tok::Number)
            ]
        );
        assert_eq!(st, State::default());
        // single-line raw string closes at once
        assert_eq!(
            toks_st(Lang::Rust, &mut st, "r\"a\" b"),
            vec![t("r\"a\"", Tok::String)]
        );
        assert_eq!(st, State::default());
    }

    #[test]
    fn multiline_string_carry() {
        let mut st = State::default();
        assert_eq!(
            toks_st(Lang::Rust, &mut st, "let s = \"ab\\"),
            vec![
                t("let", Tok::Keyword),
                t("=", Tok::Punct),
                t("\"ab\\", Tok::String)
            ]
        );
        assert_ne!(st, State::default());
        assert_eq!(
            toks_st(Lang::Rust, &mut st, "cd\";"),
            vec![t("cd\"", Tok::String), t(";", Tok::Punct)]
        );
        assert_eq!(st, State::default());
    }
}
