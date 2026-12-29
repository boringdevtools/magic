//! The file of one search: Markdown that people read on GitHub, that Claude writes and that this
//! module changes by single lines only. Pure.

/// More than this is not a short answer with its sources any more.
pub const MAX_BYTES: usize = 50 * 1024;

const STAR: &str = "★";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Source {
    pub n: u32,
    pub title: String,
    pub url: String,
    /// The engines that found it.
    pub by: String,
    pub kept: bool,
    pub quote: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Note {
    pub question: String,
    pub date: String,
    pub status: String,
    pub tags: Vec<String>,
    /// The Claude account it belongs to, a name of `claude.toml`.
    pub account: String,
    pub answer: String,
    pub unsure: String,
    pub sources: Vec<Source>,
    pub searches: Vec<String>,
}

/// One line without what would end a table, a link or the front matter.
pub fn line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn yaml(text: &str) -> String {
    let text = line(text);
    let plain = text.starts_with(|c: char| c.is_alphanumeric())
        && !text.contains(": ")
        && !text.contains(" #")
        && !text.ends_with(':')
        && !["true", "false", "null", "yes", "no"].contains(&text.to_lowercase().as_str())
        && text.parse::<f64>().is_err();
    if plain {
        text
    } else {
        format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

fn unyaml(text: &str) -> String {
    let text = text.trim();
    let inner = text.strip_prefix('"').and_then(|t| t.strip_suffix('"'));
    match inner {
        Some(t) => {
            let mut out = String::new();
            let mut chars = t.chars();
            while let Some(c) = chars.next() {
                out.push(if c == '\\' {
                    chars.next().unwrap_or('\\')
                } else {
                    c
                });
            }
            out
        }
        None => match text.strip_prefix('\'').and_then(|t| t.strip_suffix('\'')) {
            Some(t) => t.replace("''", "'"),
            None => text.to_owned(),
        },
    }
}

pub fn new(question: &str, date: &str, tags: &[String]) -> String {
    let tags = tags.iter().map(|t| tag(t)).collect::<Vec<_>>().join(", ");
    format!(
        "---\nquestion: {}\ndate: {date}\nstatus: open\ntags: [{tags}]\n---\n\n## Answer\n\n## Unsure\n\n## Sources\n\n## Searches\n",
        yaml(question)
    )
}

fn tag(text: &str) -> String {
    let ok = |c: char| {
        if c.is_alphanumeric() {
            c.to_ascii_lowercase()
        } else {
            '-'
        }
    };
    text.trim().chars().map(ok).collect()
}

/// `Does the BFSG apply to a small shop?` -> `bfsg-apply-small-shop`.
pub fn slug(question: &str) -> String {
    const SMALL: &[&str] = &[
        "a", "an", "the", "is", "are", "do", "does", "to", "of", "in", "for", "on", "and", "or",
        "what", "how", "can", "i", "my", "der", "die", "das", "ein", "eine", "ist", "sind", "wie",
        "was", "ich", "mein", "und", "oder", "für", "im", "zu", "it", "with",
    ];
    let words = |skip: bool| {
        let text = question.to_lowercase();
        let mut out = String::new();
        for w in text.split(|c: char| !c.is_alphanumeric()) {
            if w.is_empty() || (skip && SMALL.contains(&w)) {
                continue;
            }
            let w: String = w
                .chars()
                .map(|c| match c {
                    'ä' => "ae".into(),
                    'ö' => "oe".into(),
                    'ü' => "ue".into(),
                    'ß' => "ss".into(),
                    'é' | 'è' | 'ê' => "e".into(),
                    'á' | 'à' | 'â' => "a".into(),
                    c if c.is_ascii() => c.to_string(),
                    _ => String::new(),
                })
                .collect();
            if w.is_empty() {
                continue;
            }
            if !out.is_empty() && out.len() + w.len() >= 48 {
                break;
            }
            if !out.is_empty() {
                out.push('-');
            }
            out.extend(w.chars().take(48));
        }
        out
    };
    let mut s = words(true);
    if s.is_empty() {
        s = words(false);
    }
    if s.is_empty() {
        s = "search".into();
    }
    s
}

/// Where `## name` begins and ends in lines; the end is the next `## ` or the end of the text.
fn section(lines: &[&str], name: &str) -> Option<(usize, usize)> {
    let head = |l: &str| {
        l.strip_prefix("## ")
            .is_some_and(|t| t.trim().eq_ignore_ascii_case(name))
    };
    let from = lines.iter().position(|l| head(l))? + 1;
    let to = lines[from..]
        .iter()
        .position(|l| l.starts_with("## "))
        .map_or(lines.len(), |n| from + n);
    Some((from, to))
}

/// `1. [Title](https://a) · exa ★`
fn source(text: &str) -> Option<Source> {
    let (n, rest) = text.split_once(". ")?;
    let n = n.parse().ok()?;
    let rest = rest.trim();
    // The title may hold brackets, the address no blank.
    let at = rest.find("](http")?;
    let title = rest.get(..at)?.strip_prefix('[')?;
    let rest = &rest[at + 2..];
    let mut depth = 0;
    let end = rest.char_indices().find_map(|(i, c)| match c {
        '(' => {
            depth += 1;
            None
        }
        ')' if depth == 0 => Some(i),
        ')' => {
            depth -= 1;
            None
        }
        c if c.is_whitespace() => Some(i),
        _ => None,
    })?;
    let after = rest.get(end + 1..).unwrap_or_default();
    let by = after.replace(STAR, "");
    Some(Source {
        n,
        title: title.replace("\\[", "[").replace("\\]", "]"),
        url: rest[..end].to_owned(),
        by: by
            .trim_matches(|c: char| c.is_whitespace() || c == '·')
            .into(),
        kept: after.contains(STAR),
        quote: String::new(),
    })
}

pub fn parse(text: &str) -> Note {
    let mut note = Note::default();
    let lines: Vec<&str> = text.lines().collect();
    let front = lines
        .iter()
        .skip(1)
        .position(|l| *l == "---")
        .filter(|_| lines[0] == "---");
    for l in lines.iter().skip(1).take(front.unwrap_or(0)) {
        let Some((key, value)) = l.split_once(':') else {
            continue;
        };
        match key.trim() {
            "question" => note.question = unyaml(value),
            "date" => note.date = unyaml(value),
            "status" => note.status = unyaml(value),
            "account" => note.account = unyaml(value),
            "tags" => {
                note.tags = value
                    .trim()
                    .trim_matches(['[', ']'])
                    .split(',')
                    .map(unyaml)
                    .filter(|t| !t.is_empty())
                    .collect();
            }
            _ => {}
        }
    }
    let body = |name| {
        section(&lines, name)
            .map(|(a, b)| lines[a..b].join("\n").trim().to_owned())
            .unwrap_or_default()
    };
    note.answer = body("Answer");
    note.unsure = body("Unsure");
    for l in body("Sources").lines() {
        let l = l.trim();
        if let Some(s) = source(l) {
            note.sources.push(s);
        } else if let (Some(q), Some(last)) = (l.strip_prefix('>'), note.sources.last_mut()) {
            if !last.quote.is_empty() {
                last.quote.push(' ');
            }
            last.quote.push_str(q.trim());
        }
    }
    note.searches = body("Searches")
        .lines()
        .filter_map(|l| l.strip_prefix("- "))
        .map(str::to_owned)
        .collect();
    note
}

fn join(lines: &[String]) -> String {
    let mut text = lines.join("\n");
    text.push('\n');
    text
}

/// `new` as the last lines of a section, which is made at the end if it is not there.
fn append(text: &str, name: &str, new: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<String> = lines.iter().map(|l| (*l).to_owned()).collect();
    let (from, mut to) = match section(&lines, name) {
        Some(at) => at,
        None => {
            out.push(String::new());
            out.push(format!("## {name}"));
            (out.len(), out.len())
        }
    };
    while to > from && out[to - 1].trim().is_empty() {
        to -= 1;
    }
    if to == from {
        // One blank line after the heading and one before the next.
        out.insert(from, String::new());
        to = from + 1;
        if out.get(to + 1).is_some_and(|l| l.trim().is_empty()) {
            out.remove(to);
        }
    }
    out.insert(to, new.to_owned());
    if out.get(to + 1).is_some_and(|l| l.starts_with("## ")) {
        out.insert(to + 1, String::new());
    }
    join(&out)
}

pub fn add_search(text: &str, line: &str) -> String {
    append(text, "Searches", &format!("- {line}"))
}

/// A page the user keeps; it needs no quote.
pub fn add_kept(text: &str, title: &str, url: &str, by: &str) -> String {
    let n = parse(text).sources.iter().map(|s| s.n).max().unwrap_or(0) + 1;
    let title = line(title).replace('[', "\\[").replace(']', "\\]");
    append(
        text,
        "Sources",
        &format!("{n}. [{title}]({url}) · {by} {STAR}"),
    )
}

pub fn set_kept(text: &str, n: u32, kept: bool) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let within = section(&lines, "Sources").unwrap_or((0, 0));
    let out: Vec<String> = lines
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let this = (within.0..within.1).contains(&i)
                && source(l.trim()).is_some_and(|s| s.n == n && s.kept != kept);
            match (this, kept) {
                (true, true) => format!("{l} {STAR}"),
                (true, false) => l.replace(STAR, "").trim_end().to_owned(),
                _ => (*l).to_owned(),
            }
        })
        .collect();
    join(&out)
}

