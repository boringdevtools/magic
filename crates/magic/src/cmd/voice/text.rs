//! Pure text handling for `say`: Markdown stripping and chunking.

use std::cmp::Ordering;

/// Longest chunk, in characters.
const MAX: usize = 220;
/// The model babbles for seconds when it gets less text than this (measured: often below 45
/// characters, in both languages and with any guidance).
pub const MIN: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Sentence,
    Paragraph,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    pub text: String,
    pub end: End,
}

/// Words that end in a dot without ending the sentence (lowercase, without that dot). Those of
/// single letters (z.B., e.g.) are found by their form.
const ABBREVIATIONS: [&str; 37] = [
    "abb", "abs", "approx", "art", "bspw", "bzw", "ca", "dr", "etc", "evtl", "fig", "ggf", "hr",
    "inkl", "jr", "kap", "max", "min", "mind", "mio", "mr", "mrd", "mrs", "ms", "nr", "prof",
    "sog", "sr", "st", "str", "tel", "usw", "vgl", "vol", "vs", "zzgl", "exkl",
];
/// Frequent words of one language that are not words of the other (so no "die", "was", "in").
const EN_WORDS: [&str; 24] = [
    "the", "and", "of", "to", "is", "are", "that", "with", "for", "this", "you", "it", "we", "not",
    "have", "be", "as", "on", "but", "they", "can", "from", "what", "or",
];
const DE_WORDS: [&str; 30] = [
    "der", "und", "ist", "das", "nicht", "ich", "wir", "mit", "für", "ein", "eine", "auf", "zu",
    "den", "dem", "sie", "auch", "werden", "wird", "haben", "sind", "es", "oder", "von", "wie",
    "aber", "noch", "bei", "damit", "im",
];
/// What may follow the punctuation that ends a sentence.
const CLOSERS: [char; 10] = ['"', '\'', ')', ']', '”', '“', '’', '‘', '»', '«'];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    De,
}

/// English or German, by counting common words and words with umlauts; `None` on a tie or
/// without evidence. For the whole script, never per chunk.
pub fn guess_lang(text: &str) -> Option<Lang> {
    let (mut en, mut de) = (0usize, 0usize);
    for word in text.split(|c: char| !c.is_alphabetic()) {
        let word = word.to_lowercase();
        en += usize::from(EN_WORDS.contains(&word.as_str()));
        de += usize::from(DE_WORDS.contains(&word.as_str()) || word.contains(['ä', 'ö', 'ü', 'ß']));
    }
    match en.cmp(&de) {
        Ordering::Greater => Some(Lang::En),
        Ordering::Less => Some(Lang::De),
        Ordering::Equal => None,
    }
}

/// Without what the model would read out by name or reject: emoji ("party popper emoji"), its two
/// control characters, and the byte order mark, which also hides a first heading.
pub fn clean(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{e000}' | '\u{e001}' | '\u{feff}' => {}
            // Joiners, variation selectors, keycaps, clocks, symbols and pictographs.
            '\u{200d}'
            | '\u{fe0f}'
            | '\u{20e3}'
            | '\u{231a}'
            | '\u{231b}'
            | '\u{23e9}'..='\u{23fa}'
            | '\u{2600}'..='\u{27bf}'
            | '\u{2b00}'..='\u{2bff}'
            | '\u{1f000}'..='\u{1faff}' => {
                let next = chars.peek().copied();
                if out.ends_with(' ') {
                    out.pop();
                } else if out.ends_with(char::is_alphanumeric)
                    && next.is_some_and(char::is_alphanumeric)
                {
                    out.push(' ');
                }
            }
            c => out.push(c),
        }
    }
    out
}

/// Without `<!-- … -->`, also over several lines.
fn without_comments(mut text: &str) -> String {
    let mut out = String::new();
    while let Some((before, rest)) = text.split_once("<!--")
        && let Some((_, after)) = rest.split_once("-->")
    {
        out.push_str(before);
        text = after;
    }
    out + text
}

/// A line of only `-`, `=`, `*` or `_`: a rule, or the underline of a heading.
fn is_rule(line: &str) -> bool {
    let t = line.trim();
    t.len() >= 3
        && ['-', '=', '*', '_']
            .iter()
            .any(|&m| t.chars().all(|c| c == m))
}

