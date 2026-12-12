//! Bytes -> tokens with spans (T3). Quote, `$(…)`, `${…}` and here-doc state; the parser, completion
//! and `incomplete` share it. Spans are byte offsets; gaps between tokens are only blanks or `\`+newline.

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Kind {
    /// Raw word text, quotes included (`a"b c"`).
    Word,
    /// Operator (`|`, `&&`, `2>&1`, `<<`, `(` …); io-number digits are part of it.
    Op,
    Newline,
    Comment,
    /// Here-doc body, up to and including the delimiter line (without its newline).
    Body,
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub struct Tok {
    pub kind: Kind,
    pub start: usize,
    pub end: usize,
}

/// Why the input ends inside a construct.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Open {
    Quote(u8),
    Subst,
    Brace,
    Escape,
    Heredoc,
}

#[derive(Debug, PartialEq)]
pub struct Lexed {
    pub toks: Vec<Tok>,
    pub open: Option<Open>,
}

impl Tok {
    pub fn text<'a>(&self, src: &'a str) -> &'a str {
        &src[self.start..self.end]
    }
}

const OPS: [&str; 24] = [
    "(", ")", "&&", "&>>", "&>", "&", "||", "|&", "|", ";;", ";&", ";", "<<<", "<<-", "<<", "<(",
    "<&", "<>", "<", ">>", ">&", ">(", ">|", ">",
];

fn is_break(c: u8) -> bool {
    matches!(
        c,
        b' ' | b'\t' | b'\n' | b';' | b'&' | b'|' | b'<' | b'>' | b'(' | b')'
    )
}

/// Length of the UTF-8 char starting at `i` (1 past the end).
fn clen(b: &[u8], i: usize) -> usize {
    match b.get(i) {
        Some(c) if *c >= 0xF0 => 4,
        Some(c) if *c >= 0xE0 => 3,
        Some(c) if *c >= 0xC0 => 2,
        _ => 1,
    }
    .min(b.len().saturating_sub(i).max(1))
}

/// Skips `\x` at `i`; `Err` when `\` is the last byte.
fn escape(b: &[u8], i: usize) -> Result<usize, Open> {
    if i + 1 >= b.len() {
        Err(Open::Escape)
    } else {
        Ok(i + 1 + clen(b, i + 1))
    }
}

/// `i` is just after the opening quote; returns the index after the closing one.
pub fn scan_single(b: &[u8], i: usize) -> Result<usize, Open> {
    b[i..]
        .iter()
        .position(|&c| c == b'\'')
        .map(|p| i + p + 1)
        .ok_or(Open::Quote(b'\''))
}

pub fn scan_back(b: &[u8], mut i: usize) -> Result<usize, Open> {
    while i < b.len() {
        match b[i] {
            b'\\' => i = escape(b, i)?,
            b'`' => return Ok(i + 1),
            _ => i += 1,
        }
    }
    Err(Open::Quote(b'`'))
}

pub fn scan_double(b: &[u8], mut i: usize) -> Result<usize, Open> {
    while i < b.len() {
        match b[i] {
            b'\\' => i = escape(b, i)?,
            b'"' => return Ok(i + 1),
            b'$' => i = scan_dollar(b, i)?,
            b'`' => i = scan_back(b, i + 1)?,
            _ => i += 1,
        }
    }
    Err(Open::Quote(b'"'))
}

/// At `$`: skips `$(…)` / `${…}` as a whole, else just the `$`.
pub fn scan_dollar(b: &[u8], i: usize) -> Result<usize, Open> {
    match b.get(i + 1) {
        Some(b'(') => scan_nested(b, i + 2, b'(', b')', Open::Subst),
        Some(b'{') => scan_nested(b, i + 2, b'{', b'}', Open::Brace),
        _ => Ok(i + 1),
    }
}

/// `i` is just after the opener; returns the index after the matching closer.
pub fn scan_nested(b: &[u8], mut i: usize, open: u8, close: u8, err: Open) -> Result<usize, Open> {
    let mut depth = 1;
    while i < b.len() {
        let c = b[i];
        let word_start = matches!(b[i - 1], b' ' | b'\t' | b'\n' | b';' | b'|' | b'&' | b'(');
        i = match c {
            b'#' if open == b'(' && word_start => b[i..]
                .iter()
                .position(|&c| c == b'\n')
                .map_or(b.len(), |p| i + p),
            b'\\' => escape(b, i)?,
            b'\'' => scan_single(b, i + 1)?,
            b'"' => scan_double(b, i + 1)?,
            b'`' => scan_back(b, i + 1)?,
            b'$' => scan_dollar(b, i)?,
            _ => i + 1,
        };
        if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                return Ok(i);
            }
        }
    }
    Err(err)
}

fn scan_word(b: &[u8], mut i: usize) -> Result<usize, Open> {
    while i < b.len() && !is_break(b[i]) {
        i = match b[i] {
            b'\\' => escape(b, i)?,
            b'\'' => scan_single(b, i + 1)?,
            b'"' => scan_double(b, i + 1)?,
            b'`' => scan_back(b, i + 1)?,
            b'$' => scan_dollar(b, i)?,
            _ => i + 1,
        };
    }
    Ok(i)
}

fn scan_op(b: &[u8], i: usize) -> usize {
    let mut j = i + b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
    let op = OPS
        .iter()
        .find(|o| b[j..].starts_with(o.as_bytes()))
        .expect("caller checked");
    j += op.len();
    if op.ends_with('&') && matches!(op.as_bytes()[0], b'<' | b'>') {
        j += b[j..]
            .iter()
            .take_while(|c| c.is_ascii_digit() || **c == b'-')
            .count();
    }
    j
}