/// Without the source `n` and its quote.
pub fn remove_source(text: &str, n: u32) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let within = section(&lines, "Sources").unwrap_or((0, 0));
    let mut gone = false;
    let mut out = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        if (within.0..within.1).contains(&i) {
            if let Some(s) = source(l.trim()) {
                gone = s.n == n;
            } else if l.trim().is_empty() {
                gone = false;
            }
        } else {
            gone = false;
        }
        if !gone {
            out.push((*l).to_owned());
        }
    }
    join(&out)
}

pub fn set_status(text: &str, status: &str) -> String {
    let mut done = false;
    let out: Vec<String> = text
        .lines()
        .map(|l| {
            if !done && l.starts_with("status:") {
                done = true;
                format!("status: {status}")
            } else {
                l.to_owned()
            }
        })
        .collect();
    join(&out)
}

/// Names the Claude account, once, in the front matter.
pub fn set_account(text: &str, name: &str) -> String {
    if !text.starts_with("---\n") || !parse(text).account.is_empty() {
        return text.to_owned();
    }
    text.replacen("\n---\n", &format!("\naccount: {}\n---\n", yaml(name)), 1)
}

/// The `[3]` in a text, but no `[3](link)`.
pub fn cited(text: &str) -> Vec<u32> {
    let mut all = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find('[') {
        rest = &rest[at + 1..];
        let Some(end) = rest.find(']') else { break };
        let numbers: Option<Vec<u32>> = rest[..end]
            .split(',')
            .map(|n| n.trim().parse().ok())
            .collect();
        if let Some(n) = numbers
            && !rest[end + 1..].starts_with('(')
        {
            all.extend(n);
        }
    }
    all.sort_unstable();
    all.dedup();
    all
}