/// The number and text of a `1. ` or `1) ` list item.
fn numbered(line: &str) -> Option<(usize, &str)> {
    let rest = line.trim_start_matches(|c: char| c.is_ascii_digit());
    let n = line[..line.len() - rest.len()].parse().ok()?;
    Some((n, rest.strip_prefix(['.', ')'])?.strip_prefix(' ')?))
}

/// A list item or heading without a mark at its end becomes a sentence, else it runs into the
/// text after it.
fn end_item(out: &mut String) {
    let end = out.trim_end().len();
    let last = out[..end].trim_end_matches(CLOSERS).chars().next_back();
    if last.is_some_and(|c| !matches!(c, '.' | '!' | '?' | '…' | ':' | ';' | ',')) {
        out.insert(end, '.');
    }
}

/// The row of a table as a sentence; empty for the line below its head.
fn table_row(line: &str) -> Option<String> {
    let cells = line.trim_end().strip_prefix('|')?.trim_end_matches('|');
    if cells.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ')) {
        return Some(String::new());
    }
    let cells: Vec<&str> = cells
        .split('|')
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .collect();
    Some(format!("{}.", cells.join(", ")))
}

/// Drop Markdown markers that must not be read aloud; for `.md` input, before [`chunks`].
pub fn strip_markdown(md: &str) -> String {
    // Code blocks first, so that nothing inside one counts as a link definition.
    let mut lines = Vec::new();
    let mut fence: Option<(char, usize)> = None;
    let mut quoted = false;
    for line in without_front_matter(md).lines() {
        // Inside a code block `>` is code, unless the block itself is quoted; then it ends with
        // the quote.
        let line = match unquote(line) {
            Some(rest) if fence.is_none() || quoted => {
                quoted = true;
                rest
            }
            Some(_) => line,
            None => {
                if quoted {
                    fence = None;
                }
                quoted = false;
                line
            }
        };
        let t = line.trim_start();
        if let Some((mark, len)) = fence {
            let rest = t.trim_start_matches(mark);
            if t.len() - rest.len() >= len && rest.trim().is_empty() {
                fence = None;
            }
        } else if let Some(open) = fence_opener(t) {
            fence = Some(open);
            // A code block separates paragraphs.
            lines.push("");
        } else {
            lines.push(line);
        }
    }
    let text = without_comments(&lines.join("\n"));
    let lines: Vec<&str> = text.lines().collect();
    let labels: Vec<String> = lines
        .iter()
        .filter_map(|l| definition_label(l.trim_start()))
        .collect();

    let mut out = String::new();
    // In a list item, and the number of the last numbered one.
    let mut item = false;
    let mut last = 0;
    for (i, &line) in lines.iter().enumerate() {
        let t = line.trim_start();
        let bulleted = bullet(t);
        // "1. Mai" alone is a date.
        let number = numbered(t).filter(|&(n, _)| {
            n == last + 1
                && (n > 1
                    || lines[i + 1..]
                        .iter()
                        .any(|l| numbered(l.trim_start()).is_some_and(|x| x.0 == 2)))
        });
        let blank = t.is_empty() || is_rule(t) || definition_label(t).is_some();
        if item && (blank || bulleted.is_some() || number.is_some() || t.starts_with('#')) {
            end_item(&mut out);
            item = false;
        }
        if blank {
            out.push('\n');
            continue;
        }
        if let Some(row) = table_row(t) {
            if !row.is_empty() {
                out.push_str(&inline(&row, &labels));
                out.push('\n');
            }
            continue;
        }
        let hashes = t.len() - t.trim_start_matches('#').len();
        let rest = &t[hashes..];
        if (1..=6).contains(&hashes) && (rest.is_empty() || rest.starts_with(char::is_whitespace)) {
            // A heading is its own paragraph.
            let mut title = rest.trim();
            let open = title.trim_end_matches('#');
            if open.is_empty() || open.ends_with(char::is_whitespace) {
                title = open.trim_end();
            }
            out.push('\n');
            out.push_str(&inline(title, &labels));
            out.push_str("\n\n");
            last = 0;
        } else if let Some((n, rest)) = number {
            // "1." would be read as "first".
            out.push_str(&format!("{n}: {}\n", inline(rest, &labels)));
            (item, last) = (true, n);
        } else {
            out.push_str(&inline(bulleted.unwrap_or(line), &labels));
            out.push('\n');
            item |= bulleted.is_some();
        }
    }
    if item {
        end_item(&mut out);
    }
    out
}

