//! `gcc` / visual `gc`: toggle line comments.

use super::Mode;
use super::ops::first_non_blank;
use crate::app::App;
use crate::hl::Lang;
use palette_edit::Pos;
use palette_edit::pos::snap;

fn markers(lang: Option<Lang>) -> (&'static str, &'static str) {
    use Lang::*;
    match lang {
        Some(Js | Ts | Rust | Json) => ("//", ""),
        Some(Css) => ("/*", "*/"),
        Some(Html) => ("<!--", "-->"),
        Some(Bash | Toml | Yaml) | None => ("#", ""),
    }
}

fn indent(s: &str) -> usize {
    s.len() - s.trim_start().len()
}

fn commented(s: &str, (open, close): (&str, &str)) -> bool {
    let t = s.trim();
    t.len() >= open.len() + close.len() && t.starts_with(open) && t.ends_with(close)
}

fn uncomment(s: &str, (open, close): (&str, &str)) -> String {
    let (lead, rest) = s.split_at(indent(s));
    let rest = &rest[open.len()..];
    let mut rest = rest.strip_prefix(' ').unwrap_or(rest);
    if !close.is_empty() {
        let t = rest.trim_end();
        let t = &t[..t.len() - close.len()];
        rest = t.strip_suffix(' ').unwrap_or(t);
    }
    format!("{lead}{rest}")
}

/// Uncomment when every non-blank line is commented, else comment at the smallest indent.
fn toggle(lines: &[&str], m: (&str, &str)) -> Vec<String> {
    let code = || lines.iter().filter(|l| !l.trim().is_empty());
    let off = code().all(|l| commented(l, m));
    let at = code().map(|l| indent(l)).min().unwrap_or(0);
    lines
        .iter()
        .map(|&l| {
            if l.trim().is_empty() {
                l.to_string()
            } else if off {
                uncomment(l, m)
            } else {
                let close = if m.1.is_empty() {
                    String::new()
                } else {
                    format!(" {}", m.1)
                };
                // Another line's indent may end inside a wider space of this one.
                let (lead, rest) = l.split_at(snap(l, at));
                format!("{lead}{} {rest}{close}", m.0)
            }
        })
        .collect()
}

impl App {
    pub(super) fn comment(&mut self, visual: bool, count: Option<usize>) {
        let (a, b) = if visual {
            let (a, b) = (self.vim.anchor.line, self.vim.head.line);
            self.vim.mode = Mode::Normal;
            (a.min(b), a.max(b))
        } else {
            let l = self.cursor().line;
            (l, l.saturating_add(count.unwrap_or(1) - 1))
        };
        let r = self.lines_range(a, b);
        let (lo, hi) = (r.start.line, r.end.line);
        let lang = self.current().and_then(|b| b.hl.as_ref().map(|h| h.lang()));
        let old: Vec<&str> = (lo..=hi).map(|l| self.line(l)).collect();
        let new = toggle(&old, markers(lang)).join("\n");
        if old.join("\n") != new {
            self.replace(r.start, r.end, &new);
        }
        let col = first_non_blank(self.line(lo));
        self.set_cursor(Pos::new(lo, col));
    }
}
