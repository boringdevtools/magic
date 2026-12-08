//! Masked preview of env text: values become a fixed-width run of dots, so
//! neither the value nor its length shows on screen. Conservative: every line
//! is masked except blanks, comments, `source`/`.` lines and bare control
//! keywords; assignments keep their `NAME=` prefix; anything inside an open
//! quote, heredoc or backslash continuation is masked completely.

const MASK: &str = "••••••••";

const KEYWORDS: &[&str] = &[
    "if", "then", "else", "elif", "fi", "for", "do", "done", "case", "esac", "while", "until", "{",
    "}",
];

/// Words that may precede `NAME=` in an assignment line.
const PREFIX_WORDS: &[&str] = &["export", "declare", "typeset", "readonly", "local", "set"];

#[derive(Clone, PartialEq, Eq)]
enum State {
    Code,
    Single,
    Double,
    Heredoc { delim: String, strip_tabs: bool },
    Continued,
}

/// Masks a whole buffer; the result has one line per input line.
pub fn mask_lines(lines: &[&str]) -> Vec<String> {
    let mut state = State::Code;
    let mut out = Vec::with_capacity(lines.len());
    for line in lines {
        let (shown, next) = mask_one(line, &state);
        out.push(shown);
        state = next;
    }
    out
}

fn mask_one(line: &str, state: &State) -> (String, State) {
    if let State::Heredoc { delim, strip_tabs } = state {
        let t = if *strip_tabs {
            line.trim_start_matches('\t')
        } else {
            line
        };
        return if t == delim {
            (line.to_string(), State::Code)
        } else {
            (MASK.to_string(), state.clone())
        };
    }
    let inside = *state != State::Code;
    let (next, heredoc) = scan(line, state.clone());
    let next = match heredoc {
        Some((delim, strip_tabs)) if next == State::Code => State::Heredoc { delim, strip_tabs },
        _ => next,
    };
    if inside {
        return (MASK.to_string(), next);
    }
    let t = line.trim();
    if t.is_empty()
        || t.starts_with('#')
        || t.starts_with("source ")
        || t.starts_with(". ")
        || KEYWORDS.contains(&t)
    {
        return (line.to_string(), next);
    }
    let shown = match assignment_end(line) {
        Some(end) if end < line.len() => format!("{}{MASK}", &line[..end]),
        Some(_) => line.to_string(),
        None => MASK.to_string(),
    };
    (shown, next)
}

/// Byte index just after the `=` of the first `NAME=` when only assignment
/// prefix words come before it.
fn assignment_end(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut i = 0;
    loop {
        while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t' || bytes[i] == b';') {
            i += 1;
        }
        let start = i;
        while i < bytes.len() && !matches!(bytes[i], b' ' | b'\t' | b';' | b'=') {
            i += 1;
        }
        let word = &line[start..i];
        if i < bytes.len() && bytes[i] == b'=' {
            let ident = !word.is_empty()
                && !word.starts_with(|c: char| c.is_ascii_digit())
                && word.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            return ident.then_some(i + 1);
        }
        if !(PREFIX_WORDS.contains(&word) || (word.starts_with('-') && word.len() > 1)) {
            return None;
        }
        if i >= bytes.len() {
            return None;
        }
    }
}

/// Follows quotes, continuations and heredoc openers through one line.
fn scan(line: &str, mut state: State) -> (State, Option<(String, bool)>) {
    let chars: Vec<char> = line.chars().collect();
    let mut heredoc = None;
    let mut i = 0;
    if state == State::Continued {
        state = State::Code;
    }
    while i < chars.len() {
        let c = chars[i];
        match state {
            State::Single => {
                if c == '\'' {
                    state = State::Code;
                }
            }
            State::Double => {
                if c == '\\' {
                    i += 1;
                } else if c == '"' {
                    state = State::Code;
                }
            }
            _ => match c {
                '\\' => {
                    if i + 1 == chars.len() {
                        return (State::Continued, heredoc);
                    }
                    i += 1;
                }
                '\'' => state = State::Single,
                '"' => state = State::Double,
                '#' if i == 0 || chars[i - 1].is_whitespace() => break,
                '<' if chars.get(i + 1) == Some(&'<') && chars.get(i + 2) != Some(&'<') => {
                    let mut j = i + 2;
                    let strip = chars.get(j) == Some(&'-');
                    if strip {
                        j += 1;
                    }
                    while chars.get(j).is_some_and(|c| c.is_whitespace()) {
                        j += 1;
                    }
                    let word: String = chars[j..]
                        .iter()
                        .skip_while(|c| **c == '\'' || **c == '"' || **c == '\\')
                        .take_while(|c| !c.is_whitespace() && !"'\";|&)".contains(**c))
                        .collect();
                    if !word.is_empty() {
                        heredoc = Some((word, strip));
                    }
                    i += 1;
                }
                _ => {}
            },
        }
        i += 1;
    }
    (state, heredoc)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(lines: &[&str]) -> Vec<String> {
        mask_lines(lines)
    }

    #[test]
    fn masks_assignments_keeping_prefix() {
        assert_eq!(m(&["export A=secret"]), ["export A=••••••••"]);
        assert_eq!(m(&["A='x y'"]), ["A=••••••••"]);
        assert_eq!(m(&["  export B=\"q\""]), ["  export B=••••••••"]);
        assert_eq!(m(&["export\tC=1"]), ["export\tC=••••••••"]);
        assert_eq!(m(&["declare -x D=1"]), ["declare -x D=••••••••"]);
        assert_eq!(m(&["readonly E=1"]), ["readonly E=••••••••"]);
        assert_eq!(m(&["set -a; F=1"]), ["set -a; F=••••••••"]);
    }

    #[test]
    fn leaves_only_harmless_lines() {
        for l in ["# c", "source x", ". ./x", "", "  ", "fi", "  done", "A="] {
            assert_eq!(m(&[l]), [l]);
        }
    }

    #[test]
    fn masks_commands_and_odd_forms() {
        for l in [
            "echo hi",
            "echo secret a=b",
            "curl -H 'Authorization: x'",
            "if [ -f x ]; then",
            "A=1 B=2 cmd",
        ] {
            let out = m(&[l]);
            assert!(
                !out[0].contains("secret") && !out[0].contains("curl"),
                "{l}"
            );
        }
        assert_eq!(m(&["echo hi"]), [MASK]);
        assert_eq!(m(&["echo secret a=b"]), [MASK]);
    }

    #[test]
    fn open_quote_masks_following_lines() {
        let out = m(&["A='line1", "line2 secret", "end'", "B=2"]);
        assert_eq!(out, ["A=••••••••", MASK, MASK, "B=••••••••"]);
        let out = m(&["A=\"x", "TOKEN=abc", "\"", "# ok"]);
        assert_eq!(out, ["A=••••••••", MASK, MASK, "# ok"]);
    }

    #[test]
    fn heredoc_masks_body() {
        let out = m(&[
            "cat <<EOF",
            "KEY=secret",
            "# not a comment",
            "EOF",
            "# done",
        ]);
        assert_eq!(out, [MASK, MASK, MASK, "EOF", "# done"]);
        let out = m(&["cat <<-'X'", "\tsecret", "\tX", "echo"]);
        assert_eq!(out, [MASK, MASK, "\tX", MASK]);
    }

    #[test]
    fn continuation_masks_next_line() {
        let out = m(&["A=abc\\", "def secret", "# c"]);
        assert_eq!(out, ["A=••••••••", MASK, "# c"]);
    }

    #[test]
    fn fixed_width() {
        assert_eq!(m(&["A=1"]), m(&["A=averylongsecretvalue"]));
    }
}