/// Without a YAML block between `---` lines at the start. A blank line after the first `---`
/// makes it a rule instead.
fn without_front_matter(md: &str) -> &str {
    let mut lines = md.split_inclusive('\n');
    let Some(first) = lines.next().filter(|l| l.trim_end() == "---") else {
        return md;
    };
    let mut end = first.len();
    for (i, line) in lines.enumerate() {
        end += line.len();
        if i == 0 && line.trim().is_empty() {
            break;
        }
        if matches!(line.trim_end(), "---" | "...") {
            return &md[end..];
        }
    }
    md
}

/// The line without its `>` quote markers; `None` when it has none.
fn unquote(line: &str) -> Option<&str> {
    let mut rest = line.trim_start().strip_prefix('>')?.trim_start();
    while let Some(deeper) = rest.strip_prefix('>') {
        rest = deeper.trim_start();
    }
    Some(rest)
}

/// The text after a `- `, `+ ` or `* ` list marker.
fn bullet(line: &str) -> Option<&str> {
    line.strip_prefix(['-', '+', '*'])?.strip_prefix(' ')
}

/// The mark and length of a code fence opening on this line, also as a list item.
fn fence_opener(line: &str) -> Option<(char, usize)> {
    let t = bullet(line)
        .or_else(|| numbered(line).map(|n| n.1))
        .unwrap_or(line)
        .trim_start();
    let mark = t.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let info = t.trim_start_matches(mark);
    let len = t.len() - info.len();
    // ```` ```ls``` ```` is inline code.
    (len >= 3 && !(mark == '`' && info.contains('`'))).then_some((mark, len))
}

/// The lowercased label of `[label]: target`, optionally with a quoted title. The target must
/// look like a URL or a path; `[Alice]: Yes.` is narration.
fn definition_label(line: &str) -> Option<String> {
    let (label, rest) = line.strip_prefix('[')?.split_once("]:")?;
    let mut words = rest.split_whitespace();
    let target = words.next()?;
    let extension = target.rsplit_once('.').is_some_and(|(name, ext)| {
        !name.is_empty() && !ext.is_empty() && ext.chars().all(|c| c.is_ascii_alphanumeric())
    });
    let url = target.starts_with(['<', '#']) || target.starts_with("mailto:");
    let titled = words.next().is_none_or(|w| w.starts_with(['"', '\'', '(']));
    ((url || extension || target.contains('/')) && titled).then(|| label.to_lowercase())
}

/// Links become their text; backticks and emphasis marks go, code span contents stay as is.
fn inline(line: &str, labels: &[String]) -> String {
    let c: Vec<char> = links(&line.chars().collect::<Vec<_>>(), labels)
        .chars()
        .collect();
    let mut out = String::new();
    let mut text = 0;
    let mut i = 0;
    while i < c.len() {
        match code_span(&c, i) {
            Some((content, end)) => {
                out.push_str(&emphasis(&c[text..i]));
                out.extend(&c[content]);
                i = end;
                text = end;
            }
            None => i += run(&c, i),
        }
    }
    out.push_str(&emphasis(&c[text..]));
    out
}

/// Number of characters equal to `c[i]` from `i` on.
fn run(c: &[char], i: usize) -> usize {
    c[i..].iter().take_while(|&&x| x == c[i]).count()
}

/// The content range and end of a code span opening at `i`.
fn code_span(c: &[char], i: usize) -> Option<(std::ops::Range<usize>, usize)> {
    if c[i] != '`' {
        return None;
    }
    let n = run(c, i);
    let mut j = i + n;
    while j < c.len() {
        let m = run(c, j);
        if c[j] == '`' && m == n {
            return Some((i + n..j, j + m));
        }
        j += m;
    }
    None
}

