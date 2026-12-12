//! Business document numbering patterns (REF formats/business/numbering.ts). Ported: the default
//! patterns, `format_number`, `parse_number`, `is_valid_pattern`. Not ported (issue.ts only):
//! `seriesOf`, `nextNumber`, `findGaps`.
//!
//! Owner: T4.5 (docs/plans/palette-3-plan.md).

use super::paths::is_issued_number;

pub const DEFAULT_INVOICE: &str = "RE-{yyyy}-{nnnn}";
pub const DEFAULT_OFFER: &str = "AN-{yyyy}-{nnn}";

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Lit(String),
    Year,
    /// A sequence placeholder `{n…}` with its token length (`{nnnn}` = 6).
    Seq(usize),
}

/// Splits a pattern at `{yyyy}` and `{n+}` placeholders (the TS `PLACEHOLDER` regex).
fn tokens(pattern: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut lit = String::new();
    let mut rest = pattern;
    while let Some(c) = rest.chars().next() {
        let token = if let Some(r) = rest.strip_prefix("{yyyy}") {
            Some((Token::Year, r))
        } else if let Some(after) = rest.strip_prefix("{n") {
            let extra = after.bytes().take_while(|b| *b == b'n').count();
            after[extra..]
                .strip_prefix('}')
                .map(|r| (Token::Seq(extra + 3), r))
        } else {
            None
        };
        match token {
            Some((t, r)) => {
                if !lit.is_empty() {
                    out.push(Token::Lit(std::mem::take(&mut lit)));
                }
                out.push(t);
                rest = r;
            }
            None => {
                lit.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    if !lit.is_empty() {
        out.push(Token::Lit(lit));
    }
    out
}

/// Fills the placeholders: the year to 4 digits, the sequence to the token's width (a minimum).
pub fn format_number(pattern: &str, year: u32, seq: u64) -> String {
    tokens(pattern)
        .into_iter()
        .map(|t| match t {
            Token::Lit(s) => s,
            Token::Year => format!("{year:04}"),
            Token::Seq(len) => format!("{seq:0width$}", width = len - 2),
        })
        .collect()
}

/// Backtracking match of `tokens` against `text`; pushes the captured digit runs in order.
fn matches(tokens: &[Token], text: &str, caps: &mut Vec<(bool, String)>) -> bool {
    let Some((first, rest)) = tokens.split_first() else {
        return text.is_empty();
    };
    match first {
        Token::Lit(s) => text
            .strip_prefix(s.as_str())
            .is_some_and(|t| matches(rest, t, caps)),
        Token::Year => {
            let b = text.as_bytes();
            if b.len() >= 4 && b[..4].iter().all(u8::is_ascii_digit) {
                caps.push((true, text[..4].to_string()));
                if matches(rest, &text[4..], caps) {
                    return true;
                }
                caps.pop();
            }
            false
        }
        Token::Seq(_) => {
            let run = text.bytes().take_while(u8::is_ascii_digit).count();
            for n in (1..=run).rev() {
                caps.push((false, text[..n].to_string()));
                if matches(rest, &text[n..], caps) {
                    return true;
                }
                caps.pop();
            }
            false
        }
    }
}

/// Accepts any width: the width is a minimum for formatting only, so `RE-2026-42` counts as 42.
pub fn parse_number(pattern: &str, number: &str) -> Option<(u32, u64)> {
    let mut caps = Vec::new();
    if !matches(&tokens(pattern), number, &mut caps) {
        return None;
    }
    let year = caps.iter().find(|(is_year, _)| *is_year)?.1.parse().ok()?;
    let seq: u64 = caps.iter().find(|(is_year, _)| !*is_year)?.1.parse().ok()?;
    // `Number.isSafeInteger` in the TS original.
    (seq <= 9_007_199_254_740_991).then_some((year, seq))
}

/// Exactly one `{yyyy}` and one `{n…}`; literal text only `[A-Za-z0-9_-]`, so every number is a
/// valid issued file name.
pub fn is_valid_pattern(pattern: &str) -> bool {
    let toks = tokens(pattern);
    let years = toks.iter().filter(|t| **t == Token::Year).count();
    let seqs = toks.iter().filter(|t| matches!(t, Token::Seq(_))).count();
    let literal_ok = toks.iter().all(|t| match t {
        Token::Lit(s) => s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'),
        _ => true,
    });
    years == 1 && seqs == 1 && literal_ok && is_issued_number(&format_number(pattern, 2026, 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_with_a_minimum_width_and_grows_past_it() {
        assert_eq!(format_number(DEFAULT_INVOICE, 2026, 42), "RE-2026-0042");
        assert_eq!(format_number(DEFAULT_OFFER, 2026, 1234), "AN-2026-1234");
    }

    #[test]
    fn parses_its_own_output_and_rejects_other_formats() {
        assert_eq!(
            parse_number(DEFAULT_INVOICE, "RE-2026-0042"),
            Some((2026, 42))
        );
        assert_eq!(parse_number(DEFAULT_INVOICE, "AN-2026-001"), None);
        assert_eq!(
            parse_number(DEFAULT_INVOICE, "RE-2026-42"),
            Some((2026, 42))
        );
        assert_eq!(parse_number("{nnn}/{yyyy}", "007/2026"), Some((2026, 7)));
    }

    #[test]
    fn parse_backtracks_like_the_regex() {
        // `(\d+)(\d{4})`: the sequence gives back four digits to the year.
        assert_eq!(parse_number("{n}{yyyy}", "72026"), Some((2026, 7)));
        assert_eq!(parse_number("RE-{yyyy}-{n}", "RE-2026-"), None);
        assert_eq!(
            parse_number("RE-{yyyy}", "RE-2026"),
            None,
            "no sequence placeholder"
        );
    }

    #[test]
    fn accepts_only_patterns_with_one_year_and_one_sequence() {
        assert!(is_valid_pattern(DEFAULT_INVOICE));
        for bad in [
            "RE-{nnnn}",
            "RE-{yyyy}",
            "{yyyy}-{yyyy}-{nnn}",
            "{yyyy}-{n}-{nn}",
        ] {
            assert!(!is_valid_pattern(bad), "{bad}");
        }
    }

    #[test]
    fn rejects_patterns_whose_numbers_are_not_valid_issued_file_names() {
        for p in [
            "RE.{yyyy}.{nnnn}",
            "RE {yyyy} {nnnn}",
            "{yyyy}/{nnnn}",
            "-{yyyy}-{nnnn}",
        ] {
            assert!(!is_valid_pattern(p), "{p}");
        }
        for p in [DEFAULT_INVOICE, DEFAULT_OFFER, "R_{yyyy}{nnnnn}"] {
            assert!(is_valid_pattern(p), "{p}");
        }
    }
}