/// Here-doc delimiter text: quotes and backslashes removed.
fn delim(raw: &str) -> String {
    raw.chars()
        .filter(|c| !matches!(c, '\'' | '"' | '\\'))
        .collect()
}

/// Reads here-doc bodies after a newline at `i`; returns the end of the last delimiter line.
fn bodies(src: &str, mut i: usize, pending: &mut Vec<(String, bool)>) -> (usize, bool) {
    while !pending.is_empty() {
        let (d, strip) = pending.remove(0);
        loop {
            if i >= src.len() {
                return (src.len(), false);
            }
            let end = src[i..].find('\n').map_or(src.len(), |p| i + p);
            let line = &src[i..end];
            let line = if strip {
                line.trim_start_matches('\t')
            } else {
                line
            };
            let done = line == d;
            i = if done || end == src.len() {
                end
            } else {
                end + 1
            };
            if done {
                break;
            }
        }
    }
    (i, true)
}

pub fn lex(src: &str) -> Lexed {
    let b = src.as_bytes();
    let (mut toks, mut i) = (Vec::new(), 0);
    let mut pending: Vec<(String, bool)> = Vec::new();
    let mut want_delim: Option<bool> = None;
    let push = |toks: &mut Vec<Tok>, kind, start, end| toks.push(Tok { kind, start, end });
    while i < b.len() {
        let c = b[i];
        if c == b' ' || c == b'\t' {
            i += 1;
        } else if c == b'\\' && b.get(i + 1) == Some(&b'\n') {
            i += 2;
        } else if c == b'\n' {
            push(&mut toks, Kind::Newline, i, i + 1);
            i += 1;
            if !pending.is_empty() {
                let (end, closed) = bodies(src, i, &mut pending);
                if end > i {
                    push(&mut toks, Kind::Body, i, end);
                }
                i = end;
                if !closed {
                    return Lexed {
                        toks,
                        open: Some(Open::Heredoc),
                    };
                }
            }
        } else if c == b'#' {
            let end = src[i..].find('\n').map_or(src.len(), |p| i + p);
            push(&mut toks, Kind::Comment, i, end);
            i = end;
        } else if is_break(c) || {
            let d = b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
            d > 0 && matches!(b.get(i + d), Some(b'<' | b'>'))
        } {
            let end = scan_op(b, i);
            let op = &src[i..end];
            if (op.ends_with("<<") && !op.ends_with("<<<")) || op.ends_with("<<-") {
                want_delim = Some(op.ends_with('-'));
            }
            push(&mut toks, Kind::Op, i, end);
            i = end;
        } else {
            match scan_word(b, i) {
                Ok(end) => {
                    if let Some(strip) = want_delim.take() {
                        pending.push((delim(&src[i..end]), strip));
                    }
                    push(&mut toks, Kind::Word, i, end);
                    i = end;
                }
                Err(open) => {
                    push(&mut toks, Kind::Word, i, src.len());
                    return Lexed {
                        toks,
                        open: Some(open),
                    };
                }
            }
        }
    }
    let open = (!pending.is_empty()).then_some(Open::Heredoc);
    Lexed { toks, open }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<(Kind, &str)> {
        lex(src)
            .toks
            .iter()
            .map(|t| (t.kind, t.text(src)))
            .collect()
    }

    #[test]
    fn lex_words_and_ops() {
        use Kind::*;
        assert_eq!(
            kinds("a|b&&c 2>&1 >&2 3>x <<<w"),
            vec![
                (Word, "a"),
                (Op, "|"),
                (Word, "b"),
                (Op, "&&"),
                (Word, "c"),
                (Op, "2>&1"),
                (Op, ">&2"),
                (Op, "3>"),
                (Word, "x"),
                (Op, "<<<"),
                (Word, "w")
            ]
        );
        assert_eq!(
            kinds("echo a#b # c"),
            vec![(Word, "echo"), (Word, "a#b"), (Comment, "# c")]
        );
        assert_eq!(
            kinds(r#"x "a b$(c "d)")" e"#),
            vec![(Word, r#"x"#), (Word, r#""a b$(c "d)")""#), (Word, "e")]
        );
        assert_eq!(
            kinds("f() 12a"),
            vec![(Word, "f"), (Op, "("), (Op, ")"), (Word, "12a")]
        );
    }

    #[test]
    fn lex_open_states() {
        assert_eq!(lex("echo \"open").open, Some(Open::Quote(b'"')));
        assert_eq!(lex("echo 'x").open, Some(Open::Quote(b'\'')));
        assert_eq!(lex("echo $(a").open, Some(Open::Subst));
        assert_eq!(lex("echo ${a").open, Some(Open::Brace));
        assert_eq!(lex("echo a\\").open, Some(Open::Escape));
        assert_eq!(lex("echo a\\\nb").open, None);
        assert_eq!(lex("é 'ü'").open, None);
    }

    #[test]
    fn lex_heredoc() {
        let src = "cat <<EOF\nx\nEOF";
        assert_eq!(lex(src).open, None);
        assert_eq!(kinds(src).last(), Some(&(Kind::Body, "x\nEOF")));
        assert_eq!(lex("cat <<EOF\nx\n").open, Some(Open::Heredoc));
        assert_eq!(lex("cat <<EOF").open, Some(Open::Heredoc));
        assert_eq!(lex("cat <<-'E'\n\tx\n\tE\necho").open, None);
        assert_eq!(lex("cat <<<EOF").open, None);
    }
}