/// Remove stray backticks, emphasis `*` and `_` pairs around whole words.
fn emphasis(c: &[char]) -> String {
    let before = |i: usize| i.checked_sub(1).map(|i| c[i]);
    let after = |i: usize| c.get(i).copied();
    let space = |x: Option<char>| x.is_some_and(char::is_whitespace);
    let word = |x: Option<char>| x.is_some_and(char::is_alphanumeric);
    let digit = |x: Option<char>| x.is_some_and(|x| x.is_ascii_digit());
    let mut keep: Vec<bool> = c.iter().map(|&x| x != '`').collect();
    // Unmatched `_` openers: start and length.
    let mut open: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i < c.len() {
        let n = run(c, i);
        let (prev, next) = (before(i), after(i + n));
        if c[i] == '*' {
            let times = (space(prev) && space(next)) || (digit(prev) && digit(next));
            let glob = n == 1
                && prev.is_none_or(|p| p.is_whitespace() || p == '(' || p == '/')
                && next == Some('.')
                && word(after(i + 2));
            if !times && !glob {
                keep[i..i + n].fill(false);
            }
        } else if c[i] == '_' {
            let closes = !word(next) && prev.is_some() && !space(prev);
            match open.iter().rposition(|&(_, len)| len == n) {
                Some(at) if closes => {
                    keep[open[at].0..open[at].0 + n].fill(false);
                    keep[i..i + n].fill(false);
                    open.truncate(at);
                }
                _ if !word(prev) && next.is_some() && !space(next) => open.push((i, n)),
                _ => {}
            }
        }
        i += n;
    }
    c.iter()
        .zip(keep)
        .filter_map(|(&x, k)| k.then_some(x))
        .collect()
}

/// `[text](url)`, `![alt](url)`, `[text][]` and `[text][label]` with a defined label become
/// their text. Code spans are left alone.
fn links(c: &[char], labels: &[String]) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < c.len() {
        if c[i] == '`' {
            let end = code_span(c, i).map_or(i + run(c, i), |(_, end)| end);
            out.extend(&c[i..end]);
            i = end;
            continue;
        }
        let open = if c[i] == '!' { i + 1 } else { i };
        if c.get(open) == Some(&'[')
            && let Some(close) = closing(c, open, '[', ']')
        {
            let target = match c.get(close + 1) {
                Some('(') => closing(c, close + 1, '(', ')'),
                Some('[') => closing(c, close + 1, '[', ']').filter(|&end| {
                    let label: String = c[close + 2..end].iter().collect();
                    label.is_empty() || labels.contains(&label.to_lowercase())
                }),
                _ => None,
            };
            if let Some(end) = target {
                out.push_str(&links(&c[open + 1..close], labels));
                i = end + 1;
                continue;
            }
        }
        out.push(c[i]);
        i += 1;
    }
    out
}