/// For comparing: small letters, one kind of quotes, dashes and blanks, no Markdown.
pub fn plain(text: &str) -> String {
    plain_at(text).0
}

/// And for each of its bytes, where its letter begins in the text.
fn plain_at(text: &str) -> (String, Vec<usize>) {
    let mut out = String::with_capacity(text.len());
    let mut at = Vec::with_capacity(text.len());
    for (from, c) in text.char_indices() {
        let c = match c {
            '“' | '”' | '„' | '«' | '»' | '"' => '"',
            '‘' | '’' | '‚' | '`' | '´' | '\'' => '\'',
            '–' | '—' | '‑' | '−' => '-',
            '\u{ad}' | '\u{200b}' | '\u{200d}' | '\u{feff}' | '*' | '_' | '|' | '#' => continue,
            c if c.is_whitespace() => ' ',
            c => c,
        };
        if c == ' ' && (out.is_empty() || out.ends_with(' ')) {
            continue;
        }
        out.extend(c.to_lowercase());
        at.resize(out.len(), from);
    }
    out.truncate(out.trim_end().len());
    (out, at)
}

fn parts(quote: &str) -> Vec<String> {
    let quote = quote.replace("[…]", "…").replace("[...]", "…");
    let quote = plain(&quote.replace("...", "…"));
    let quote = quote.trim_matches(['"', ' ']);
    let parts = quote.split('…').map(str::trim).filter(|p| !p.is_empty());
    parts.map(str::to_owned).collect()
}

