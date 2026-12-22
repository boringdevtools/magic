//! Ex ranges, `:<n>`, `:s` and `:set`.

use super::ops::first_non_blank;
use crate::app::App;
use palette_edit::Pos;
use regex::{Captures, Regex, RegexBuilder};

/// One address: a line number, `$` or `.`; returns the 0-based line and the rest.
fn address(s: &str, here: usize, last: usize) -> Option<(usize, &str)> {
    if let Some(r) = s.strip_prefix('$') {
        return Some((last, r));
    }
    if let Some(r) = s.strip_prefix('.') {
        return Some((here, r));
    }
    let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let n: usize = s[..end].parse().ok()?;
    Some((n.saturating_sub(1).min(last), &s[end..]))
}

/// The text up to the next unescaped `delim` (escapes kept) and what follows it.
fn until(s: &str, delim: char) -> (&str, Option<&str>) {
    let mut escaped = false;
    for (i, c) in s.char_indices() {
        if c == delim && !escaped {
            return (&s[..i], Some(&s[i + c.len_utf8()..]));
        }
        escaped = c == '\\' && !escaped;
    }
    (s, None)
}

/// A vim "magic" pattern as a regex: `( ) | + ? { }` are literal unless escaped.
fn pattern(pat: &str, delim: char) -> String {
    let mut out = String::new();
    let (mut class, mut brace) = (false, false);
    let mut it = pat.chars();
    while let Some(c) = it.next() {
        match c {
            '\\' => match it.next() {
                Some(d) if d == delim => out.push_str(&regex::escape(&d.to_string())),
                Some(d @ ('(' | ')' | '|' | '+' | '?' | '{' | '}')) if !class => {
                    brace = d == '{';
                    out.push(d);
                }
                Some('=') => out.push('?'),
                Some('<' | '>') => out.push_str("\\b"),
                Some(d) => {
                    out.push('\\');
                    out.push(d);
                }
                None => out.push_str("\\\\"),
            },
            '}' if brace => {
                brace = false;
                out.push('}');
            }
            // Nothing to repeat yet: vim takes it literally.
            '*' if out.is_empty() || out == "^" => out.push_str("\\*"),
            '(' | ')' | '|' | '+' | '?' | '{' | '}' if !class => {
                out.push('\\');
                out.push(c);
            }
            '[' => {
                class = true;
                out.push('[');
            }
            ']' => {
                class = false;
                out.push(']');
            }
            c => out.push(c),
        }
    }
    out
}

/// The replacement for one match: `&` and `\0`-`\9` are groups, `\n` `\r` `\t` as usual.
fn expand(rep: &str, caps: &Captures) -> String {
    let group = |i| caps.get(i).map_or("", |m| m.as_str());
    let mut out = String::new();
    let mut it = rep.chars();
    while let Some(c) = it.next() {
        match c {
            '&' => out.push_str(group(0)),
            '\\' => match it.next() {
                Some('n' | 'r') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(d) => match d.to_digit(10) {
                    Some(i) => out.push_str(group(i as usize)),
                    None => out.push(d),
                },
                None => out.push('\\'),
            },
            c => out.push(c),
        }
    }
    out
}

fn compile(pat: &str, insensitive: bool) -> Option<Regex> {
    RegexBuilder::new(pat)
        .case_insensitive(insensitive)
        .size_limit(1 << 20)
        .build()
        .ok()
}

impl App {
    /// Run `line` when it starts with a range or is a substitution; false = a plain command.
    pub(super) fn ex_range(&mut self, line: &str) -> bool {
        let (here, last) = (self.cursor().line, self.last_line());
        let (range, rest) = if let Some(r) = line.strip_prefix('%') {
            (Some((0, last)), r)
        } else if let Some(r) = line.strip_prefix("'<,'>") {
            let Some((a, b)) = self.vim.marks else {
                self.msg = "no visual selection".into();
                return true;
            };
            (Some((a.min(last), b.min(last))), r)
        } else if let Some((a, r)) = address(line, here, last) {
            match r.strip_prefix(',').and_then(|r| address(r, here, last)) {
                Some((b, r)) => (Some((a.min(b), a.max(b))), r),
                None => (Some((a, a)), r),
            }
        } else {
            (None, line)
        };
        let delim = rest
            .strip_prefix('s')
            .and_then(|r| r.chars().next())
            .filter(|&c| !c.is_alphanumeric() && !c.is_whitespace() && c != '\\');
        if let Some(d) = delim {
            let (lo, hi) = range.unwrap_or((here, here));
            self.substitute(lo, hi, &rest[1 + d.len_utf8()..], d);
            return true;
        }
        let Some((_, to)) = range else {
            return false;
        };
        if rest.trim().is_empty() {
            let col = first_non_blank(self.line(to));
            self.record_jump();
            self.set_cursor(Pos::new(to, col));
        } else {
            self.msg = format!("unknown command: {}", rest.trim());
        }
        true
    }

    /// `args` = `pat<delim>rep<delim>flags`.
    fn substitute(&mut self, lo: usize, hi: usize, args: &str, delim: char) {
        let (pat, rest) = until(args, delim);
        let (rep, flags) = until(rest.unwrap_or(""), delim);
        let flags = flags.unwrap_or("").trim();
        if let Some(f) = flags.chars().find(|c| !"gi".contains(*c)) {
            self.msg = format!("unknown flag: {f}");
            return;
        }
        if !self.writable() {
            return;
        }
        let source = if pat.is_empty() {
            regex::escape(&self.vim.last_search)
        } else {
            pattern(pat, delim)
        };
        let Some(re) = compile(&source, flags.contains('i')).filter(|_| !source.is_empty()) else {
            self.msg = format!("bad pattern: {pat}");
            return;
        };
        let limit = usize::from(!flags.contains('g'));
        let mut count = 0;
        let mut out = Vec::new();
        // Line (in the new text) of the last change.
        let (mut at, mut changed) = (0, lo);
        for l in lo..=hi {
            let mut hits = 0;
            let new = re.replacen(self.line(l), limit, |c: &Captures| {
                hits += 1;
                expand(rep, c)
            });
            let breaks = new.matches('\n').count();
            if hits > 0 {
                count += hits;
                changed = lo + at + breaks;
            }
            at += breaks + 1;
            out.push(new.into_owned());
        }
        if count == 0 {
            self.msg = format!("pattern not found: {pat}");
            return;
        }
        let end = Pos::new(hi, self.line(hi).len());
        let rev = self.current().map(|b| b.editor.rev());
        self.replace(Pos::new(lo, 0), end, &out.join("\n"));
        if rev == self.current().map(|b| b.editor.rev()) {
            self.msg = "result too large".into();
            return;
        }
        let col = first_non_blank(self.line(changed));
        self.set_cursor(Pos::new(changed, col));
        self.msg = format!("{count} substitutions");
    }

    pub(super) fn ex_set(&mut self, args: &str) {
        for a in args.split_whitespace() {
            match a {
                "rnu" | "relativenumber" => self.vim.rnu = true,
                "nornu" | "norelativenumber" => self.vim.rnu = false,
                "wrap" => self.vim.wrap = true,
                "nowrap" => self.vim.wrap = false,
                _ => self.msg = format!("unknown option: {a}"),
            }
        }
    }
}
