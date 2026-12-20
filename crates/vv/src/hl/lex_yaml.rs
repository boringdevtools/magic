//! YAML lexer (line oriented: keys, lists, scalars, anchors, block scalars).

use super::lang::{Kind, Span, State, Tok};
use super::util::{char_len, push, scan_quoted};

fn is_ws(b: &[u8], i: usize) -> bool {
    matches!(b.get(i), None | Some(b' ' | b'\t'))
}

/// `key:` at `i`: returns (key end, colon index).
fn find_key(s: &str, i: usize) -> Option<(usize, usize)> {
    let b = s.as_bytes();
    let c = *b.get(i)?;
    if c == b'"' || c == b'\'' {
        let (e, closed) = scan_quoted(s, i + 1, c, c == b'"');
        if !closed {
            return None;
        }
        let mut j = e;
        while b.get(j) == Some(&b' ') {
            j += 1;
        }
        return (b.get(j) == Some(&b':') && is_ws(b, j + 1)).then_some((e, j));
    }
    if matches!(
        c,
        b'[' | b']'
            | b'{'
            | b'}'
            | b','
            | b'#'
            | b'&'
            | b'*'
            | b'!'
            | b'|'
            | b'>'
            | b'%'
            | b'@'
            | b'`'
    ) {
        return None;
    }
    let mut j = i;
    while j < b.len() {
        if b[j] == b':' && is_ws(b, j + 1) {
            let mut e = j;
            while e > i && b[e - 1] == b' ' {
                e -= 1;
            }
            return (e > i).then_some((e, j));
        }
        if b[j] == b'#' && j > i && b[j - 1] == b' ' {
            return None;
        }
        j += 1;
    }
    None
}

fn scalar_tok(w: &str) -> Tok {
    if matches!(
        w,
        "true" | "false" | "null" | "~" | "True" | "False" | "Null" | "TRUE" | "FALSE" | "NULL"
    ) {
        Tok::Const
    } else if w
        .parse::<f64>()
        .is_ok_and(|_| w.bytes().any(|c| c.is_ascii_digit()))
        || (w.starts_with("0x") && w.len() > 2 && w[2..].bytes().all(|c| c.is_ascii_hexdigit()))
    {
        Tok::Number
    } else {
        Tok::Plain
    }
}

fn value(st: &mut State, s: &str, mut i: usize, col: usize, out: &mut Vec<Span>) {
    let b = s.as_bytes();
    let n = b.len();
    let mut flow = 0u32;
    while i < n {
        let c = b[i];
        if c == b' ' || c == b'\t' {
            i += 1;
        } else if c == b'#' && (i == 0 || is_ws(b, i - 1)) {
            push(out, i, n, Tok::Comment);
            return;
        } else if c == b'"' || c == b'\'' {
            let (e, _) = scan_quoted(s, i + 1, c, c == b'"');
            push(out, i, e, Tok::String);
            i = e;
        } else if matches!(c, b'&' | b'*' | b'!') {
            let mut e = i + 1;
            while e < n && !matches!(b[e], b' ' | b'\t' | b',' | b']' | b'}') {
                e += 1;
            }
            push(out, i, e, Tok::Const);
            i = e;
        } else if (c == b'|' || c == b'>') && flow == 0 {
            let mut e = i + 1;
            while e < n && (b[e] == b'+' || b[e] == b'-' || b[e].is_ascii_digit()) {
                e += 1;
            }
            push(out, i, e, Tok::Punct);
            st.kind = Kind::YamlBlock;
            st.n = col as u32;
            i = e;
        } else if matches!(c, b'[' | b'{' | b']' | b'}' | b',') {
            match c {
                b'[' | b'{' => flow += 1,
                b']' | b'}' => flow = flow.saturating_sub(1),
                _ => {}
            }
            push(out, i, i + 1, Tok::Punct);
            i += 1;
        } else {
            let mut e = i + char_len(s, i);
            while e < n
                && !(b[e] == b'#' && is_ws(b, e - 1))
                && !(flow > 0 && matches!(b[e], b',' | b']' | b'}'))
            {
                e += 1;
            }
            let mut t = e;
            while t > i && matches!(b[t - 1], b' ' | b'\t') {
                t -= 1;
            }
            push(out, i, t, scalar_tok(&s[i..t]));
            i = e;
        }
    }
}

