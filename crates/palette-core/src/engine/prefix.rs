//! Engine: prefix parse (`>l` vs `>le`, `?`). REF `command-palette.ts` `modePrefix`, `isShadowing`.
//!
//! `>p rest` enters the mode with prefix `p` as soon as `p` is typed. When a longer prefix starts
//! with `p` (`>l` while `>le` exists) it still enters, glued: a space then starts the filter, any
//! other character goes back to the main search with `>l<char>`. `?` at the start opens the help.

/// Typed before a mode's prefix.
pub const MODE_MARK: char = '>';
/// Typed at the start of the input, opens the help.
pub const HELP_PREFIX: char = '?';

/// What the typed text switches into.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Parsed<'a> {
    /// A prefix from the list and the rest of the input (leading space dropped). `glued`: typed
    /// alone while a longer prefix starts with it (`>l` beside `>le`).
    Mode {
        prefix: &'a str,
        rest: &'a str,
        glued: bool,
    },
    /// `?` and the rest, leading whitespace trimmed.
    Help { rest: &'a str },
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Whether a longer prefix starts with `prefix`.
pub fn is_shadowing(prefix: &str, prefixes: &[&str]) -> bool {
    prefixes
        .iter()
        .any(|p| *p != prefix && p.starts_with(prefix))
}

/// `>(\w+)(\s+|$)` with a known prefix (glued when shadowed and alone); else `?`.
pub fn parse<'a>(text: &'a str, prefixes: &[&'a str]) -> Option<Parsed<'a>> {
    if let Some(rest) = text.strip_prefix(HELP_PREFIX) {
        return Some(Parsed::Help {
            rest: rest.trim_start(),
        });
    }
    let body = text.strip_prefix(MODE_MARK)?;
    let end = body.find(|c: char| !is_word(c)).unwrap_or(body.len());
    if end == 0 {
        return None;
    }
    let (word, after) = body.split_at(end);
    let rest = after.trim_start();
    let spaced = rest.len() != after.len();
    if !after.is_empty() && !spaced {
        return None;
    }
    let prefix = *prefixes.iter().find(|p| **p == word)?;
    Some(Parsed::Mode {
        prefix,
        rest,
        glued: !spaced && is_shadowing(prefix, prefixes),
    })
}

/// `>l` (or `>le`) typed alone while it only waits for a space: the prefix it would enter.
pub fn waiting<'a>(text: &str, prefixes: &[&'a str]) -> Option<&'a str> {
    let word = text.strip_prefix(MODE_MARK)?;
    if word.is_empty() || !word.chars().all(is_word) {
        return None;
    }
    prefixes.iter().find(|p| **p == word).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: &[&str] = &["b", "p", "l", "le", "i", "id", "gw"];

    fn m<'a>(prefix: &'a str, rest: &'a str) -> Option<Parsed<'a>> {
        Some(Parsed::Mode {
            prefix,
            rest,
            glued: false,
        })
    }

    fn g(prefix: &str) -> Option<Parsed<'_>> {
        Some(Parsed::Mode {
            prefix,
            rest: "",
            glued: true,
        })
    }

    #[test]
    fn engine_prefix_table() {
        let cases: &[(&str, Option<Parsed>)] = &[
            (">p", m("p", "")),
            (">pl", None),
            (">p ", m("p", "")),
            (">p  commit", m("p", "commit")),
            (">pcommit", None),
            (">prompt", None),
            // `>l` enters at once while `>le` exists, glued: the next word char goes back.
            (">l", g("l")),
            (">l ", m("l", "")),
            (">l term", m("l", "term")),
            (">le", m("le", "")),
            (">le x", m("le", "x")),
            // surface `>id` at once, default `>i` after a space
            (">id", m("id", "")),
            (">i", g("i")),
            (">i matrix", m("i", "matrix")),
            (">gw", m("gw", "")),
            (">x", None),
            (">", None),
            ("> p", None),
            ("p:", None),
            ("p: x", None),
            ("https://x", None),
            ("b", None),
            ("?", Some(Parsed::Help { rest: "" })),
            ("?  keys", Some(Parsed::Help { rest: "keys" })),
            ("a?", None),
            (">b\tx", m("b", "x")),
        ];
        for (input, want) in cases {
            assert_eq!(&parse(input, P), want, "{input:?}");
        }
    }

    #[test]
    fn engine_prefix_waiting() {
        assert_eq!(waiting(">l", P), Some("l"));
        assert_eq!(waiting(">i", P), Some("i"));
        assert_eq!(waiting(">l ", P), None);
        assert_eq!(waiting(">zz", P), None);
        assert!(is_shadowing("l", P) && !is_shadowing("le", P) && !is_shadowing("b", P));
    }
}
