//! Helpers shared by the lexers.

use super::lang::{Kind, Span, State, Tok};

pub fn push(out: &mut Vec<Span>, start: usize, end: usize, tok: Tok) {
    if start >= end || tok == Tok::Plain {
        return;
    }
    if let Some(l) = out.last_mut()
        && l.end == start
        && l.tok == tok
    {
        l.end = end;
        return;
    }
    out.push(Span { start, end, tok });
}

/// Length in bytes of the char at `i` (`i` must be a char boundary).
pub fn char_len(s: &str, i: usize) -> usize {
    s[i..].chars().next().map_or(1, char::len_utf8)
}

pub fn is_id_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_' || c >= 0x80
}

/// End of an identifier run; `extra` is one more allowed byte (or 0).
pub fn id_end(b: &[u8], mut i: usize, extra: u8) -> usize {
    while i < b.len()
        && (b[i].is_ascii_alphanumeric()
            || b[i] == b'_'
            || b[i] >= 0x80
            || (extra != 0 && b[i] == extra))
    {
        i += 1;
    }
    i
}

/// End of a number starting at `i` (a digit): digits, letters, `_`, `.digit`, exponent sign.
pub fn num_end(b: &[u8], start: usize) -> usize {
    let hex = b.get(start) == Some(&b'0') && matches!(b.get(start + 1), Some(b'x' | b'X'));
    let mut i = start;
    while i < b.len() {
        let c = b[i];
        let next_digit = b.get(i + 1).is_some_and(u8::is_ascii_digit);
        let exp_sign = (c == b'+' || c == b'-')
            && !hex
            && i > start
            && matches!(b[i - 1], b'e' | b'E')
            && next_digit;
        if c.is_ascii_alphanumeric() || c == b'_' || (c == b'.' && next_digit) || exp_sign {
            i += 1;
        } else {
            break;
        }
    }
    i
}

/// Is the next non-blank byte at or after `i` a `(`?
pub fn call_next(b: &[u8], mut i: usize) -> bool {
    while i < b.len() && (b[i] == b' ' || b[i] == b'\t') {
        i += 1;
    }
    b.get(i) == Some(&b'(')
}

pub fn is_punct(c: u8) -> bool {
    matches!(
        c,
        b'{' | b'}'
            | b'('
            | b')'
            | b'['
            | b']'
            | b';'
            | b','
            | b'.'
            | b':'
            | b'<'
            | b'>'
            | b'='
            | b'+'
            | b'-'
            | b'*'
            | b'/'
            | b'%'
            | b'&'
            | b'|'
            | b'^'
            | b'!'
            | b'?'
            | b'~'
            | b'@'
    )
}

/// Scan a quoted string body from `from`; returns (end, closed).
pub fn scan_quoted(s: &str, from: usize, ch: u8, esc: bool) -> (usize, bool) {
    let b = s.as_bytes();
    let mut i = from;
    while i < b.len() {
        let c = b[i];
        if esc && c == b'\\' {
            i += 1;
            if i < b.len() {
                i += char_len(s, i);
            }
            continue;
        }
        i += 1;
        if c == ch {
            return (i, true);
        }
    }
    (b.len(), false)
}

/// Block comment scanner. `start` = span start, `from` = scan start; the
/// caller set `st.kind = Block` and `st.n` (depth, 1 when opening).
pub fn block(
    st: &mut State,
    s: &str,
    start: usize,
    from: usize,
    nested: bool,
    out: &mut Vec<Span>,
) -> usize {
    let b = s.as_bytes();
    let mut i = from;
    while i < b.len() {
        if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
            i += 2;
            st.n = st.n.saturating_sub(1);
            if st.n == 0 {
                st.kind = Kind::Normal;
                push(out, start, i, Tok::Comment);
                return i;
            }
        } else if nested && b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
            i += 2;
            st.n += 1;
        } else {
            i += 1;
        }
    }
    push(out, start, b.len(), Tok::Comment);
    b.len()
}

#[derive(Clone, Copy)]
pub struct Quote {
    pub ch: u8,
    pub esc: bool,
    /// An unterminated string continues on the next line.
    pub carry: bool,
}

/// String scanner from `from` (after the opening quote); span starts at `start`.
pub fn quote(
    st: &mut State,
    s: &str,
    start: usize,
    from: usize,
    q: Quote,
    out: &mut Vec<Span>,
) -> usize {
    let (end, closed) = scan_quoted(s, from, q.ch, q.esc);
    push(out, start, end, Tok::String);
    if closed || !q.carry {
        st.kind = Kind::Normal;
        st.n = 0;
    } else {
        st.kind = Kind::Str;
        st.n = u32::from(q.ch);
    }
    end
}

#[cfg(test)]
pub fn toks(lang: super::Lang, text: &str) -> Vec<(String, Tok)> {
    let mut st = State::default();
    toks_st(lang, &mut st, text)
}

#[cfg(test)]
pub fn toks_st(lang: super::Lang, st: &mut State, text: &str) -> Vec<(String, Tok)> {
    super::line(lang, st, text)
        .iter()
        .map(|s| (text[s.start..s.end].to_string(), s.tok))
        .collect()
}

#[cfg(test)]
pub fn t(s: &str, tok: Tok) -> (String, Tok) {
    (s.to_string(), tok)
}
