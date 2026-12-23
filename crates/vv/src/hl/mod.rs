//! Syntax highlighting: hand-written, line-based lexers (pure std).
//!
//! - [`line`] lexes one line given the [`State`] carried from the previous line
//!   (and updates it to the state at the end of the line).
//! - [`Cache`] keeps per-line start states of a buffer and relexes only what an
//!   edit invalidates.
//! - Spans cover only non-`Plain` parts of the line, sorted, non-overlapping,
//!   on char boundaries. Lexing never panics on any input.

mod cache;
mod lang;
mod lex_bash;
mod lex_css;
mod lex_html;
mod lex_js;
mod lex_json;
mod lex_rust;
mod lex_toml;
mod lex_yaml;
mod util;

pub use cache::Cache;
pub use lang::{Lang, Span, State, Tok};

/// Lex `text` (one line, no newline) in `lang`, starting from `state`; `state`
/// becomes the state at the start of the next line.
pub fn line(lang: Lang, state: &mut State, text: &str) -> Vec<Span> {
    let mut out = Vec::new();
    match lang {
        Lang::Ts => lex_js::lex(true, state, text, &mut out),
        Lang::Js => lex_js::lex(false, state, text, &mut out),
        Lang::Html => lex_html::lex(state, text, &mut out),
        Lang::Css => lex_css::lex(state, text, &mut out),
        Lang::Rust => lex_rust::lex(state, text, &mut out),
        Lang::Bash => lex_bash::lex(state, text, &mut out),
        Lang::Json => lex_json::lex(state, text, &mut out),
        Lang::Toml => lex_toml::lex(state, text, &mut out),
        Lang::Yaml => lex_yaml::lex(state, text, &mut out),
    }
    out
}

/// Longest line (bytes) that previews and diffs still highlight.
pub const LONG_LINE: usize = 2000;