/// The text in pieces; `true` are those that the quote has.
pub fn marked(quote: &str, text: &str) -> Vec<(String, bool)> {
    let (flat, at) = plain_at(text);
    let mut out = Vec::new();
    let (mut from, mut done) = (0, 0);
    for part in parts(quote) {
        let Some(found) = flat[from..].find(&part) else {
            break;
        };
        let (a, b) = (from + found, from + found + part.len());
        let start = at[a];
        let last = at[b - 1];
        let end = last + text[last..].chars().next().map_or(0, char::len_utf8);
        if start > done {
            out.push((text[done..start].to_owned(), false));
        }
        out.push((text[start..end].to_owned(), true));
        (from, done) = (b, end);
    }
    if done < text.len() {
        out.push((text[done..].to_owned(), false));
    }
    out
}

/// Whether every part of the quote (between `…`) is in the text, in this order.
pub fn quoted(quote: &str, text: &str) -> bool {
    let parts = parts(quote);
    let text = plain(text);
    let mut rest = text.as_str();
    for part in &parts {
        let Some(at) = rest.find(part.as_str()) else {
            return false;
        };
        rest = &rest[at + part.len()..];
    }
    !parts.is_empty()
}

/// What is known of a page: its own text, and what a search engine said it holds.
#[derive(Debug, Clone, Default)]
pub struct Texts {
    pub page: Option<String>,
    pub engine: String,
    /// An engine found it.
    pub found: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub problems: Vec<String>,
    /// Only worth knowing.
    pub notes: Vec<String>,
    /// Numbers of the sources whose quote is on the page.
    pub proven: Vec<u32>,
}

