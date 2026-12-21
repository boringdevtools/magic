//! Bash / sh / zsh lexer.

use super::lang::{Kind, Span, State, Tok};
use super::util::{Quote, char_len, id_end, is_id_start, push, quote};

const KW: &[&str] = &[
    "if", "then", "elif", "else", "fi", "for", "while", "until", "do", "done", "case", "esac",
    "in", "function", "select", "time",
];
const BUILTIN: &[&str] = &[
    "echo", "cd", "export", "local", "readonly", "source", "set", "unset", "shift", "exit",
    "return", "test", "printf", "read", "eval", "exec", "trap", "alias", "declare", "typeset",
];

fn hash(word: &[u8]) -> (u64, u8) {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &c in word {
        h ^= u64::from(c);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    (h, word.len().min(255) as u8)
}

fn is_bash_punct(c: u8) -> bool {
    matches!(
        c,
        b'|' | b'&' | b';' | b'(' | b')' | b'{' | b'}' | b'[' | b']' | b'<' | b'>' | b'=' | b'!'
    )
}

pub fn lex(st: &mut State, s: &str, out: &mut Vec<Span>) {
    let b = s.as_bytes();
    let n = b.len();
    let mut i = 0;
    match st.kind {
        Kind::Heredoc => {
            let body = s.trim_start_matches('\t').trim_end_matches('\r');
            push(out, 0, n, Tok::String);
            if hash(body.as_bytes()) == (st.h, st.hl) {
                *st = State::default();
            }
            return;
        }
        Kind::Str => {
            let ch = st.n as u8;
            i = quote(
                st,
                s,
                0,
                0,
                Quote {
                    ch,
                    esc: ch == b'"',
                    carry: true,
                },
                out,
            );
        }
        Kind::Normal => {}
        _ => *st = State::default(),
    }
    let mut pending: Option<(u64, u8)> = None;
    while i < n {
        let c = b[i];
        let at_word_start = i == 0 || matches!(b[i - 1], b' ' | b'\t' | b';' | b'(' | b'&' | b'|');
        if c == b'#' && at_word_start {
            push(out, i, n, Tok::Comment);
            break;
        } else if c == b'\'' || c == b'"' {
            i = quote(
                st,
                s,
                i,
                i + 1,
                Quote {
                    ch: c,
                    esc: c == b'"',
                    carry: true,
                },
                out,
            );
        } else if c == b'$' {
            let e = match b.get(i + 1) {
                Some(b'{') => s[i..].find('}').map_or(n, |p| i + p + 1),
                Some(&d) if is_id_start(d) => id_end(b, i + 1, 0),
                Some(&d)
                    if d.is_ascii_digit()
                        || matches!(d, b'?' | b'#' | b'@' | b'*' | b'!' | b'$' | b'-') =>
                {
                    i + 2
                }
                _ => i + 1,
            };
            push(out, i, e, Tok::Const);
            i = e;
        } else if c == b'<' && b.get(i + 1) == Some(&b'<') && b.get(i + 2) != Some(&b'<') {
            let mut j = i + 2;
            if b.get(j) == Some(&b'-') {
                j += 1;
            }
            while b.get(j).is_some_and(|&d| d == b' ' || d == b'\t') {
                j += 1;
            }
            let q = matches!(b.get(j), Some(b'"' | b'\''));
            if q {
                j += 1;
            }
            let mut e = j;
            while e < n && (b[e].is_ascii_alphanumeric() || matches!(b[e], b'_' | b'.' | b'-')) {
                e += 1;
            }
            if e > j {
                pending = Some(hash(&b[j..e]));
            }
            push(out, i, i + 2, Tok::Punct);
            i += 2;
        } else if c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80 {
            let e = id_end(b, i, 0);
            let w = &s[i..e];
            let tok = if w.bytes().all(|d| d.is_ascii_digit()) {
                Tok::Number
            } else if b.get(e) == Some(&b'=')
                && b.get(e + 1) != Some(&b'=')
                && at_word_start
                && is_id_start(b[i])
            {
                Tok::Key
            } else if KW.contains(&w) {
                Tok::Keyword
            } else if BUILTIN.contains(&w)
                || (b.get(e) == Some(&b'(') && b.get(e + 1) == Some(&b')'))
            {
                Tok::Func
            } else {
                Tok::Plain
            };
            push(out, i, e, tok);
            i = e;
        } else if is_bash_punct(c) {
            push(out, i, i + 1, Tok::Punct);
            i += 1;
        } else {
            i += char_len(s, i);
        }
    }
    if let Some((h, l)) = pending
        && st.kind == Kind::Normal
    {
        st.kind = Kind::Heredoc;
        st.h = h;
        st.hl = l;
    }
}

#[cfg(test)]
mod tests {
    use super::super::util::{t, toks, toks_st};
    use super::super::{Lang, State, Tok};

    #[test]
    fn basics() {
        assert_eq!(
            toks(Lang::Bash, "if [ -n \"$HOME\" ]; then echo ${x} 42 # c"),
            vec![
                t("if", Tok::Keyword),
                t("[", Tok::Punct),
                t("\"$HOME\"", Tok::String),
                t("];", Tok::Punct),
                t("then", Tok::Keyword),
                t("echo", Tok::Func),
                t("${x}", Tok::Const),
                t("42", Tok::Number),
                t("# c", Tok::Comment),
            ]
        );
    }

    #[test]
    fn assignment_vars_and_function_def() {
        assert_eq!(
            toks(Lang::Bash, "FOO=bar run $1 $?"),
            vec![
                t("FOO", Tok::Key),
                t("=", Tok::Punct),
                t("$1", Tok::Const),
                t("$?", Tok::Const)
            ]
        );
        assert_eq!(
            toks(Lang::Bash, "build() {"),
            vec![
                t("build", Tok::Func),
                t("()", Tok::Punct),
                t("{", Tok::Punct)
            ]
        );
    }

    #[test]
    fn heredoc_carry() {
        let mut st = State::default();
        assert_eq!(
            toks_st(Lang::Bash, &mut st, "cat <<-EOF > out"),
            vec![t("<<", Tok::Punct), t(">", Tok::Punct)]
        );
        assert_ne!(st, State::default());
        assert_eq!(
            toks_st(Lang::Bash, &mut st, "if $x # not code"),
            vec![t("if $x # not code", Tok::String)]
        );
        assert_eq!(
            toks_st(Lang::Bash, &mut st, "\tEOF"),
            vec![t("\tEOF", Tok::String)]
        );
        assert_eq!(st, State::default());
        assert_eq!(
            toks_st(Lang::Bash, &mut st, "fi"),
            vec![t("fi", Tok::Keyword)]
        );
    }

    #[test]
    fn quotes_carry() {
        let mut st = State::default();
        assert_eq!(
            toks_st(Lang::Bash, &mut st, "echo 'a"),
            vec![t("echo", Tok::Func), t("'a", Tok::String)]
        );
        assert_eq!(
            toks_st(Lang::Bash, &mut st, "b \\ c'"),
            vec![t("b \\ c'", Tok::String)]
        );
        assert_eq!(st, State::default());
    }
}
