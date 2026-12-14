//! Business document numbering patterns (REF formats/business/numbering.ts). Ported: the default
//! patterns, `DEFAULT_NUMBERING`, `format_number`, `parse_number`, `is_valid_pattern`,
//! `series_of`, `next_number`, `find_gaps`. All of numbering.ts.
//!
//! Owner: kh D1 (docs/plans/kh-cli-plan.md section 7).

use std::collections::BTreeSet;

use super::paths::{Series, is_issued_number};

pub const DEFAULT_INVOICE: &str = "RE-{yyyy}-{nnnn}";
pub const DEFAULT_OFFER: &str = "AN-{yyyy}-{nnn}";

/// The TS `DEFAULT_NUMBERING` object.
pub struct DefaultNumbering {
    pub invoice: &'static str,
    pub offer: &'static str,
}

pub const DEFAULT_NUMBERING: DefaultNumbering = DefaultNumbering {
    invoice: DEFAULT_INVOICE,
    offer: DEFAULT_OFFER,
};

/// Credit notes share the invoice series, so the numbers stay gap-free per series.
pub fn series_of(kind: &str) -> Series {
    if kind == "offer" {
        Series::Offer
    } else {
        Series::Invoice
    }
}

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

fn sequences_of(pattern: &str, year: u32, existing: &[&str]) -> Vec<u64> {
    existing
        .iter()
        .filter_map(|n| parse_number(pattern, n))
        .filter(|(y, _)| *y == year)
        .map(|(_, s)| s)
        .collect()
}

/// Highest number of that year plus one; other years and foreign formats are ignored.
pub fn next_number(pattern: &str, year: u32, existing: &[&str]) -> String {
    let max = sequences_of(pattern, year, existing)
        .into_iter()
        .max()
        .unwrap_or(0);
    format_number(pattern, year, max + 1)
}

/// Sequence numbers missing between 1 and the highest one of that year.
pub fn find_gaps(pattern: &str, year: u32, existing: &[&str]) -> Vec<u64> {
    find_gaps_limited(pattern, year, existing, usize::MAX).0
}

/// The first `limit` gaps and the total number of gaps, without materialising the range.
pub fn find_gaps_limited(
    pattern: &str,
    year: u32,
    existing: &[&str],
    limit: usize,
) -> (Vec<u64>, u64) {
    let seqs: BTreeSet<u64> = sequences_of(pattern, year, existing).into_iter().collect();
    let mut out = Vec::new();
    let mut total = 0u64;
    let mut next = 1u64;
    for &s in seqs.range(1..) {
        if s > next {
            total += s - next;
            let mut g = next;
            while g < s && out.len() < limit {
                out.push(g);
                g += 1;
            }
        }
        next = s + 1;
    }
    (out, total)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RE: &str = DEFAULT_NUMBERING.invoice;

    #[test]
    fn takes_highest_plus_one_per_year() {
        assert_eq!(
            next_number(RE, 2026, &["RE-2026-0001", "RE-2026-0002"]),
            "RE-2026-0003"
        );
        assert_eq!(next_number(RE, 2027, &["RE-2026-0042"]), "RE-2027-0001");
        assert_eq!(next_number(RE, 2026, &[]), "RE-2026-0001");
        assert_eq!(
            next_number(RE, 2026, &["RE-2026-42", "RE-2026-0001"]),
            "RE-2026-0043"
        );
        assert_eq!(
            next_number(RE, 2026, &["RE-2026-0001", "RE-2026-0005"]),
            "RE-2026-0006"
        );
    }

    #[test]
    fn finds_gaps_between_1_and_the_maximum() {
        assert_eq!(find_gaps(RE, 2026, &["RE-2026-0001", "RE-2026-0003"]), [2]);
        assert_eq!(
            find_gaps(RE, 2026, &["RE-2026-0003", "RE-2025-0009"]),
            [1, 2]
        );
        assert!(find_gaps(RE, 2026, &[]).is_empty());
    }

    #[test]
    fn huge_numbers_do_not_build_the_whole_range() {
        let (first, total) = find_gaps_limited(RE, 2026, &["RE-2026-0001", "RE-2026-20260001"], 20);
        assert_eq!(first.len(), 20);
        assert_eq!(first[0], 2);
        assert_eq!(total, 20_259_999);
    }

    #[test]
    fn credit_notes_are_in_the_invoice_series() {
        assert_eq!(series_of("credit-note"), Series::Invoice);
        assert_eq!(series_of("invoice"), Series::Invoice);
        assert_eq!(series_of("offer"), Series::Offer);
    }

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
