//! JavaScript / TypeScript lexer.

use super::lang::{Kind, Span, State, Tok};
use super::util::{
    Quote, block, call_next, char_len, id_end, is_id_start, is_punct, num_end, push, quote,
};

const KW: &[&str] = &[
    "async",
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "debugger",
    "default",
    "delete",
    "do",
    "else",
    "export",
    "extends",
    "finally",
    "for",
    "function",
    "if",
    "import",
    "in",
    "instanceof",
    "let",
    "new",
    "return",
    "static",
    "super",
    "switch",
    "this",
    "throw",
    "try",
    "typeof",
    "var",
    "void",
    "while",
    "with",
    "yield",
];
const TS_KW: &[&str] = &[
    "abstract",
    "as",
    "declare",
    "enum",
    "implements",
    "infer",
    "interface",
    "is",
    "keyof",
    "module",
    "namespace",
    "override",
    "private",
    "protected",
    "public",
    "readonly",
    "satisfies",
    "type",
];
const CONST: &[&str] = &["true", "false", "null", "undefined", "NaN", "Infinity"];
const TS_TYPES: &[&str] = &[
    "string", "number", "boolean", "any", "unknown", "never", "object", "symbol", "bigint",
];

fn classify(ts: bool, w: &str, call: bool) -> Tok {
    if KW.contains(&w) || (ts && TS_KW.contains(&w)) {
        Tok::Keyword
    } else if CONST.contains(&w) {
        Tok::Const
    } else if ts && TS_TYPES.contains(&w) {
        Tok::Type
    } else if call {
        Tok::Func
    } else if w.as_bytes()[0].is_ascii_uppercase() {
        Tok::Type
    } else {
        Tok::Plain
    }
}

pub fn lex(ts: bool, st: &mut State, s: &str, out: &mut Vec<Span>) {
    let b = s.as_bytes();
    let n = b.len();
    let mut i = 0;
    match st.kind {
        Kind::Block => i = block(st, s, 0, 0, false, out),
        Kind::Str => {
            let ch = st.n as u8;
            i = quote(
                st,
                s,
                0,
                0,
                Quote {
                    ch,
                    esc: true,
                    carry: true,
                },
                out,
            );
        }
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
        } else if c == b'`' {
            i = quote(
                st,
                s,
                i,
                i + 1,
                Quote {
                    ch: c,
                    esc: true,
                    carry: true,
                },
                out,
            );
        } else if c.is_ascii_digit() {
            let e = num_end(b, i);
            push(out, i, e, Tok::Number);
            i = e;
        } else if is_id_start(c) || c == b'$' {
            let e = id_end(b, i, b'$');
            let tok = classify(ts, &s[i..e], call_next(b, e));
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
    fn keywords_strings_numbers() {
        assert_eq!(
            toks(Lang::Js, "const x = foo(\"a\\\"b\", 42); // hi"),
            vec![
                t("const", Tok::Keyword),
                t("=", Tok::Punct),
                t("foo", Tok::Func),
                t("(", Tok::Punct),
                t("\"a\\\"b\"", Tok::String),
                t(",", Tok::Punct),
                t("42", Tok::Number),
                t(");", Tok::Punct),
                t("// hi", Tok::Comment),
            ]
        );
    }

    #[test]
    fn ts_types_and_keywords() {
        assert_eq!(
            toks(Lang::Ts, "interface Foo { a: string }"),
            vec![
                t("interface", Tok::Keyword),
                t("Foo", Tok::Type),
                t("{", Tok::Punct),
                t(":", Tok::Punct),
                t("string", Tok::Type),
                t("}", Tok::Punct),
            ]
        );
        // `type` is only a keyword in TS
        assert_eq!(toks(Lang::Js, "type"), vec![]);
        assert_eq!(
            toks(Lang::Js, "x = true"),
            vec![t("=", Tok::Punct), t("true", Tok::Const)]
        );
    }

    #[test]
    fn block_comment_and_template_carry() {
        let mut st = State::default();
        assert_eq!(
            toks_st(Lang::Js, &mut st, "a /* x"),
            vec![t("/* x", Tok::Comment)]
        );
        assert_eq!(
            toks_st(Lang::Js, &mut st, "y */ b"),
            vec![t("y */", Tok::Comment)]
        );
        assert_eq!(st, State::default());
        assert_eq!(
            toks_st(Lang::Js, &mut st, "x = `a"),
            vec![t("=", Tok::Punct), t("`a", Tok::String)]
        );
        assert_ne!(st, State::default());
        assert_eq!(
            toks_st(Lang::Js, &mut st, "mid"),
            vec![t("mid", Tok::String)]
        );
        assert_eq!(
            toks_st(Lang::Js, &mut st, "end` + 1"),
            vec![
                t("end`", Tok::String),
                t("+", Tok::Punct),
                t("1", Tok::Number)
            ]
        );
        assert_eq!(st, State::default());
    }

    #[test]
    fn numbers_exponent_and_unterminated() {
        assert_eq!(toks(Lang::Js, "1.5e-3"), vec![t("1.5e-3", Tok::Number)]);
        let mut st = State::default();
        assert_eq!(
            toks_st(Lang::Js, &mut st, "'abc"),
            vec![t("'abc", Tok::String)]
        );
        assert_eq!(st, State::default());
    }
}