pub fn lex(st: &mut State, s: &str, out: &mut Vec<Span>) {
    let b = s.as_bytes();
    let n = b.len();
    let indent = b.iter().take_while(|&&c| c == b' ').count();
    if st.kind == Kind::YamlBlock {
        if s.trim().is_empty() {
            return;
        }
        if indent > st.n as usize {
            push(out, indent, n, Tok::String);
            return;
        }
    }
    *st = State::default();
    let mut i = indent;
    if i >= n {
        return;
    }
    if b[i] == b'#' {
        push(out, i, n, Tok::Comment);
        return;
    }
    if indent == 0 && (s.starts_with("---") || s.starts_with("...")) && is_ws(b, 3) {
        push(out, 0, 3, Tok::Punct);
        i = 3;
        while b.get(i) == Some(&b' ') {
            i += 1;
        }
    }
    let mut col = i;
    while i < n && b[i] == b'-' && is_ws(b, i + 1) {
        push(out, i, i + 1, Tok::Punct);
        col = i;
        i += 1;
        while b.get(i) == Some(&b' ') {
            i += 1;
        }
    }
    if let Some((kend, colon)) = find_key(s, i) {
        push(out, i, kend, Tok::Key);
        push(out, colon, colon + 1, Tok::Punct);
        col = i;
        i = colon + 1;
    }
    value(st, s, i, col, out);
}

#[cfg(test)]
mod tests {
    use super::super::util::{t, toks, toks_st};
    use super::super::{Lang, State, Tok};

    #[test]
    fn keys_values_lists() {
        assert_eq!(
            toks(Lang::Yaml, "name: vv # c"),
            vec![
                t("name", Tok::Key),
                t(":", Tok::Punct),
                t("# c", Tok::Comment)
            ]
        );
        assert_eq!(
            toks(Lang::Yaml, "  - port: 8080"),
            vec![
                t("-", Tok::Punct),
                t("port", Tok::Key),
                t(":", Tok::Punct),
                t("8080", Tok::Number)
            ]
        );
        assert_eq!(
            toks(Lang::Yaml, "on: true"),
            vec![t("on", Tok::Key), t(":", Tok::Punct), t("true", Tok::Const)]
        );
        assert_eq!(toks(Lang::Yaml, "- plain item"), vec![t("-", Tok::Punct)]);
        assert_eq!(
            toks(Lang::Yaml, "url: \"http://x\""),
            vec![
                t("url", Tok::Key),
                t(":", Tok::Punct),
                t("\"http://x\"", Tok::String)
            ]
        );
        assert_eq!(
            toks(Lang::Yaml, "url: http://x"),
            vec![t("url", Tok::Key), t(":", Tok::Punct)]
        );
    }

    #[test]
    fn anchors_flow_and_document_marker() {
        assert_eq!(
            toks(Lang::Yaml, "a: &x [1, null]"),
            vec![
                t("a", Tok::Key),
                t(":", Tok::Punct),
                t("&x", Tok::Const),
                t("[", Tok::Punct),
                t("1", Tok::Number),
                t(",", Tok::Punct),
                t("null", Tok::Const),
                t("]", Tok::Punct),
            ]
        );
        assert_eq!(toks(Lang::Yaml, "---"), vec![t("---", Tok::Punct)]);
        assert_eq!(toks(Lang::Yaml, "# top"), vec![t("# top", Tok::Comment)]);
    }

    #[test]
    fn block_scalar_carry() {
        let mut st = State::default();
        assert_eq!(
            toks_st(Lang::Yaml, &mut st, "run: |"),
            vec![t("run", Tok::Key), t(":", Tok::Punct), t("|", Tok::Punct)]
        );
        assert_ne!(st, State::default());
        assert_eq!(
            toks_st(Lang::Yaml, &mut st, "  echo a: b # x"),
            vec![t("echo a: b # x", Tok::String)]
        );
        assert_eq!(toks_st(Lang::Yaml, &mut st, ""), vec![]);
        assert_ne!(st, State::default());
        assert_eq!(
            toks_st(Lang::Yaml, &mut st, "next: 1"),
            vec![t("next", Tok::Key), t(":", Tok::Punct), t("1", Tok::Number)]
        );
        assert_eq!(st, State::default());
    }
}
