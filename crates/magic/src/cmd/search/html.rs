//! The text of a web page: no scripts, menus or footers, one line per paragraph. Pure.

/// Never worth reading.
const SKIP: &[&str] = &[
    "script", "style", "noscript", "svg", "template", "iframe", "select", "button", "canvas",
    "head",
];
/// Around the text of most pages.
const AROUND: &[&str] = &["nav", "aside", "footer"];
const BLOCK: &[&str] = &[
    "p",
    "div",
    "section",
    "article",
    "main",
    "header",
    "ul",
    "ol",
    "li",
    "table",
    "tr",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "blockquote",
    "pre",
    "dl",
    "dt",
    "dd",
    "figure",
    "figcaption",
    "form",
    "fieldset",
    "details",
    "summary",
    "address",
    "hr",
    "br",
    "title",
];

pub fn entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.bytes().take(12).position(|b| b == b';');
        let known = end.and_then(|e| Some((entity(&rest[1..e])?, e)));
        match known {
            Some((c, e)) => {
                out.push_str(&c);
                rest = &rest[e + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn entity(name: &str) -> Option<String> {
    if let Some(n) = name.strip_prefix('#') {
        let n = match n.strip_prefix(['x', 'X']) {
            Some(h) => u32::from_str_radix(h, 16).ok()?,
            None => n.parse().ok()?,
        };
        // Old pages mean Windows-1252 here.
        let c = match u8::try_from(n) {
            Ok(b @ 0x80..=0x9f) => windows(b),
            _ => char::from_u32(n)?,
        };
        return Some(c.to_string());
    }
    let s = match name {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" | "ensp" | "emsp" | "thinsp" => " ",
        "ndash" => "–",
        "mdash" => "—",
        "hellip" => "…",
        "lsquo" => "‘",
        "rsquo" => "’",
        "sbquo" => "‚",
        "ldquo" => "“",
        "rdquo" => "”",
        "bdquo" => "„",
        "laquo" => "«",
        "raquo" => "»",
        "bull" => "•",
        "middot" => "·",
        "shy" | "zwnj" | "zwj" => "",
        "copy" => "©",
        "reg" => "®",
        "trade" => "™",
        "euro" => "€",
        "pound" => "£",
        "cent" => "¢",
        "yen" => "¥",
        "sect" => "§",
        "para" => "¶",
        "deg" => "°",
        "plusmn" => "±",
        "times" => "×",
        "divide" => "÷",
        "frac12" => "½",
        "frac14" => "¼",
        "sup2" => "²",
        "sup3" => "³",
        "micro" => "µ",
        "minus" => "−",
        "le" => "≤",
        "ge" => "≥",
        "ne" => "≠",
        "rarr" => "→",
        "larr" => "←",
        "check" => "✓",
        "auml" => "ä",
        "ouml" => "ö",
        "uuml" => "ü",
        "Auml" => "Ä",
        "Ouml" => "Ö",
        "Uuml" => "Ü",
        "szlig" => "ß",
        "eacute" => "é",
        "egrave" => "è",
        "ecirc" => "ê",
        "Eacute" => "É",
        "aacute" => "á",
        "agrave" => "à",
        "acirc" => "â",
        "aring" => "å",
        "aelig" => "æ",
        "oslash" => "ø",
        "oacute" => "ó",
        "ocirc" => "ô",
        "uacute" => "ú",
        "iacute" => "í",
        "icirc" => "î",
        "ccedil" => "ç",
        "ntilde" => "ñ",
        _ => return None,
    };
    Some(s.to_owned())
}

fn windows(b: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž',
        '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}',
        'ž', 'Ÿ',
    ];
    match b {
        0x80..=0x9f => HIGH[(b - 0x80) as usize],
        b => b as char,
    }
}

/// UTF-8, or Windows-1252 where the server or the page says so.
pub fn decode(bytes: &[u8], content_type: &str) -> String {
    let start = String::from_utf8_lossy(&bytes[..bytes.len().min(2048)]).to_lowercase();
    let kind = content_type.to_lowercase();
    let said = |t: &str| {
        ["iso-8859-1", "iso-8859-15", "windows-1252", "latin1"]
            .iter()
            .any(|c| t.contains(&format!("charset={c}")) || t.contains(&format!("charset=\"{c}")))
    };
    if said(&kind) || (!kind.contains("charset=") && said(&start)) {
        if let Ok(text) = std::str::from_utf8(bytes) {
            return text.to_owned();
        }
        return bytes.iter().map(|b| windows(*b)).collect();
    }
    String::from_utf8_lossy(bytes).into_owned()
}

enum Part<'a> {
    Text(&'a str),
    /// Its name in small letters, and whether it ends.
    Tag(String, bool),
}

/// The parts of a page. The inside of a script is left out here: it may hold `<`.
fn parts(html: &str) -> Vec<Part<'_>> {
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        if at > 0 {
            out.push(Part::Text(&rest[..at]));
        }
        rest = &rest[at..];
        if let Some(r) = rest.strip_prefix("<!--") {
            rest = r.find("-->").map_or("", |e| &r[e + 3..]);
            continue;
        }
        let after = rest[1..].chars().next();
        if !after.is_some_and(|c| c.is_ascii_alphabetic() || "/!?".contains(c)) {
            out.push(Part::Text(&rest[..1]));
            rest = &rest[1..];
            continue;
        }
        // A `>` in a quoted value does not end the tag.
        let mut quote = None;
        let end = rest.char_indices().find_map(|(i, c)| {
            match (quote, c) {
                (Some(q), c) if c == q => quote = None,
                (None, '"' | '\'') => quote = Some(c),
                (None, '>') => return Some(i),
                _ => {}
            }
            None
        });
        let end = end.or_else(|| rest.find('>'));
        let Some(end) = end else { break };
        let inner = &rest[1..end];
        rest = &rest[end + 1..];
        let close = inner.starts_with('/');
        let name: String = inner
            .trim_start_matches('/')
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .collect::<String>()
            .to_lowercase();
        if !close && ["script", "style"].contains(&name.as_str()) && !inner.ends_with('/') {
            let close = format!("</{name}");
            let at = find_small(rest, &close).unwrap_or(rest.len());
            rest = &rest[at..];
            rest = rest.find('>').map_or("", |e| &rest[e + 1..]);
            continue;
        }
        if !name.is_empty() {
            out.push(Part::Tag(name, close));
        }
    }
    if !rest.is_empty() && !rest.starts_with('<') {
        out.push(Part::Text(rest));
    }
    out
}