/// Index of the bracket closing the one at `from`.
fn closing(c: &[char], from: usize, open: char, close: char) -> Option<usize> {
    let mut depth = 0usize;
    for (i, &ch) in c.iter().enumerate().skip(from) {
        if ch == open {
            depth += 1;
        } else if ch == close {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
    }
    None
}

/// What the model gets, one by one: about [`MIN`] to [`MAX`] characters each. Only a whole text
/// that is shorter stays below, and only a joined short piece goes above.
pub fn chunks(text: &str) -> Vec<Chunk> {
    let short = |c: &Chunk| c.text.chars().count() < MIN;
    let mut out: Vec<Chunk> = Vec::new();
    // A short one, like a heading, that waits for the text after it.
    let mut waiting: Option<Chunk> = None;
    for mut chunk in split(text) {
        if let Some(before) = waiting.take() {
            chunk = joined(before, chunk);
        }
        if !short(&chunk) {
            out.push(chunk);
        } else if let Some(last) = out.pop_if(|l| l.end == End::Sentence) {
            // The rest of a paragraph.
            out.push(joined(last, chunk));
        } else {
            waiting = Some(chunk);
        }
    }
    if let Some(rest) = waiting {
        let rest = match out.pop() {
            Some(last) => joined(last, rest),
            None => rest,
        };
        out.push(rest);
    }
    out
}

fn joined(mut a: Chunk, b: Chunk) -> Chunk {
    if a.end == End::Paragraph {
        end_item(&mut a.text);
    }
    Chunk {
        text: format!("{} {}", a.text, b.text),
        end: b.end,
    }
}

/// Paragraphs, then sentences, packed to at most [`MAX`] characters.
fn split(text: &str) -> Vec<Chunk> {
    let mut out = Vec::new();
    let mut words: Vec<&str> = Vec::new();
    // The extra empty line closes the last paragraph.
    for line in text.lines().chain([""]) {
        if !line.trim().is_empty() {
            words.extend(line.split_whitespace());
            continue;
        }
        let units = split_after(&words, ends_sentence)
            .into_iter()
            .flat_map(|s| fit(&s))
            .filter(|u| speakable(u));
        let packed = pack(units);
        let last = packed.len().saturating_sub(1);
        out.extend(packed.into_iter().enumerate().map(|(i, text)| Chunk {
            // Else spelled out: "h t t p s doppelpunkt slash slash".
            text: text.replace("https://", "").replace("http://", ""),
            end: if i == last {
                End::Paragraph
            } else {
                End::Sentence
            },
        }));
        words.clear();
    }
    out
}

/// Whether there is anything to say (not only punctuation or emoji).
fn speakable(s: &str) -> bool {
    s.chars().any(char::is_alphanumeric)
}

/// Join `words` with spaces, starting a new piece after each word that `ends` one.
fn split_after(words: &[&str], ends: fn(&str) -> bool) -> Vec<String> {
    words
        .split_inclusive(|w| ends(w))
        .map(|piece| piece.join(" "))
        .collect()
}

fn ends_sentence(word: &str) -> bool {
    let w = word.trim_end_matches(CLOSERS);
    if w.ends_with(['!', '?', '…']) {
        return true;
    }
    let Some(stem) = w.strip_suffix('.') else {
        return false;
    };
    let stem = stem.trim_start_matches(|c: char| !c.is_alphanumeric());
    let mut parts = stem.split('.');
    // "J.", "z.B.", "a.m."
    let letters = parts.all(|p| {
        let mut c = p.chars();
        c.next().is_some_and(char::is_alphabetic) && c.next().is_none()
    });
    // An ordinal or date like "3. Mai" or "24.12."; a year or amount ends its sentence.
    let day = |p: &str| (1..=2).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit());
    let date = |(d, m): (&str, &str)| day(d) && day(m) && m.len() == 2;
    let ordinal = day(stem) || stem.split_once('.').is_some_and(date);
    !(letters || ordinal || ABBREVIATIONS.contains(&stem.to_lowercase().as_str()))
}

fn ends_clause(word: &str) -> bool {
    word.ends_with([';', ':', ','])
}

/// A sentence as pieces of at most [`MAX`] characters: whole, else by clause, else by word,
/// else (a very long URL) by character.
fn fit(sentence: &str) -> Vec<String> {
    if sentence.chars().count() <= MAX {
        return vec![sentence.to_string()];
    }
    let words: Vec<&str> = sentence.split(' ').collect();
    split_after(&words, ends_clause)
        .iter()
        .flat_map(|clause| {
            if clause.chars().count() <= MAX {
                return vec![clause.clone()];
            }
            pack(clause.split(' ').flat_map(|word| {
                let chars: Vec<char> = word.chars().collect();
                chars.chunks(MAX).map(String::from_iter).collect::<Vec<_>>()
            }))
        })
        .collect()
}

