//! Language, token and state types.

use std::path::Path;

/// A supported language.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Ts,
    Js,
    Html,
    Css,
    Rust,
    Bash,
    Json,
    Toml,
    Yaml,
}

impl Lang {
    /// Language from the file name / extension (case-insensitive).
    pub fn from_path(path: &Path) -> Option<Lang> {
        if let Some(name) = path.file_name().and_then(|n| n.to_str())
            && matches!(
                name,
                ".bashrc" | ".zshrc" | ".bash_profile" | ".profile" | ".zprofile"
            )
        {
            return Some(Lang::Bash);
        }
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match ext.as_str() {
            "ts" | "tsx" | "mts" | "cts" => Lang::Ts,
            "js" | "jsx" | "mjs" | "cjs" => Lang::Js,
            "html" | "htm" => Lang::Html,
            "css" => Lang::Css,
            "rs" => Lang::Rust,
            "sh" | "bash" | "zsh" => Lang::Bash,
            "json" | "jsonc" => Lang::Json,
            "toml" => Lang::Toml,
            "yml" | "yaml" => Lang::Yaml,
            _ => return None,
        })
    }

    /// Language from a shebang line (`#!/bin/sh`, `#!/usr/bin/env node`).
    pub fn from_first_line(line: &str) -> Option<Lang> {
        let rest = line.strip_prefix("#!")?;
        let mut words = rest.split_whitespace();
        let first = words.next()?;
        let mut prog = first.rsplit('/').next()?;
        if prog == "env" {
            prog = words.find(|w| !w.starts_with('-') && !w.contains('='))?;
        }
        Some(match prog {
            "sh" | "bash" | "zsh" | "dash" | "ksh" | "ash" => Lang::Bash,
            "node" | "deno" | "bun" => Lang::Js,
            "ts-node" | "tsx" => Lang::Ts,
            _ => return None,
        })
    }
}

/// Token class of a span.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tok {
    Plain,
    Keyword,
    Type,
    Func,
    String,
    Number,
    Comment,
    Punct,
    Tag,
    Attr,
    Key,
    Const,
}

/// A byte range `start..end` of one line with its token class.
///
/// `line` returns spans sorted, non-overlapping, on char boundaries; only
/// non-`Plain` parts are covered (gaps are plain text).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub tok: Tok,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Kind {
    #[default]
    Normal,
    /// Block comment (`n` = nesting depth).
    Block,
    /// String carried over lines (`n` = quote byte).
    Str,
    /// Rust raw string (`n` = number of hashes).
    Raw,
    /// Bash heredoc (`h`/`hl` = hash and length of the delimiter).
    Heredoc,
    /// TOML multi-line string (`n` = quote byte).
    Ml,
    HtmlComment,
    HtmlScript,
    HtmlStyle,
    /// Inside an open HTML tag (`n`: 1 script, 2 style).
    HtmlTag,
    /// YAML block scalar (`n` = parent column).
    YamlBlock,
}

/// Lexer state carried from the end of one line to the start of the next.
///
/// Small, `Copy`, and cheap to compare: open block comment (with Rust nesting
/// depth), open string/template, raw string, heredoc, HTML comment/script/
/// style/tag, YAML block scalar, TOML multi-line string.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub(super) kind: Kind,
    pub(super) n: u32,
    pub(super) h: u64,
    pub(super) hl: u8,
}
