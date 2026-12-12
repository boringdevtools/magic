//! Line-level highlighting ("markdown-ish"): headings, list markers, quotes, fenced code; fence
//! state cached per line, rescanned from the edited line until it stops changing. Owner: E1.4.

use crate::buffer::Buffer;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Syntax {
    #[default]
    Plain,
    Markdown,
}

/// One class per row.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum LineKind {
    #[default]
    Plain,
    H1,
    H2,
    H3,
    List,
    Quote,
    /// A ```` ``` ```` fence line.
    Fence,
    /// Inside a fenced block.
    Code,
}

fn is_fence(line: &str) -> bool {
    line.trim_start().starts_with("```")
}

/// Class of `line` given whether a fenced block is open before it.
pub fn line_kind(line: &str, in_code: bool) -> LineKind {
    if is_fence(line) {
        return LineKind::Fence;
    }
    if in_code {
        return LineKind::Code;
    }
    let t = line.trim_start();
    let hashes = t.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) && (t.len() == hashes || t.as_bytes()[hashes] == b' ') {
        return match hashes {
            1 => LineKind::H1,
            2 => LineKind::H2,
            _ => LineKind::H3,
        };
    }
    if t.starts_with('>') {
        return LineKind::Quote;
    }
    let digits = t.bytes().take_while(u8::is_ascii_digit).count();
    if ["- ", "* ", "+ "].iter().any(|m| t.starts_with(m))
        || (digits > 0 && t[digits..].starts_with(". "))
    {
        return LineKind::List;
    }
    LineKind::Plain
}

/// Fence state at the start of every line (`len = lines + 1`).
#[derive(Debug, Clone, Default)]
pub struct FenceCache {
    states: Vec<bool>,
}

impl FenceCache {
    pub fn full(buf: &Buffer) -> FenceCache {
        let mut states = Vec::with_capacity(buf.line_count() + 1);
        let mut cur = false;
        states.push(cur);
        for l in buf.lines() {
            cur ^= is_fence(l);
            states.push(cur);
        }
        FenceCache { states }
    }

    pub fn states(&self) -> &[bool] {
        &self.states
    }

    /// Lines `start..start+old` were replaced by `new` lines: fix the cache from `start` until
    /// the state stops changing.
    pub fn splice(&mut self, buf: &Buffer, start: usize, old: usize, new: usize) {
        if self.states.len() < start + old + 1 {
            *self = FenceCache::full(buf);
            return;
        }
        // The state after the last new line starts as the old state after the last old line, so
        // "unchanged" there means the rest of the cache is still right.
        let tail = self.states[start + old];
        let fill = (0..new).map(|i| i + 1 == new && tail);
        self.states.splice(start + 1..start + 1 + old, fill);
        let mut cur = self.states[start];
        for i in start..buf.line_count() {
            cur ^= is_fence(buf.line(i));
            let changed = self.states[i + 1] != cur;
            self.states[i + 1] = cur;
            if i + 1 >= start + new && !changed {
                break;
            }
        }
    }

    pub fn kind(&self, i: usize, line: &str) -> LineKind {
        line_kind(line, self.states.get(i).copied().unwrap_or(false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::Edit;
    use crate::pos::Pos;

    #[test]
    fn syntax_line_kinds() {
        let cases: &[(&str, bool, LineKind)] = &[
            ("# t", false, LineKind::H1),
            ("## t", false, LineKind::H2),
            ("### t", false, LineKind::H3),
            ("#### t", false, LineKind::H3),
            ("#tag", false, LineKind::Plain),
            ("#", false, LineKind::H1),
            ("- a", false, LineKind::List),
            ("  * a", false, LineKind::List),
            ("12. a", false, LineKind::List),
            ("-a", false, LineKind::Plain),
            ("> q", false, LineKind::Quote),
            ("```rs", false, LineKind::Fence),
            ("```", true, LineKind::Fence),
            ("# not heading", true, LineKind::Code),
            ("x", true, LineKind::Code),
            ("x", false, LineKind::Plain),
        ];
        for (l, c, want) in cases {
            assert_eq!(line_kind(l, *c), *want, "{l:?} {c}");
        }
    }

    /// Deterministic xorshift, no dependency.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % n as u64) as usize
        }
    }

    #[test]
    fn syntax_fence_incremental_equals_full() {
        let pieces = ["```", "x", "\n", "\n", "``", "`", "# h", " "];
        let mut rng = Rng(0x9E3779B97F4A7C15);
        for _ in 0..200 {
            let mut buf = Buffer::from_text("a\n```\nb\n```\nc");
            let mut cache = FenceCache::full(&buf);
            for _ in 0..40 {
                let a = Pos::new(rng.next(buf.line_count()), 0);
                let a = Pos::new(a.line, rng.next(buf.line(a.line).len() + 1));
                let b = Pos::new(
                    (a.line + rng.next(3)).min(buf.line_count() - 1),
                    rng.next(buf.line(a.line).len() + 1),
                );
                let text = if rng.next(3) == 0 {
                    String::new()
                } else {
                    pieces[rng.next(pieces.len())].to_string()
                };
                let e = Edit {
                    start: a,
                    end: b,
                    text,
                };
                let inv = buf.apply(e.clone());
                let old = inv.text.matches('\n').count() + 1;
                let new = inv.end.line - inv.start.line + 1;
                cache.splice(&buf, inv.start.line, old, new);
                assert_eq!(
                    cache.states(),
                    FenceCache::full(&buf).states(),
                    "{e:?} {inv:?} {:?} old={old} new={new}",
                    buf.lines()
                );
            }
        }
    }
}
