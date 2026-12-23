//! Pure text handling for `say`: Markdown stripping and chunking.

/// Longest chunk, in characters.
const MAX: usize = 220;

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

/// Words that end in a dot without ending the sentence (lowercase, without that dot).
const ABBREVIATIONS: [&str; 6] = ["z.b", "d.h", "dr", "e.g", "i.e", "mr"];

/// Drop Markdown markers that must not be read aloud; for `.md` input, before [`chunks`].
pub fn strip_markdown(md: &str) -> String {
    let mut out = String::new();
    let mut fence: Option<&str> = None;
    for line in md.lines() {
        let t = line.trim_start();
        if let Some(f) = fence {
            if t.starts_with(f) {
                fence = None;
            }
            continue;
        }
        if let Some(f) = ["```", "~~~"].into_iter().find(|f| t.starts_with(f)) {
            fence = Some(f);
            // A code block separates paragraphs.
            out.push('\n');
            continue;
        }
        if is_link_definition(t) {
            out.push('\n');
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
            out.push_str(&inline(title));
            out.push_str("\n\n");
        } else {
            out.push_str(&inline(line));
            out.push('\n');
        }
    }
    out
}

/// `[ref]: target`, optionally with a quoted title; other text after the colon is narration.
fn is_link_definition(line: &str) -> bool {
    let Some((_, rest)) = line.strip_prefix('[').and_then(|l| l.split_once("]:")) else {
        return false;
    };
    let mut words = rest.split_whitespace();
    words.next().is_some() && words.next().is_none_or(|w| w.starts_with(['"', '\'', '(']))
}

/// Backticks, `*` (not between digits) and link targets.
fn inline(line: &str) -> String {
    let c: Vec<char> = links(&line.chars().collect::<Vec<_>>()).chars().collect();
    let digit = |i: Option<usize>| i.and_then(|i| c.get(i)).is_some_and(char::is_ascii_digit);
    c.iter()
        .enumerate()
        .filter(|&(i, &ch)| {
            ch != '`' && (ch != '*' || (digit(i.checked_sub(1)) && digit(Some(i + 1))))
        })
        .map(|(_, &ch)| ch)
        .collect()
}

/// `[text](url)`, `![alt](url)` and `[text][ref]` become their text.
fn links(c: &[char]) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < c.len() {
        let open = if c[i] == '!' { i + 1 } else { i };
        if c.get(open) == Some(&'[')
            && let Some(close) = closing(c, open, '[', ']')
        {
            let target = match c.get(close + 1) {
                Some('(') => closing(c, close + 1, '(', ')'),
                Some('[') => closing(c, close + 1, '[', ']'),
                _ => None,
            };
            if let Some(end) = target {
                out.push_str(&links(&c[open + 1..close]));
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

/// Paragraphs, then sentences, packed to at most [`MAX`] characters.
pub fn chunks(text: &str) -> Vec<Chunk> {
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
            text,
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
    let w = word.trim_end_matches(['"', '\'', ')', ']', '”', '“', '’', '‘', '»', '«']);
    if w.ends_with(['!', '?', '…']) {
        return true;
    }
    let Some(stem) = w.strip_suffix('.') else {
        return false;
    };
    let stem = stem.trim_start_matches(|c: char| !c.is_alphanumeric());
    let mut chars = stem.chars();
    let single_letter = chars.next().is_some_and(char::is_alphabetic) && chars.next().is_none();
    let number = !stem.is_empty() && stem.chars().all(|c| c.is_ascii_digit());
    !(single_letter || number || ABBREVIATIONS.contains(&stem.to_lowercase().as_str()))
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
        chunks(s).into_iter().map(|c| c.text).collect()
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
        let c = chunks("One.\nStill one.\n  \n\nTwo. 🎉\r\n\r\n***\n\nThree.");
        let got: Vec<_> = c.iter().map(|c| (c.text.as_str(), c.end)).collect();
        assert_eq!(
            got,
            [
                ("One. Still one.", End::Paragraph),
                ("Two.", End::Paragraph),
                ("Three.", End::Paragraph),
            ]
        );
        let c = chunks(&format!("{} {}", sentence(150), sentence(150)));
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
                "item [1] is 2*3",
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

    #[test]
    fn empty_text_is_no_chunks() {
        for s in ["", "  \n\n ", "🎉 🎊!", "... --- ???", "\n\n—\n\n"] {
            assert_eq!(chunks(s), [], "{s:?}");
        }
        assert_eq!(chunks(&strip_markdown("```\ncode\n```")), []);
        assert_eq!(chunks(&"🎉".repeat(500)), []);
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
        assert_eq!(got.concat().replace(' ', ""), url.replace(' ', ""));
    }
}
