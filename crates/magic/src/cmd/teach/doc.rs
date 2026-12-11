//! Doc schema 1: parse and lint (caps, charset, names, `TODO`, undeclared vars). Pure.

use anyhow::{Result, bail};

use super::types::{Doc, Issue};

/// The string rule shared by docs and overlays: single line, ≤ 300 bytes, no control, bidi or
/// zero-width characters. `None` = fine, else the reason (never the value).
pub fn string_problem(s: &str) -> Option<&'static str> {
    if s.len() > 300 {
        return Some("longer than 300 bytes");
    }
    if s.contains('\n') || s.contains('\r') {
        return Some("not a single line");
    }
    for c in s.chars() {
        if c.is_control() {
            return Some("control character");
        }
        if matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}')
        {
            return Some("bidi control character");
        }
        if matches!(c, '\u{200B}'..='\u{200D}' | '\u{2060}' | '\u{FEFF}') {
            return Some("zero-width character");
        }
    }
    None
}

/// Deserialize a doc; `schema > 1` = error "update magic". Does not lint.
pub fn parse(_text: &str) -> Result<Doc> {
    bail!("todo")
}

/// Every rule of the plan's "Data formats" table; `stem` = the file stem the name must equal.
pub fn lint(_text: &str, _stem: &str) -> Vec<Issue> {
    vec![Issue::error("todo")]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn string_rule() {
        assert_eq!(string_problem("ok `x` {{y}}"), None);
        assert!(string_problem(&"a".repeat(301)).is_some());
        assert_eq!(string_problem(&"a".repeat(300)), None);
        assert!(string_problem("a\nb").is_some());
        assert!(string_problem("a\tb").is_some());
        assert!(string_problem("a\u{202E}b").is_some());
        assert!(string_problem("a\u{200B}b").is_some());
    }
}