/// `needle` (ASCII, small letters) in any letters.
fn find_small(text: &str, needle: &str) -> Option<usize> {
    let n = needle.as_bytes();
    text.as_bytes()
        .windows(n.len())
        .position(|w| w.eq_ignore_ascii_case(n))
}

/// The text of what `only` holds, without what is around it if `lean`.
fn read(parts: &[Part<'_>], only: Option<&str>, lean: bool) -> String {
    let mut out = String::new();
    let mut skip: Option<(&str, u32)> = None;
    let mut inside = 0u32;
    let mut pre = 0u32;
    for p in parts {
        if let Some((name, depth)) = skip {
            if let Part::Tag(n, close) = p
                && n == name
            {
                let depth = if *close { depth - 1 } else { depth + 1 };
                skip = (depth > 0).then_some((name, depth));
            }
            continue;
        }
        match p {
            Part::Tag(name, close) => {
                if Some(name.as_str()) == only {
                    inside = if *close {
                        inside.saturating_sub(1)
                    } else {
                        inside + 1
                    };
                }
                let away = SKIP
                    .iter()
                    .chain(if lean { AROUND } else { &[] })
                    .find(|s| *s == name);
                if let (Some(name), false) = (away, *close) {
                    skip = Some((name, 1));
                    continue;
                }
                if only.is_some() && inside == 0 {
                    continue;
                }
                match name.as_str() {
                    "pre" => {
                        pre = if *close {
                            pre.saturating_sub(1)
                        } else {
                            pre + 1
                        }
                    }
                    "td" | "th" if *close => out.push_str(" | "),
                    _ => {}
                }
                if BLOCK.contains(&name.as_str()) {
                    out.push('\n');
                }
                if !*close {
                    match name.as_str() {
                        "h1" | "h2" | "h3" | "h4" => out.push_str("## "),
                        "li" => out.push_str("- "),
                        _ => {}
                    }
                }
            }
            Part::Text(t) if only.is_none() || inside > 0 => {
                if pre > 0 {
                    out.push_str(&entities(t));
                } else {
                    out.push_str(&entities(&t.replace(['\n', '\r', '\t'], " ")));
                }
            }
            Part::Text(_) => {}
        }
    }
    tidy(&out)
}

/// No double blanks, no empty lines, no bullets without text.
pub fn tidy(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut mark = "";
    for l in text.lines() {
        let l = l.split_whitespace().collect::<Vec<_>>().join(" ");
        let l = l.trim_end_matches(" |").trim();
        match l {
            "" | "|" => continue,
            "-" => mark = "- ",
            "##" => mark = "## ",
            l => {
                out.push_str(std::mem::take(&mut mark));
                out.push_str(l);
                out.push('\n');
            }
        }
    }
    out
}

/// `(title, text)`
pub fn page(html: &str) -> (String, String) {
    let parts = parts(html);
    let mut title = String::new();
    let mut within = false;
    for p in &parts {
        match p {
            Part::Tag(n, close) if n == "title" => {
                if *close {
                    break;
                }
                within = true;
            }
            Part::Text(t) if within => title.push_str(t),
            _ => {}
        }
    }
    let title = entities(&title)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    for only in [Some("article"), Some("main"), None] {
        let text = read(&parts, only, true);
        if text.len() > if only.is_some() { 800 } else { 200 } {
            return (title, text);
        }
    }
    // A menu that never ends takes the page with it.
    (title, read(&parts, None, false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_text_is_left() {
        let long = "word ".repeat(200);
        let html = format!(
            "<!doctype html><html><head><title>A &amp; B\n</title><style>p>a{{}}</style></head><body>\
             <nav><ul><li>Menu</li></ul></nav><header>Top</header>\
             <main a='x>y'><h1>Big</h1><p>One<br>two &ldquo;q&rdquo; <b>bold</b>text</p>\
             <script>if (a < b) document.write('</p>')</SCRIPT><ul><li><p>item</p></li></ul>\
             <table><tr><td>a</td><td>b</td></tr></table><pre>x\n  y</pre><p>{long}</p></main>\
             <!-- <p>no</p> --><footer>Imprint</footer></body></html>"
        );
        let (title, text) = page(&html);
        assert_eq!(title, "A & B");
        assert!(
            text.starts_with("## Big\nOne\ntwo “q” boldtext\n- item\na | b\nx\ny\nword word"),
            "{text}"
        );
        assert!(!text.contains("Menu") && !text.contains("Imprint") && !text.contains("Top"));
    }

    #[test]
    fn broken_pages_are_read_too() {
        assert_eq!(page("a < b and <b>c").1, "a < b and c\n");
        assert_eq!(page("<nav>menu <p>text").1, "menu\ntext\n");
        assert_eq!(page("<p>x</p><script>never ends").1, "x\n");
        assert_eq!(page("<p title=\"open>x</p>y").1.trim(), "x\ny");
        assert_eq!(page("").1, "");
        assert_eq!(page("<").1, "<\n");
        assert_eq!(page("<ä>é<").1, "<ä>é<\n");
    }

    #[test]
    fn signs() {
        assert_eq!(
            entities("&#8364; &#x20AC; &#150; &nope; & &uuml;&"),
            "€ € – &nope; & ü&"
        );
        assert_eq!(entities("&äöüäöü;"), "&äöüäöü;");
        assert_eq!(
            decode(b"caf\xe9 \x80", "text/html; charset=ISO-8859-1"),
            "café €"
        );
        assert_eq!(decode("café".as_bytes(), "text/html"), "café");
        assert_eq!(
            decode(b"<meta charset=\"windows-1252\">\xfc", "text/html"),
            "<meta charset=\"windows-1252\">ü"
        );
    }
}