/// What an answer must hold: each number has a source, each source is used and says so itself.
pub fn check(text: &str, look: &dyn Fn(&str) -> Texts) -> Report {
    let note = parse(text);
    let mut r = Report::default();
    if note.answer.is_empty() {
        r.problems.push("there is no answer yet".into());
    }
    if text.len() > MAX_BYTES {
        r.problems.push(format!(
            "the file has {} KB, at most {} are allowed",
            text.len() / 1024,
            MAX_BYTES / 1024
        ));
    }
    let cited = cited(&format!("{}\n{}", note.answer, note.unsure));
    for n in &cited {
        if !note.sources.iter().any(|s| s.n == *n) {
            r.problems.push(format!("[{n}] has no source"));
        }
    }
    if !note.answer.is_empty() && cited.is_empty() {
        r.problems.push("the answer names no source".into());
    }
    let mut seen = Vec::new();
    for s in &note.sources {
        if seen.contains(&s.n) {
            r.problems
                .push(format!("the number {} is there more than once", s.n));
        }
        seen.push(s.n);
        let used = cited.contains(&s.n);
        if !used && !s.kept && !note.answer.is_empty() {
            r.problems
                .push(format!("source {} is not used: remove it", s.n));
        }
        if s.quote.is_empty() {
            if used {
                r.problems.push(format!("source {} has no quote", s.n));
            }
            continue;
        }
        let texts = look(&s.url);
        if texts.page.as_deref().is_some_and(|p| quoted(&s.quote, p)) {
            r.proven.push(s.n);
        } else if quoted(&s.quote, &texts.engine) {
            r.notes.push(format!(
                "source {}: the quote is only in the text of the search engine",
                s.n
            ));
        } else if texts.page.is_some() || !texts.engine.is_empty() {
            r.problems.push(format!(
                "source {}: the quote is not on the page: {}",
                s.n, s.url
            ));
        } else if texts.found {
            r.problems.push(format!(
                "source {}: the page cannot be read, so its quote cannot be checked: {}",
                s.n, s.url
            ));
        } else {
            r.problems
                .push(format!("source {}: there is no such page: {}", s.n, s.url));
        }
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_quote_is_marked_in_its_page() {
        let text = "Über uns\nIt is  “very” fast,\nand small. İx";
        let is = |t: &str, m| (t.to_owned(), m);
        assert_eq!(
            marked("it is \"very\" fast … small.", text),
            [
                is("Über uns\n", false),
                is("It is  “very” fast", true),
                is(",\nand ", false),
                is("small.", true),
                is(" İx", false)
            ]
        );
        assert_eq!(marked("not there", text), [is(text, false)]);
        assert_eq!(marked("fast, and", text)[1], is("fast,\nand", true));
        assert_eq!(marked("", ""), []);
    }

    #[test]
    fn the_account_is_named_once() {
        let t = new("Is it so?", "2026-12-29", &[]);
        let named = set_account(&t, "personal");
        assert!(named.contains("tags: []\naccount: personal\n---\n\n## Answer"));
        assert_eq!(parse(&named).account, "personal");
        assert_eq!(set_account(&named, "work"), named);
        assert_eq!(set_account("no front matter", "work"), "no front matter");
    }

    const FULL: &str = "---\nquestion: \"Rust: is it fast?\"\ndate: 2026-12-29\nstatus: open\ntags: [law, shop]\n---\n\n## Answer\n\nYes [1], very [1, 2].\n\n## Unsure\n\n- Maybe [3].\n\n## Sources\n\n1. [A [b] c](https://a.com/x_(y)) · exa, claude ★\n   > The “first”\n   > quote\n2. [B](https://b.com) · exa\n   > second … end\n3. [C](https://c.com) · claude\n   > third\n\n## Searches\n\n- 2026-12-29 `rust fast` · exa 10\n";

    #[test]
    fn a_file_is_read() {
        let n = parse(FULL);
        assert_eq!(n.question, "Rust: is it fast?");
        assert_eq!((n.status.as_str(), n.tags.len()), ("open", 2));
        assert_eq!(n.answer, "Yes [1], very [1, 2].");
        assert_eq!(n.sources.len(), 3);
        assert_eq!(n.sources[0].url, "https://a.com/x_(y)");
        assert_eq!(n.sources[0].title, "A [b] c");
        assert_eq!(n.sources[0].by, "exa, claude");
        assert!(n.sources[0].kept && !n.sources[1].kept);
        assert_eq!(n.sources[0].quote, "The “first” quote");
        assert_eq!(n.searches.len(), 1);
    }

    #[test]
    fn a_new_file_has_its_question() {
        for q in ["What is x?", "a: b", "say \"hi\" \\ #1", "- x", "42", "yes"] {
            let text = new(q, "2026-12-29", &["Law & shop".into()]);
            let n = parse(&text);
            assert_eq!(n.question, q);
            assert_eq!(n.tags, ["law---shop"]);
            assert!(n.answer.is_empty() && n.sources.is_empty());
        }
    }

    #[test]
    fn lines_are_added_and_changed_in_place() {
        let text = new("q", "2026-12-29", &[]);
        let text = add_search(&text, "2026-12-29 `q` · exa 3");
        let text = add_search(&text, "2026-12-30 `r` · exa 1");
        assert!(
            text.ends_with("## Searches\n\n- 2026-12-29 `q` · exa 3\n- 2026-12-30 `r` · exa 1\n"),
            "{text}"
        );
        let text = add_kept(&text, "T [1]", "https://t.com", "exa");
        assert!(
            text.contains("## Sources\n\n1. [T \\[1\\]](https://t.com) · exa ★\n\n## Searches"),
            "{text}"
        );
        assert_eq!(parse(&text).sources[0].title, "T [1]");
        let text = set_kept(&text, 1, false);
        assert!(!parse(&text).sources[0].kept);
        let text = remove_source(&set_kept(&text, 1, true), 1);
        assert!(parse(&text).sources.is_empty());
        assert_eq!(parse(&set_status(&text, "done")).status, "done");
        let two = remove_source(FULL, 1);
        assert_eq!(parse(&two).sources.len(), 2);
        assert!(!two.contains("first"));
        assert_eq!(parse(&two).answer, parse(FULL).answer);
    }

    #[test]
    fn names_of_files() {
        assert_eq!(
            slug("Does the BFSG apply to a small shop?"),
            "bfsg-apply-small-shop"
        );
        assert_eq!(slug("Wie groß ist München?"), "gross-muenchen");
        assert_eq!(slug("what is it"), "what-is-it");
        assert_eq!(slug("日本"), "search");
        assert!(slug(&"word ".repeat(50)).len() <= 48);
        assert!(slug(&"w".repeat(500)).len() <= 48);
        assert!(!slug("../../etc/passwd").contains(['/', '.']));
    }

    #[test]
    fn quotes() {
        let page = "It was a “very\n  good” day – truly.\nThen **night** came.";
        assert!(quoted("a \"very good\" day - truly", page));
        assert!(quoted("It was … night came", page));
        assert!(quoted("It was […] night came.", page));
        assert!(!quoted("night … It was", page));
        assert!(!quoted("bad day", page));
        assert!(!quoted("…", page) && !quoted("", page));
    }

    #[test]
    fn numbers_in_the_answer() {
        assert_eq!(
            cited("a [1][2], b [2, 5] c [3](x) [x] [ 7 ] ["),
            [1, 2, 5, 7]
        );
    }

    #[test]
    fn a_wrong_answer_is_found() {
        let pages = |url: &str| match url {
            "https://a.com/x_(y)" => Texts {
                page: Some("so: the \"first\" quote.".into()),
                ..Texts::default()
            },
            "https://b.com" => Texts {
                page: None,
                engine: "second and end".into(),
                found: true,
            },
            _ => Texts {
                page: Some("other".into()),
                ..Texts::default()
            },
        };
        let r = check(FULL, &pages);
        assert_eq!(r.proven, [1]);
        assert_eq!(r.notes.len(), 1);
        assert_eq!(
            r.problems,
            ["source 3: the quote is not on the page: https://c.com"]
        );
        let bad = FULL
            .replace("Yes [1], very [1, 2].", "Yes [9].")
            .replace("- Maybe [3].", "");
        let r = check(&bad, &pages);
        // 1 is kept by the user.
        assert_eq!(r.problems[0], "[9] has no source");
        assert!(
            r.problems
                .iter()
                .any(|p| p.contains("source 2 is not used"))
        );
        assert!(!r.problems.iter().any(|p| p.contains("source 1")));
        let none = check(&new("q", "d", &[]), &pages);
        assert_eq!(none.problems, ["there is no answer yet"]);
        let gone = check(FULL, &|_| Texts::default());
        assert!(gone.problems.iter().all(|p| p.contains("no such page")));
    }
}