/// Greedily join neighbors with a space while the result stays within [`MAX`] characters.
fn pack(units: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut len = 0;
    for unit in units {
        let n = unit.chars().count();
        match out.last_mut() {
            Some(last) if len + 1 + n <= MAX => {
                last.push(' ');
                last.push_str(&unit);
                len += 1 + n;
            }
            _ => {
                out.push(unit);
                len = n;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(s: &str) -> Vec<String> {
        split(s).into_iter().map(|c| c.text).collect()
    }

    /// A sentence of exactly `n` characters.
    fn sentence(n: usize) -> String {
        format!("A{}.", "a".repeat(n - 2))
    }

    #[test]
    fn packs_sentences_to_220() {
        let (a, b) = (sentence(110), sentence(109));
        assert_eq!(texts(&format!("{a} {b}")), [format!("{a} {b}")]);
        let c = sentence(110);
        assert_eq!(texts(&format!("{a}\n{c}")), [a.clone(), c]);
        assert_eq!(texts("One!  Two?\nThree…"), ["One! Two? Three…"]);
    }

    #[test]
    fn short_pieces_join_their_neighbor() {
        let got = |s: &str| -> Vec<(String, End)> {
            chunks(s).into_iter().map(|c| (c.text, c.end)).collect()
        };
        let (long, p) = (sentence(200), End::Paragraph);
        // Headings go with the text below them, also two in a row.
        assert_eq!(
            got(&format!("Title\n\nPart one:\n\n{long}\n\n{long}")),
            [(format!("Title. Part one: {long}"), p), (long.clone(), p)]
        );
        // The rest of a paragraph, and the end of the text, go with what is before them.
        assert_eq!(
            got(&format!("{long} It is a rest.\n\n{long}\n\nBye!")),
            [
                (format!("{long} It is a rest."), p),
                (format!("{long} Bye!"), p)
            ]
        );
        assert_eq!(
            got(&format!("{long} {} {long}", sentence(30))),
            [
                (format!("{long} {}", sentence(30)), End::Sentence),
                (long.clone(), p)
            ]
        );
        assert_eq!(got("Hi\n\nyou"), [("Hi. you".into(), p)]);
        assert_eq!(got(&sentence(MIN)).len(), 1);
    }

    #[test]
    fn keeps_abbreviations() {
        // Each first part fills the chunk so far that a wrong split shows up as a chunk end.
        let pad = "x".repeat(200);
        for s in [
            "z.B. heute",
            "Z. B. heute",
            "d.h. morgen",
            "Dr. Who",
            "(e.g. this)",
            "i.e. that",
            "Mr. Smith",
            "J. Doe",
            "am 3. Mai",
            "version 3.5 now",
            "ca. 5",
            "bzw. morgen",
            "Nr. 5",
            "u.a. hier",
            "24.12. ist",
            "Mrs. Smith",
            "vs. them",
        ] {
            let head = s.split(' ').next().unwrap();
            let got = texts(&format!("{pad} {s} and more words to overflow."));
            assert!(
                !got[0].ends_with(head),
                "split after {head:?} in {s:?}: {got:?}"
            );
            // Unsplit, the sentence is over the limit and is cut at a space near the end.
            assert!(got[0].chars().count() > 210, "{s:?}: {got:?}");
        }
        // A decimal at the end of a sentence still ends it.
        let a = format!("{pad} is 3.5.");
        assert_eq!(
            texts(&format!("{a} Next one here.")),
            [a, "Next one here.".into()]
        );
    }

    #[test]
    fn splits_long_sentence_at_comma_then_space() {
        for sep in [',', ';', ':'] {
            let a = format!("{}{sep}", "word ".repeat(30).trim_end());
            let b = format!("{}.", "more ".repeat(30).trim_end());
            assert_eq!(texts(&format!("{a} {b}")), [a, b]);
        }
        let long = format!("{}.", "word ".repeat(100).trim_end());
        let got = texts(&long);
        assert_eq!(got.len(), 3);
        assert!(got.iter().all(|c| c.chars().count() <= MAX));
        assert_eq!(got.join(" "), long);
        // A number with a decimal comma is not a clause break.
        let got = texts(&format!("{} 3,5 {}", "a".repeat(200), "b".repeat(30)));
        assert!(got[0].ends_with("3,5"), "{got:?}");
    }

    #[test]
    fn paragraph_end_marked() {
        let c = split("One.\nStill one.\n  \n\nTwo. 🎉\r\n\r\n***\n\nThree.");
        let got: Vec<_> = c.iter().map(|c| (c.text.as_str(), c.end)).collect();
        assert_eq!(
            got,
            [
                ("One. Still one.", End::Paragraph),
                ("Two.", End::Paragraph),
                ("Three.", End::Paragraph),
            ]
        );
        let c = split(&format!("{} {}", sentence(150), sentence(150)));
        assert_eq!((c[0].end, c[1].end), (End::Sentence, End::Paragraph));
    }

    #[test]
    fn markdown_stripped() {
        let md = "# Title #\nSome **bold** and *it* with `code` in C#.\n\n```sh\nrm -rf x\n```\n~~~\nmore\n~~~\n\
                  See [the docs](https://example.com/a_(b)) and ![a cat](cat.png), [ref][1].\n\n[1]: https://x.y\n\
                  * item [1] is 2*3";
        let got = texts(&strip_markdown(md));
        assert_eq!(
            got,
            [
                "Title",
                "Some bold and it with code in C#.",
                "See the docs and a cat, ref.",
                "item [1] is 2*3.",
            ]
        );
        assert_eq!(strip_markdown("[![a](b.png)](https://c)").trim(), "a");
        assert_eq!(strip_markdown("[open](x").trim(), "[open](x");
        assert_eq!(
            strip_markdown("[Note]: keep this").trim(),
            "[Note]: keep this"
        );
        assert_eq!(strip_markdown("[a]: <b> \"A title\"").trim(), "");
    }

    fn spoken(md: &str) -> String {
        strip_markdown(md).trim().to_string()
    }

    #[test]
    fn markdown_edge_cases() {
        // A backtick in the info string: inline code, not a fence.
        assert_eq!(
            texts(&strip_markdown("```ls``` lists files.\n\nThe rest.")),
            ["ls lists files.", "The rest."]
        );
        // Fences after a list marker; the closer is as long as the opener, without info string.
        for md in [
            "- ```\ncode\n  ```\nAfter.",
            "1. ~~~sh\ncode\n~~~\nAfter.",
            "````\n```\ncode\n```rust\n`````\nAfter.",
        ] {
            assert_eq!(spoken(md), "After.", "{md:?}");
        }
        // Definitions only with a URL or path as target.
        for keep in ["[Alice]: Yes.", "[Bob]: No", "[Note]: keep this"] {
            assert_eq!(spoken(keep), keep);
        }
        for drop in [
            "[a]: https://x.y",
            "[a]: ./img.png",
            "[a]: cat.png 'Cat'",
            "[a]: #top",
        ] {
            assert_eq!(spoken(drop), "", "{drop:?}");
        }
        // Reference links only for an empty or defined label, never inside code.
        assert_eq!(
            spoken("matrix[i][j] and [a][] [b][Ref]\n\n[ref]: /x"),
            "matrix[i][j] and a b"
        );
        assert_eq!(
            spoken("Run `m[i][] *p [x](y) _a_` now."),
            "Run m[i][] *p [x](y) _a_ now."
        );
        // Stars that are not emphasis.
        for keep in ["2 * 3 = 6", "2 ** 8", "All *.rs files in src/*.rs (*.md)."] {
            assert_eq!(spoken(keep), keep);
        }
        assert_eq!(spoken("**bold**. *it*."), "bold. it.");
        // Bullets and underscore emphasis around whole words.
        assert_eq!(
            spoken("- one\n+ two\n  * three\n-5 degrees"),
            "one.\ntwo.\nthree\n-5 degrees."
        );
        assert_eq!(
            spoken("_it_, __very bold__ (_x y_) snake_case_name _private a_b"),
            "it, very bold (x y) snake_case_name _private a_b"
        );
    }

    #[test]
    fn markdown_front_matter_and_quotes() {
        let md = "---\ntitle: A talk\ntags: [a]\n---\nHello.\n\n> Quoted *text*\n> goes on.\n>\n>> - Deeper.";
        assert_eq!(
            texts(&strip_markdown(md)),
            ["Hello.", "Quoted text goes on.", "Deeper."]
        );
        assert_eq!(spoken("---\na: 1\n...\nBody."), "Body.");
        // A rule, or an opener that is never closed, is not front matter.
        assert_eq!(texts(&strip_markdown("---\n\nOne.\n\n---\n")), ["One."]);
        assert_eq!(spoken("---\nOne."), "One.");
        assert_eq!(spoken("a > b"), "a > b");
        // Code in a quote is code; a `>` inside a code block does not end it.
        assert_eq!(spoken("> ```\n> code\n> ```\nAfter."), "After.");
        assert_eq!(spoken("```\n> ```\ncode\n```\nAfter."), "After.");
    }

    #[test]
    fn numbers_end_sentences_but_ordinals_do_not() {
        let ends = |s: &str| {
            let words: Vec<_> = s.split_whitespace().collect();
            split_after(&words, ends_sentence)
        };
        assert_eq!(
            ends("Born in 2024. Then 100. Yes"),
            ["Born in 2024.", "Then 100.", "Yes"]
        );
        for one in ["Am 3. Mai, am 21. Juni", "Am 24.12. ist Pause"] {
            assert_eq!(ends(one), [one]);
        }
    }

    #[test]
    fn lists_are_sentences() {
        assert_eq!(
            texts(&strip_markdown(
                "We need:\n- Setup\n- a build\n  that works\n* \"Go!\"\n- Why?\n\nDone"
            )),
            ["We need: Setup. a build that works. \"Go!\" Why?", "Done"]
        );
        // "1." would be read as "erste".
        for md in ["1. Bauen\n2. Testen", "1) Bauen\n\n2) Testen."] {
            assert_eq!(texts(&strip_markdown(md)).join(" "), "1: Bauen. 2: Testen.");
        }
        for date in ["1. Mai ist frei.", "Wir starten am\n3. Mai."] {
            assert_eq!(spoken(date), date);
        }
    }

    #[test]
    fn notes_rules_and_tables() {
        assert_eq!(
            texts(&strip_markdown(
                "<!-- show\n\nthe demo -->\nHi <!-- x -->there."
            )),
            ["Hi there."]
        );
        assert_eq!(spoken("a <!-- b"), "a <!-- b");
        assert_eq!(
            texts(&strip_markdown("Intro\n===\nHello.\n\nMore\n---\nText.")),
            ["Intro", "Hello.", "More", "Text."]
        );
        assert_eq!(
            texts(&strip_markdown(
                "| Plan | Price |\n|:---|---:|\n| Pro | 5 € |"
            )),
            ["Plan, Price. Pro, 5 €."]
        );
        // The quote ends, and with it the code block in it.
        assert_eq!(spoken("> ```\n> ls\n\nStill here."), "Still here.");
    }

    #[test]
    fn emoji_and_url_schemes_are_not_read_out() {
        assert_eq!(
            clean("\u{feff}# 🎉 Hi ❤️ you 👩‍💻! 1️⃣ Go✅now\u{e000} ⏰"),
            "# Hi you! 1 Go now"
        );
        assert_eq!(clean("Kaffee & Kuchen → 5 °C™"), "Kaffee & Kuchen → 5 °C™");
        assert_eq!(
            texts("See (https://a.b/c) or http://d.e now."),
            ["See (a.b/c) or d.e now."]
        );
    }

    #[test]
    fn guesses_en_de_and_tie() {
        assert_eq!(guess_lang("The cat is on the table."), Some(Lang::En));
        assert_eq!(
            guess_lang("Die Katze ist nicht auf dem Tisch."),
            Some(Lang::De)
        );
        assert_eq!(guess_lang("Schöne Grüße"), Some(Lang::De));
        let de = "Wir deployen das Feature mit dem neuen Build Tool und der Cloud Pipeline, \
                  damit das Team Code Review, Pull Request und Release nicht manuell macht.";
        assert_eq!(guess_lang(de), Some(Lang::De));
        let en = "We ship the Zeitgeist of the Autobahn with a Kindergarten and Müller \
                  from Köln, and it is not a Doppelgänger.";
        assert_eq!(guess_lang(en), Some(Lang::En));
        for none in ["", "Berlin 2024!", "the und", "die was in an"] {
            assert_eq!(guess_lang(none), None, "{none:?}");
        }
    }

    #[test]
    fn empty_text_is_no_split() {
        for s in ["", "  \n\n ", "🎉 🎊!", "... --- ???", "\n\n—\n\n"] {
            assert_eq!(split(s), [], "{s:?}");
        }
        assert_eq!(split(&strip_markdown("```\ncode\n```")), []);
        assert_eq!(split(&"🎉".repeat(500)), []);
    }

    #[test]
    fn unicode_never_split_inside_char() {
        // 220 characters, 440 bytes: one chunk.
        let s = "ä".repeat(MAX);
        assert_eq!(texts(&s), std::slice::from_ref(&s));
        let got = texts(&"ö".repeat(500));
        let lens: Vec<_> = got.iter().map(|c| c.chars().count()).collect();
        assert_eq!(lens, [220, 220, 60]);
        let url = format!(
            "See https://example.com/{}?q=a,b:c. Done.",
            "é/".repeat(300)
        );
        let got = texts(&url);
        assert!(got.iter().all(|c| c.chars().count() <= MAX), "{got:?}");
        assert_eq!(
            got.concat().replace(' ', ""),
            url.replace(' ', "").replace("https://", "")
        );
    }
}
