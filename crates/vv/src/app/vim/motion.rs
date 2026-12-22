//! Pure vim motions and text objects over buffer lines. Positions are [`Pos`] (byte columns, on
//! char boundaries); `col == line.len()` is the line end. A normal-mode caret is clamped by the
//! caller, and so is vim's "exclusive motion ending in column 0" operator adjustment.

use palette_edit::Pos;
use palette_edit::wrap::{col_at_cell, str_cells};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    CharExclusive,
    CharInclusive,
    Linewise,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub pos: Pos,
    pub kind: Kind,
}

/// `f F t T`; `;` is the same value with `repeat`, `,` is [`Find::reversed`] with `repeat`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Find {
    pub ch: char,
    pub back: bool,
    pub till: bool,
    /// A repeated `t`/`T` skips a match right next to the caret.
    pub repeat: bool,
}

impl Find {
    pub fn reversed(self) -> Find {
        Find {
            back: !self.back,
            ..self
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    Down,
    Up,
    /// `w W`, `b B`, `e E`; `big` = WORD.
    Word {
        big: bool,
    },
    Back {
        big: bool,
    },
    End {
        big: bool,
    },
    LineStart,
    FirstNonBlank,
    LineEnd,
    /// `gg`: line `count`, else the first.
    DocStart,
    /// `G`: line `count`, else the last.
    DocEnd,
    ParaBack,
    ParaFwd,
    /// `%`: matching bracket, or with a count that percentage of the file.
    Percent,
    Find(Find),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Object {
    Word {
        big: bool,
    },
    /// `"`, `'` or a backtick.
    Quote(char),
    /// The opening bracket.
    Pair(char),
    Tag,
    Paragraph,
}

impl Object {
    /// The object named by the key after `i`/`a`.
    pub fn from_key(c: char) -> Option<Object> {
        Some(match c {
            'w' | 'W' => Object::Word { big: c == 'W' },
            '"' | '\'' | '`' => Object::Quote(c),
            '(' | ')' | 'b' => Object::Pair('('),
            '[' | ']' => Object::Pair('['),
            '{' | '}' | 'B' => Object::Pair('{'),
            '<' | '>' => Object::Pair('<'),
            't' => Object::Tag,
            'p' => Object::Paragraph,
            _ => return None,
        })
    }
}

/// `start..end` (end exclusive). Linewise: whole lines `start.line..=end.line`, with
/// `start.col == 0` and `end.col` the length of the last line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextRange {
    pub start: Pos,
    pub end: Pos,
    pub linewise: bool,
}

/// Char boundary `<= col` in `s`.
fn floor(s: &str, col: usize) -> usize {
    let mut col = col.min(s.len());
    while !s.is_char_boundary(col) {
        col -= 1;
    }
    col
}

fn prev_col(s: &str, col: usize) -> usize {
    floor(s, col.saturating_sub(1))
}

fn next_col(s: &str, col: usize) -> usize {
    s[col..]
        .chars()
        .next()
        .map_or(s.len(), |c| col + c.len_utf8())
}

fn last_col(s: &str) -> usize {
    prev_col(s, s.len())
}

fn clamp(lines: &[String], p: Pos) -> Pos {
    let line = p.line.min(lines.len().saturating_sub(1));
    Pos::new(line, floor(&lines[line], p.col))
}

/// The next position, line ends included.
fn advance(lines: &[String], p: Pos) -> Option<Pos> {
    let l = &lines[p.line];
    if p.col < l.len() {
        Some(Pos::new(p.line, next_col(l, p.col)))
    } else {
        (p.line + 1 < lines.len()).then(|| Pos::new(p.line + 1, 0))
    }
}

fn retreat(lines: &[String], p: Pos) -> Option<Pos> {
    if p.col > 0 {
        Some(Pos::new(p.line, prev_col(&lines[p.line], p.col)))
    } else {
        let line = p.line.checked_sub(1)?;
        Some(Pos::new(line, lines[line].len()))
    }
}

fn char_at(lines: &[String], p: Pos) -> Option<char> {
    lines[p.line][p.col..].chars().next()
}

/// 0 = blank (line ends too), 1 = word, 2 = punctuation; WORDs have only 0 and 1.
fn char_class(c: char, big: bool) -> u8 {
    if c.is_whitespace() {
        0
    } else if big || c.is_alphanumeric() || c == '_' {
        1
    } else {
        2
    }
}

fn class_at(lines: &[String], p: Pos, big: bool) -> u8 {
    char_at(lines, p).map_or(0, |c| char_class(c, big))
}

/// One `w`: the next word start or empty line, else the end of the buffer.
fn word_fwd(lines: &[String], mut p: Pos, big: bool) -> Pos {
    let start = p;
    let class = class_at(lines, p, big);
    while class != 0 && class_at(lines, p, big) == class {
        match advance(lines, p) {
            Some(n) => p = n,
            None => return p,
        }
    }
    while class_at(lines, p, big) == 0 && (p == start || !lines[p.line].is_empty()) {
        match advance(lines, p) {
            Some(n) => p = n,
            None => break,
        }
    }
    p
}

/// One `b`: the previous word start or empty line.
fn word_back(lines: &[String], p: Pos, big: bool) -> Option<Pos> {
    let mut p = retreat(lines, p)?;
    while class_at(lines, p, big) == 0 {
        if lines[p.line].is_empty() {
            return Some(p);
        }
        match retreat(lines, p) {
            Some(q) => p = q,
            None => return Some(p),
        }
    }
    let class = class_at(lines, p, big);
    while let Some(q) = retreat(lines, p) {
        if q.line != p.line || class_at(lines, q, big) != class {
            break;
        }
        p = q;
    }
    Some(p)
}

/// The last char of the word `p` is on (`p` on a non-blank).
fn end_of_word(lines: &[String], mut p: Pos, big: bool) -> Pos {
    let class = class_at(lines, p, big);
    while let Some(q) = advance(lines, p) {
        if q.line != p.line || class_at(lines, q, big) != class {
            break;
        }
        p = q;
    }
    p
}

/// One `e`: the next word end.
fn word_end(lines: &[String], p: Pos, big: bool) -> Option<Pos> {
    let mut p = advance(lines, p)?;
    while class_at(lines, p, big) == 0 {
        p = advance(lines, p)?;
    }
    Some(end_of_word(lines, p, big))
}

/// `step` up to `n` times; None when it never moves.
fn repeat(from: Pos, n: usize, step: impl Fn(Pos) -> Option<Pos>) -> Option<Pos> {
    let mut p = from;
    for _ in 0..n {
        match step(p) {
            Some(q) if q != p => p = q,
            _ => break,
        }
    }
    (p != from).then_some(p)
}

fn first_non_blank(line: &str) -> usize {
    let col = line.len() - line.trim_start().len();
    if col == line.len() {
        last_col(line)
    } else {
        col
    }
}

fn para_fwd(lines: &[String], p: Pos) -> Option<Pos> {
    let n = lines.len();
    let mut i = p.line;
    while i < n && lines[i].is_empty() {
        i += 1;
    }
    while i < n && !lines[i].is_empty() {
        i += 1;
    }
    Some(if i < n {
        Pos::new(i, 0)
    } else {
        Pos::new(n - 1, last_col(&lines[n - 1]))
    })
}

fn para_back(lines: &[String], p: Pos) -> Option<Pos> {
    let mut i = p.line;
    while i > 0 && lines[i].is_empty() {
        i -= 1;
    }
    while i > 0 && !lines[i].is_empty() {
        i -= 1;
    }
    Some(Pos::new(i, 0))
}

fn find(line: &str, col: usize, f: Find, count: usize) -> Option<usize> {
    // A repeated till starts one char further, past the match it stopped at.
    let skip = f.repeat && f.till && count == 1;
    let nth = count.checked_sub(1)?;
    if f.back {
        let end = if skip { prev_col(line, col) } else { col };
        let (i, c) = line[..end].rmatch_indices(f.ch).nth(nth)?;
        Some(if f.till { i + c.len() } else { i })
    } else {
        let mut start = next_col(line, col);
        if skip {
            start = next_col(line, start);
        }
        let i = start + line[start..].match_indices(f.ch).nth(nth)?.0;
        Some(if f.till { prev_col(line, i) } else { i })
    }
}

/// Display column of `p`, the `want` of `j`/`k`.
pub fn column(lines: &[String], p: Pos) -> usize {
    let p = clamp(lines, p);
    str_cells(&lines[p.line][..p.col])
}

/// Where `m` takes the caret from `from`; None when it cannot move or finds nothing. `want` is
/// the display column `j`/`k` aim for (`usize::MAX` after `$`).
pub fn motion(
    lines: &[String],
    from: Pos,
    m: Motion,
    count: Option<usize>,
    want: usize,
) -> Option<Target> {
    use Kind::{CharExclusive, CharInclusive, Linewise};
    let from = clamp(lines, from);
    let n = count.unwrap_or(1).max(1);
    let line = lines[from.line].as_str();
    let last = lines.len() - 1;
    let target = |pos, kind| Some(Target { pos, kind });
    let on_line = |col, kind| target(Pos::new(from.line, col), kind);
    let at_line = |l: usize| target(Pos::new(l, first_non_blank(&lines[l])), Linewise);
    let vertical = |l: usize| {
        if l == from.line {
            return None;
        }
        let s = &lines[l];
        let col = col_at_cell(s, 0, s.len(), want, true).min(last_col(s));
        target(Pos::new(l, col), Linewise)
    };
    match m {
        Motion::Left => {
            let col = (0..n).fold(from.col, |c, _| prev_col(line, c));
            (col != from.col).then_some(())?;
            on_line(col, CharExclusive)
        }
        Motion::Right => {
            let col = (0..n.min(line.len())).fold(from.col, |c, _| next_col(line, c));
            (col != from.col).then_some(())?;
            on_line(col, CharExclusive)
        }
        Motion::Down => vertical(from.line.saturating_add(n).min(last)),
        Motion::Up => vertical(from.line.saturating_sub(n)),
        Motion::Word { big } => target(
            repeat(from, n, |p| Some(word_fwd(lines, p, big)))?,
            CharExclusive,
        ),
        Motion::Back { big } => target(
            repeat(from, n, |p| word_back(lines, p, big))?,
            CharExclusive,
        ),
        Motion::End { big } => target(repeat(from, n, |p| word_end(lines, p, big))?, CharInclusive),
        Motion::LineStart => on_line(0, CharExclusive),
        Motion::FirstNonBlank => on_line(first_non_blank(line), CharExclusive),
        Motion::LineEnd => {
            let l = from.line.saturating_add(n - 1).min(last);
            let s = &lines[l];
            let kind = if s.is_empty() {
                CharExclusive
            } else {
                CharInclusive
            };
            target(Pos::new(l, last_col(s)), kind)
        }
        Motion::DocStart => at_line((n - 1).min(last)),
        Motion::DocEnd => at_line(count.map_or(last, |_| (n - 1).min(last))),
        Motion::ParaFwd => {
            let p = repeat(from, n, |p| para_fwd(lines, p))?;
            // Only the end of the buffer is a non-empty line.
            let kind = if lines[p.line].is_empty() {
                CharExclusive
            } else {
                CharInclusive
            };
            target(p, kind)
        }
        Motion::ParaBack => target(repeat(from, n, |p| para_back(lines, p))?, CharExclusive),
        Motion::Percent => {
            if count.is_some() {
                let l = n.min(100).saturating_mul(lines.len()).div_ceil(100);
                return at_line(l.clamp(1, lines.len()) - 1);
            }
            let col = from.col + line[from.col..].find(['(', ')', '[', ']', '{', '}'])?;
            target(
                matching_bracket(lines, Pos::new(from.line, col))?,
                CharInclusive,
            )
        }
        Motion::Find(f) => {
            let kind = if f.back { CharExclusive } else { CharInclusive };
            on_line(find(line, from.col, f, n)?, kind)
        }
    }
}

/// `dw`/`yw`: like `w`, but the last word moved over does not take the newline with it.
pub fn dw_target(lines: &[String], from: Pos, count: Option<usize>, big: bool) -> Option<Target> {
    let from = clamp(lines, from);
    let n = count.unwrap_or(1).max(1);
    let prev = repeat(from, n - 1, |p| Some(word_fwd(lines, p, big))).unwrap_or(from);
    let mut pos = word_fwd(lines, prev, big);
    if pos.line > prev.line {
        pos = if lines[prev.line].is_empty() {
            Pos::new(prev.line + 1, 0)
        } else {
            Pos::new(prev.line, lines[prev.line].len())
        };
    }
    (pos != from).then_some(Target {
        pos,
        kind: Kind::CharExclusive,
    })
}

/// `cw`: on a non-blank like `ce` (staying on a word's last char), else like [`dw_target`].
pub fn cw_target(lines: &[String], from: Pos, count: Option<usize>, big: bool) -> Option<Target> {
    let from = clamp(lines, from);
    if class_at(lines, from, big) == 0 {
        return dw_target(lines, from, count, big);
    }
    let first = end_of_word(lines, from, big);
    let n = count.unwrap_or(1).max(1);
    let pos = repeat(first, n - 1, |p| word_end(lines, p, big)).unwrap_or(first);
    Some(Target {
        pos,
        kind: Kind::CharInclusive,
    })
}

/// From the bracket `own` at `p`, the `other` that balances it, searching `fwd` or back.
fn scan_pair(lines: &[String], p: Pos, own: char, other: char, fwd: bool) -> Option<Pos> {
    let mut depth = 0usize;
    let mut q = p;
    loop {
        q = if fwd {
            advance(lines, q)?
        } else {
            retreat(lines, q)?
        };
        match char_at(lines, q) {
            Some(c) if c == own => depth += 1,
            Some(c) if c == other => match depth.checked_sub(1) {
                Some(d) => depth = d,
                None => return Some(q),
            },
            _ => {}
        }
    }
}

/// The bracket matching the `()[]{}` at `p` (strings and comments are not skipped).
pub fn matching_bracket(lines: &[String], p: Pos) -> Option<Pos> {
    let l = lines.get(p.line)?;
    let (other, fwd) = match l.get(p.col..)?.chars().next()? {
        '(' => (')', true),
        '[' => (']', true),
        '{' => ('}', true),
        ')' => ('(', false),
        ']' => ('[', false),
        '}' => ('{', false),
        _ => return None,
    };
    scan_pair(lines, p, char_at(lines, p)?, other, fwd)
}

fn charwise(start: Pos, end: Pos) -> TextRange {
    TextRange {
        start,
        end,
        linewise: false,
    }
}

fn whole_lines(lines: &[String], first: usize, last: usize) -> TextRange {
    TextRange {
        start: Pos::new(first, 0),
        end: Pos::new(last, lines[last].len()),
        linewise: true,
    }
}

fn word_object(lines: &[String], p: Pos, big: bool, around: bool, n: usize) -> Option<TextRange> {
    let line = lines[p.line].as_str();
    if line.is_empty() {
        return None;
    }
    let col = p.col.min(last_col(line));
    let class = |i: usize| line[i..].chars().next().map(|c| char_class(c, big));
    // End of the same-class run starting at or covering `i`.
    let run_end = |i: usize| {
        let mut e = i;
        while e < line.len() && class(e) == class(i) {
            e = next_col(line, e);
        }
        e
    };
    let run_start = |i: usize| {
        let mut s = i;
        while s > 0 && class(prev_col(line, s)) == class(i) {
            s = prev_col(line, s);
        }
        s
    };
    let mut start = run_start(col);
    let mut end = start;
    let on_blank = class(col) == Some(0);
    let mut trailing = false;
    for _ in 0..n {
        if end >= line.len() {
            break;
        }
        if around && class(end) == Some(0) {
            end = run_end(end);
        }
        if end < line.len() {
            end = run_end(end);
        }
        trailing = around && !on_blank && end < line.len() && class(end) == Some(0);
        if trailing {
            end = run_end(end);
        }
    }
    if around && !on_blank && !trailing && start > 0 && class(prev_col(line, start)) == Some(0) {
        let s = run_start(prev_col(line, start));
        // The indent stays.
        if s > 0 {
            start = s;
        }
    }
    Some(charwise(Pos::new(p.line, start), Pos::new(p.line, end)))
}

fn quote_object(lines: &[String], p: Pos, quote: char, around: bool) -> Option<TextRange> {
    let line = lines[p.line].as_str();
    let mut escaped = false;
    let mut at = Vec::new();
    for (i, c) in line.char_indices() {
        if c == quote && !escaped {
            at.push(i);
        }
        escaped = c == '\\' && !escaped;
    }
    let pair = at.chunks_exact(2).find(|q| q[1] >= p.col)?;
    let (mut start, mut end) = (pair[0], pair[1] + 1);
    if !around {
        (start, end) = (start + 1, pair[1]);
    } else {
        let rest = &line[end..];
        let after = rest.len() - rest.trim_start().len();
        if after > 0 {
            end += after;
        } else {
            start = line[..start].trim_end().len();
        }
    }
    Some(charwise(Pos::new(p.line, start), Pos::new(p.line, end)))
}

fn pair_object(lines: &[String], p: Pos, open: char, around: bool, n: usize) -> Option<TextRange> {
    let close = match open {
        '(' => ')',
        '[' => ']',
        '{' => '}',
        '<' => '>',
        _ => return None,
    };
    let mut a = if char_at(lines, p) == Some(open) {
        p
    } else {
        scan_pair(lines, p, close, open, false)?
    };
    for _ in 1..n {
        a = scan_pair(lines, a, close, open, false)?;
    }
    let z = scan_pair(lines, a, open, close, true)?;
    let after = |q: Pos| Pos::new(q.line, q.col + 1);
    if around {
        return Some(charwise(a, after(z)));
    }
    let mut start = after(a);
    let mut end = z;
    let opens_line = z.line > a.line && start.col == lines[a.line].len();
    let closes_line = z.line > a.line && lines[z.line][..z.col].trim().is_empty();
    if opens_line {
        start = Pos::new(a.line + 1, 0);
    }
    if closes_line {
        end = Pos::new(z.line - 1, lines[z.line - 1].len());
    }
    if opens_line && closes_line {
        if start.line <= end.line {
            return Some(whole_lines(lines, start.line, end.line));
        }
        end = start;
    }
    Some(charwise(start, end.max(start)))
}

/// Byte offsets of a matched element: `<a>` at `open..inner`, `</a>` at `close..end`.
struct Element {
    open: usize,
    inner: usize,
    close: usize,
    end: usize,
}

fn elements(text: &str) -> Vec<Element> {
    let mut out = Vec::new();
    let mut stack: Vec<(&str, usize, usize)> = Vec::new();
    let mut i = 0;
    while let Some(at) = text[i..].find('<') {
        let open = i + at;
        let rest = &text[open + 1..];
        i = open + 1;
        if rest.starts_with("!--") {
            i = rest.find("-->").map_or(text.len(), |e| i + e + 3);
            continue;
        }
        let closing = rest.starts_with('/');
        let body = &rest[usize::from(closing)..];
        if !body.starts_with(|c: char| c.is_alphabetic()) {
            continue;
        }
        let name_len = body
            .find(|c: char| !(c.is_alphanumeric() || "-_:.".contains(c)))
            .unwrap_or(body.len());
        let name = &body[..name_len];
        // The `>` outside attribute quotes; another `<` first means this was no tag.
        let mut quote = None;
        let gt = body[name_len..].char_indices().find(|&(_, c)| {
            match quote {
                Some(q) if c == q => quote = None,
                Some(_) => {}
                None if c == '"' || c == '\'' => quote = Some(c),
                None => return c == '>' || c == '<',
            }
            false
        });
        let Some((gt, '>')) = gt else { continue };
        let gt = open + 1 + usize::from(closing) + name_len + gt;
        i = gt + 1;
        if closing {
            if let Some(k) = stack.iter().rposition(|e| e.0 == name) {
                let (_, open_at, inner) = stack[k];
                stack.truncate(k);
                out.push(Element {
                    open: open_at,
                    inner,
                    close: open,
                    end: i,
                });
            }
        } else if !text[..gt].ends_with('/') {
            stack.push((name, open, i));
        }
    }
    out
}

fn tag_object(lines: &[String], p: Pos, around: bool, n: usize) -> Option<TextRange> {
    let text = lines.join("\n");
    let offset = lines[..p.line].iter().map(|l| l.len() + 1).sum::<usize>() + p.col;
    let mut found = elements(&text);
    found.retain(|e| e.open <= offset && offset < e.end);
    found.sort_by_key(|e| std::cmp::Reverse(e.open));
    let e = found.get(n - 1)?;
    let pos = |off: usize| {
        let head = &text[..off];
        let line = head.matches('\n').count();
        Pos::new(line, off - head.rfind('\n').map_or(0, |i| i + 1))
    };
    let (a, z) = if around {
        (e.open, e.end)
    } else {
        (e.inner, e.close)
    };
    Some(charwise(pos(a), pos(z)))
}

fn paragraph_object(lines: &[String], p: Pos, around: bool, n: usize) -> Option<TextRange> {
    let blank = |i: usize| lines[i].trim().is_empty();
    let run_end = |mut i: usize| {
        while i + 1 < lines.len() && blank(i + 1) == blank(i) {
            i += 1;
        }
        i
    };
    let mut first = p.line;
    while first > 0 && blank(first - 1) == blank(p.line) {
        first -= 1;
    }
    let mut last = run_end(p.line);
    let runs = if around { n.saturating_mul(2) } else { n };
    let mut taken = 1;
    while taken < runs && last + 1 < lines.len() {
        last = run_end(last + 1);
        taken += 1;
    }
    // `ap` without blank lines after takes the ones before.
    if around && !blank(p.line) && !blank(last) {
        while first > 0 && blank(first - 1) {
            first -= 1;
        }
    }
    Some(whole_lines(lines, first, last))
}

/// The range of `i<obj>` (`a<obj>` with `around`) at `p`; `count` widens it.
pub fn text_object(
    lines: &[String],
    p: Pos,
    obj: Object,
    around: bool,
    count: usize,
) -> Option<TextRange> {
    let p = clamp(lines, p);
    let n = count.max(1);
    match obj {
        Object::Word { big } => word_object(lines, p, big, around, n),
        Object::Quote(q) => quote_object(lines, p, q, around),
        Object::Pair(open) => pair_object(lines, p, open, around, n),
        Object::Tag => tag_object(lines, p, around, n),
        Object::Paragraph => paragraph_object(lines, p, around, n),
    }
}

#[cfg(test)]
mod tests {
    use super::Kind::{CharExclusive as Ex, CharInclusive as In, Linewise as Lw};
    use super::*;

    fn lines(s: &str) -> Vec<String> {
        s.split('\n').map(str::to_string).collect()
    }

    fn p(l: usize, c: usize) -> Pos {
        Pos::new(l, c)
    }

    fn go(t: &str, from: (usize, usize), m: Motion, n: usize) -> Option<(usize, usize, Kind)> {
        let count = (n > 0).then_some(n);
        motion(&lines(t), p(from.0, from.1), m, count, 0).map(|t| (t.pos.line, t.pos.col, t.kind))
    }

    const W: Motion = Motion::Word { big: false };
    const BW: Motion = Motion::Word { big: true };
    const B: Motion = Motion::Back { big: false };
    const E: Motion = Motion::End { big: false };

    #[test]
    fn horizontal_and_line_motions() {
        let t = "  héllo x";
        assert_eq!(go(t, (0, 3), Motion::Right, 0), Some((0, 5, Ex)));
        assert_eq!(go(t, (0, 5), Motion::Left, 2), Some((0, 2, Ex)));
        assert_eq!(go(t, (0, 0), Motion::Left, 0), None);
        assert_eq!(go(t, (0, 9), Motion::Right, 9), Some((0, 10, Ex)));
        assert_eq!(go(t, (0, 10), Motion::Right, 0), None);
        assert_eq!(go(t, (0, 5), Motion::LineStart, 0), Some((0, 0, Ex)));
        assert_eq!(go(t, (0, 5), Motion::FirstNonBlank, 0), Some((0, 2, Ex)));
        assert_eq!(go(t, (0, 0), Motion::LineEnd, 0), Some((0, 9, In)));
        assert_eq!(
            go("ab\ncdé\n", (0, 0), Motion::LineEnd, 2),
            Some((1, 2, In))
        );
        assert_eq!(go("", (0, 0), Motion::LineEnd, 0), Some((0, 0, Ex)));
    }

    #[test]
    fn vertical_keeps_the_wanted_column() {
        let t = lines("abcdef\nx\n\t中b");
        let down = |from, n, want| motion(&t, from, Motion::Down, Some(n), want).map(|t| t.pos);
        assert_eq!(column(&t, p(0, 4)), 4);
        assert_eq!(column(&t, p(2, 4)), 6);
        assert_eq!(down(p(0, 4), 1, 4), Some(p(1, 0)));
        assert_eq!(down(p(1, 0), 1, 4), Some(p(2, 1)));
        assert_eq!(down(p(0, 0), 9, usize::MAX), Some(p(2, 4)));
        assert_eq!(down(p(2, 0), 1, 0), None);
        let up = motion(&t, p(2, 0), Motion::Up, None, 5).unwrap();
        assert_eq!((up.pos, up.kind), (p(1, 0), Lw));
        assert_eq!(motion(&t, p(0, 0), Motion::Up, None, 0), None);
    }

    #[test]
    fn document_paragraph_and_percent() {
        let t = "a\n  b\n\n\nc\nd";
        assert_eq!(go(t, (4, 0), Motion::DocStart, 0), Some((0, 0, Lw)));
        assert_eq!(go(t, (4, 0), Motion::DocStart, 2), Some((1, 2, Lw)));
        assert_eq!(go(t, (0, 0), Motion::DocEnd, 0), Some((5, 0, Lw)));
        assert_eq!(go(t, (0, 0), Motion::DocEnd, 99), Some((5, 0, Lw)));
        assert_eq!(go(t, (0, 0), Motion::ParaFwd, 0), Some((2, 0, Ex)));
        assert_eq!(go(t, (2, 0), Motion::ParaFwd, 0), Some((5, 0, In)));
        assert_eq!(go(t, (0, 0), Motion::ParaFwd, 2), Some((5, 0, In)));
        assert_eq!(go(t, (5, 0), Motion::ParaBack, 0), Some((3, 0, Ex)));
        assert_eq!(go(t, (3, 0), Motion::ParaBack, 0), Some((0, 0, Ex)));
        assert_eq!(go(t, (0, 0), Motion::ParaBack, 0), None);
        assert_eq!(go(t, (0, 0), Motion::Percent, 50), Some((2, 0, Lw)));
        assert_eq!(
            go("x (a[1]\n) y", (0, 0), Motion::Percent, 0),
            Some((1, 0, In))
        );
        assert_eq!(
            go("x (a[1]\n) y", (1, 0), Motion::Percent, 0),
            Some((0, 2, In))
        );
        assert_eq!(go("abc", (0, 0), Motion::Percent, 0), None);
    }

    #[test]
    fn matching_bracket_nests_and_spans_lines() {
        let t = lines("f({\n  a[(1)],\n})");
        assert_eq!(matching_bracket(&t, p(0, 1)), Some(p(2, 1)));
        assert_eq!(matching_bracket(&t, p(2, 0)), Some(p(0, 2)));
        assert_eq!(matching_bracket(&t, p(1, 3)), Some(p(1, 7)));
        assert_eq!(matching_bracket(&t, p(0, 0)), None);
        assert_eq!(matching_bracket(&lines("(("), p(0, 0)), None);
        assert_eq!(matching_bracket(&t, p(9, 9)), None);
    }

    #[test]
    fn word_motions() {
        let t = "foo.bar  baz\n\n  qux";
        assert_eq!(go(t, (0, 0), W, 0), Some((0, 3, Ex)));
        assert_eq!(go(t, (0, 0), W, 3), Some((0, 9, Ex)));
        assert_eq!(go(t, (0, 0), BW, 0), Some((0, 9, Ex)));
        assert_eq!(go(t, (0, 9), W, 0), Some((1, 0, Ex)));
        assert_eq!(go(t, (1, 0), W, 0), Some((2, 2, Ex)));
        assert_eq!(go(t, (2, 2), W, 0), Some((2, 5, Ex)));
        assert_eq!(go(t, (2, 5), W, 0), None);
        assert_eq!(go(t, (2, 2), B, 0), Some((1, 0, Ex)));
        assert_eq!(go(t, (1, 0), B, 0), Some((0, 9, Ex)));
        assert_eq!(go(t, (0, 9), B, 2), Some((0, 3, Ex)));
        assert_eq!(
            go(t, (0, 9), Motion::Back { big: true }, 0),
            Some((0, 0, Ex))
        );
        assert_eq!(go(t, (0, 0), B, 0), None);
        assert_eq!(go(t, (0, 0), E, 0), Some((0, 2, In)));
        assert_eq!(go(t, (0, 2), E, 2), Some((0, 6, In)));
        assert_eq!(
            go(t, (0, 0), Motion::End { big: true }, 0),
            Some((0, 6, In))
        );
        assert_eq!(go(t, (0, 11), E, 0), Some((2, 4, In)));
        assert_eq!(go(t, (2, 4), E, 0), None);
        assert_eq!(go("é中 x", (0, 0), E, 0), Some((0, 2, In)));
    }

    #[test]
    fn operator_word_specials() {
        let dw = |t: &str, c: usize, n| {
            dw_target(&lines(t), p(0, c), Some(n), false).map(|t| (t.pos.line, t.pos.col))
        };
        assert_eq!(dw("foo bar\nbaz", 4, 1), Some((0, 7)));
        assert_eq!(dw("foo  \nbaz", 0, 1), Some((0, 5)));
        assert_eq!(dw("foo bar\nbaz", 0, 2), Some((0, 7)));
        assert_eq!(dw("foo\nbar baz", 0, 2), Some((1, 4)));
        assert_eq!(dw("foo bar", 0, 1), Some((0, 4)));
        assert_eq!(dw("\nbaz", 0, 1), Some((1, 0)));
        let cw = |t: &str, c: usize, n| {
            cw_target(&lines(t), p(0, c), Some(n), false).map(|t| (t.pos.col, t.kind))
        };
        assert_eq!(cw("foo bar", 0, 1), Some((2, In)));
        assert_eq!(cw("foo bar", 2, 1), Some((2, In)));
        assert_eq!(cw("foo bar", 0, 2), Some((6, In)));
        assert_eq!(cw("a  bar", 1, 1), Some((3, Ex)));
    }

    #[test]
    fn find_char_on_the_line() {
        let t = "a,bé,c,d";
        let f = |ch, back, till, repeat| {
            Motion::Find(Find {
                ch,
                back,
                till,
                repeat,
            })
        };
        assert_eq!(
            go(t, (0, 0), f(',', false, false, false), 0),
            Some((0, 1, In))
        );
        assert_eq!(
            go(t, (0, 0), f(',', false, false, false), 2),
            Some((0, 5, In))
        );
        assert_eq!(
            go(t, (0, 0), f(',', false, true, false), 0),
            Some((0, 0, In))
        );
        assert_eq!(
            go(t, (0, 0), f(',', false, true, true), 0),
            Some((0, 3, In))
        );
        assert_eq!(
            go(t, (0, 8), f(',', true, false, false), 0),
            Some((0, 7, Ex))
        );
        assert_eq!(
            go(t, (0, 8), f(',', true, true, false), 2),
            Some((0, 6, Ex))
        );
        assert_eq!(go(t, (0, 6), f(',', true, true, true), 0), Some((0, 2, Ex)));
        assert_eq!(go(t, (0, 0), f('z', false, false, false), 0), None);
        assert_eq!(go(t, (0, 0), f(',', false, false, false), 9), None);
        let x = Find {
            ch: ',',
            back: false,
            till: true,
            repeat: true,
        };
        assert!(x.reversed().back);
    }

    /// Text of the object around byte `col` of line `line`, `L:` prefixed when linewise.
    fn obj(t: &str, line: usize, col: usize, key: char, around: bool, n: usize) -> Option<String> {
        let l = lines(t);
        let o = Object::from_key(key).unwrap();
        let r = text_object(&l, p(line, col), o, around, n)?;
        let off = |q: Pos| l[..q.line].iter().map(|s| s.len() + 1).sum::<usize>() + q.col;
        let s = t[off(r.start)..off(r.end)].to_string();
        Some(if r.linewise { format!("L:{s}") } else { s })
    }

    fn some(s: &str) -> Option<String> {
        Some(s.to_string())
    }

    #[test]
    fn word_objects() {
        let t = "  foo.x  bar";
        assert_eq!(obj(t, 0, 3, 'w', false, 1), some("foo"));
        assert_eq!(obj(t, 0, 3, 'W', false, 1), some("foo.x"));
        assert_eq!(obj(t, 0, 7, 'w', false, 1), some("  "));
        assert_eq!(obj(t, 0, 3, 'w', false, 3), some("foo.x"));
        assert_eq!(obj(t, 0, 3, 'W', true, 1), some("foo.x  "));
        assert_eq!(obj(t, 0, 10, 'w', true, 1), some("  bar"));
        assert_eq!(obj(t, 0, 7, 'w', true, 1), some("  bar"));
        assert_eq!(obj("  foo", 0, 2, 'w', true, 1), some("foo"));
        assert_eq!(obj(t, 0, 12, 'w', false, 1), some("bar"));
        assert_eq!(obj("", 0, 0, 'w', false, 1), None);
    }

    #[test]
    fn quote_objects() {
        let t = r#"x = "a\"é" + "b" ;"#;
        assert_eq!(obj(t, 0, 6, '"', false, 1), some(r#"a\"é"#));
        assert_eq!(obj(t, 0, 0, '"', true, 1), some(r#""a\"é" "#));
        assert_eq!(obj(t, 0, 4, '"', false, 1), some(r#"a\"é"#));
        assert_eq!(obj(t, 0, 16, '"', false, 1), some("b"));
        assert_eq!(obj(t, 0, 18, '"', false, 1), None);
        assert_eq!(obj("a 'b'", 0, 0, '\'', true, 1), some(" 'b'"));
        assert_eq!(obj("``", 0, 0, '`', false, 1), some(""));
    }

    #[test]
    fn bracket_objects() {
        let t = "f(a, (b), c)";
        assert_eq!(obj(t, 0, 6, '(', false, 1), some("b"));
        assert_eq!(obj(t, 0, 6, ')', true, 1), some("(b)"));
        assert_eq!(obj(t, 0, 6, 'b', false, 2), some("a, (b), c"));
        assert_eq!(obj(t, 0, 1, '(', false, 1), some("a, (b), c"));
        assert_eq!(obj(t, 0, 11, '(', true, 1), some("(a, (b), c)"));
        assert_eq!(obj(t, 0, 0, '(', false, 1), None);
        assert_eq!(obj("[é]", 0, 1, '[', false, 1), some("é"));
        let block = "a {\n  x {\n  }\n  y\n}";
        assert_eq!(obj(block, 3, 2, 'B', false, 1), some("L:  x {\n  }\n  y"));
        assert_eq!(
            obj(block, 3, 2, '{', true, 1),
            some("{\n  x {\n  }\n  y\n}")
        );
        assert_eq!(obj("{a,\nb\n}", 1, 0, '{', false, 1), some("a,\nb"));
        assert_eq!(obj("{\n}", 0, 0, '{', false, 1), some(""));
    }

    #[test]
    fn tag_objects() {
        let t = "<div a=\"x>y\">\n <div>in<br></div> <i/> t\n</div>";
        assert_eq!(obj(t, 1, 6, 't', false, 1), some("in<br>"));
        assert_eq!(obj(t, 1, 6, 't', true, 1), some("<div>in<br></div>"));
        assert_eq!(
            obj(t, 1, 6, 't', false, 2),
            some("\n <div>in<br></div> <i/> t\n")
        );
        assert_eq!(obj(t, 0, 2, 't', true, 1), some(t));
        assert_eq!(obj("a < b <!-- <p> --> c", 0, 0, 't', false, 1), None);
    }

    #[test]
    fn paragraph_objects() {
        let t = "a\nb\n\n \nc";
        assert_eq!(obj(t, 0, 0, 'p', false, 1), some("L:a\nb"));
        assert_eq!(obj(t, 0, 0, 'p', true, 1), some("L:a\nb\n\n "));
        assert_eq!(obj(t, 2, 0, 'p', false, 1), some("L:\n "));
        assert_eq!(obj(t, 4, 0, 'p', true, 1), some("L:\n \nc"));
        assert_eq!(obj(t, 0, 0, 'p', false, 2), some("L:a\nb\n\n "));
    }
}