/// [`line()`], skipping lines too long to lex on every frame.
pub fn line_capped(lang: Lang, state: &mut State, text: &str) -> Vec<Span> {
    if text.len() > LONG_LINE {
        return Vec::new();
    }
    line(lang, state, text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::time::Instant;

    const ALL: [Lang; 9] = [
        Lang::Ts,
        Lang::Js,
        Lang::Html,
        Lang::Css,
        Lang::Rust,
        Lang::Bash,
        Lang::Json,
        Lang::Toml,
        Lang::Yaml,
    ];

    #[test]
    fn from_path_and_shebang() {
        let p = |s: &str| Lang::from_path(Path::new(s));
        assert_eq!(p("a/b.tsx"), Some(Lang::Ts));
        assert_eq!(p("a.TS"), Some(Lang::Ts));
        assert_eq!(p("a.mjs"), Some(Lang::Js));
        assert_eq!(p("a.cjs"), Some(Lang::Js));
        assert_eq!(p("a.jsx"), Some(Lang::Js));
        assert_eq!(p("a.htm"), Some(Lang::Html));
        assert_eq!(p("a.css"), Some(Lang::Css));
        assert_eq!(p("a.rs"), Some(Lang::Rust));
        assert_eq!(p("a.zsh"), Some(Lang::Bash));
        assert_eq!(p("a.jsonc"), Some(Lang::Json));
        assert_eq!(p("Cargo.toml"), Some(Lang::Toml));
        assert_eq!(p("a.yml"), Some(Lang::Yaml));
        assert_eq!(p(".bashrc"), Some(Lang::Bash));
        assert_eq!(p("a.txt"), None);
        assert_eq!(p("Makefile"), None);
        let f = Lang::from_first_line;
        assert_eq!(f("#!/bin/sh"), Some(Lang::Bash));
        assert_eq!(f("#!/usr/bin/env bash"), Some(Lang::Bash));
        assert_eq!(f("#!/usr/bin/env -S node --x"), Some(Lang::Js));
        assert_eq!(f("#!/usr/bin/zsh -e"), Some(Lang::Bash));
        assert_eq!(f("#!/usr/bin/env python3"), None);
        assert_eq!(f("# not a shebang"), None);
        assert_eq!(f(""), None);
    }

    fn check(text: &str, spans: &[Span]) {
        let mut prev = 0;
        for s in spans {
            assert!(s.start < s.end, "empty span {s:?} in {text:?}");
            assert!(s.start >= prev, "overlap/unsorted {s:?} in {text:?}");
            assert!(s.end <= text.len(), "out of bounds {s:?} in {text:?}");
            assert!(
                text.is_char_boundary(s.start) && text.is_char_boundary(s.end),
                "{s:?} in {text:?}"
            );
            assert_ne!(s.tok, Tok::Plain);
            prev = s.end;
        }
    }

    const ODD: &[&str] = &[
        "",
        " ",
        "\"",
        "'",
        "`",
        "\\",
        "\"\\",
        "/*",
        "*/",
        "/* é */ \"é\\",
        "r#\"",
        "r##\"x\"#",
        "\"#",
        "'é",
        "'\\",
        "'é'",
        "<<EOF",
        "<<-\"E\"",
        "EOF",
        "<!--",
        "-->",
        "<script>",
        "</script>",
        "<style>",
        "</style>",
        "<a href=\"é",
        "<",
        "</",
        "<é>",
        "&",
        "&é;",
        "${",
        "$",
        "$é",
        "[",
        "[[",
        "[é]",
        "\"\"\"é",
        "'''",
        "key: |",
        "  é: é # é",
        "- - - é",
        "--- é",
        "{é: [é, ",
        "é = \"é",
        "日本語 = 日本語",
        "😀 😀 \"😀",
        "1e+",
        "0x",
        "1..2",
        "-",
        "- ",
        "@é",
        "#é",
        ".é",
        "!é",
        "(é",
        "é(",
        "\t\t",
        "\r",
        "a\u{0}b",
    ];

    #[test]
    fn never_panics_and_spans_are_valid() {
        for lang in ALL {
            let mut st = State::default();
            for round in 0..3 {
                for (k, a) in ODD.iter().enumerate() {
                    let t = a.to_string();
                    check(&t, &line(lang, &mut st, &t));
                    // each prefix at char boundaries
                    for (ci, _) in a.char_indices() {
                        let p = &a[..ci];
                        let mut s2 = st;
                        check(p, &line(lang, &mut s2, p));
                    }
                    let b = ODD[(k * 7 + round) % ODD.len()];
                    let joined = format!("{a}{b}");
                    let mut s3 = st;
                    check(&joined, &line(lang, &mut s3, &joined));
                }
            }
            // every state x every snippet
            for a in ODD {
                let mut s = State::default();
                for b in ODD {
                    let _ = line(lang, &mut s, a);
                    check(b, &line(lang, &mut s, b));
                }
            }
            // very long lines
            let long = "a\"é/*".repeat(20_000);
            let mut s = State::default();
            check(&long, &line(lang, &mut s, &long));
        }
    }

    #[test]
    fn bench_10k_lines() {
        let samples: [&str; 9] = [
            "export const f = (a: number) => `x${a}` + \"s\"; // c",
            "const x = [1, 2.5, 'a'].map(function (v) { return v * 2; });",
            "<div class=\"a b\" id=x><span>hi &amp; bye</span></div>",
            ".a > b:hover { color: #fff; margin: 10px 5% !important; }",
            "pub fn run<'a>(x: &'a str) -> Result<u32, String> { println!(\"{x}\"); Ok(0x1F) }",
            "for f in *.sh; do echo \"$f\" | grep -q 'x' && FOO=bar run $1; done # c",
            "{\"key\": [1, -2.5e3, true, null], \"s\": \"a\\\"b\"}",
            "name = \"vv\" # n\nversion = 1.0",
            "  - port: 8080 # c\n    name: &x [a, b]",
        ];
        let start = Instant::now();
        let mut spans = 0;
        let mut states = [State::default(); 9];
        for i in 0..10_000 {
            let k = i % 9;
            let text = samples[k].lines().next().unwrap();
            spans += line(ALL[[0, 1, 2, 3, 4, 5, 6, 7, 8][k]], &mut states[k], text).len();
        }
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        assert!(spans > 10_000);
        let limit = if cfg!(debug_assertions) { 400.0 } else { 20.0 };
        assert!(ms < limit, "10k lines took {ms:.1} ms (limit {limit})");
    }
}
