//! `.prompts.md`: one `## Title #tags` section per prompt. REF `formats/prompts.ts`.
//!
//! 1. A prompt starts at a line starting with `## ` at column 0.
//! 2. Tags are `#tag` tokens on that heading line; what remains is the title.
//! 3. The body runs to the next `## ` heading or to the end of the file.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Prompt {
    pub title: String,
    pub tags: Vec<String>,
    pub body: String,
}

fn is_heading(line: &str) -> bool {
    line.starts_with("## ")
}

/// `^(\\*)(## )` -> one more backslash, so a body line never reads as a heading.
fn escape_body_line(line: &str) -> String {
    let rest = line.trim_start_matches('\\');
    if rest.starts_with("## ") {
        format!("\\{line}")
    } else {
        line.to_string()
    }
}

/// `^\\(\\*## )` -> drop one leading backslash.
fn unescape_body_line(line: &str) -> &str {
    match line.strip_prefix('\\') {
        Some(rest) if rest.trim_start_matches('\\').starts_with("## ") => rest,
        _ => line,
    }
}

/// Drop blank lines at both ends, preserving indentation on the lines that remain.
fn trim_blank_edges<S: AsRef<str>>(lines: &[S]) -> &[S] {
    let mut start = 0;
    let mut end = lines.len();
    while start < end && lines[start].as_ref().trim().is_empty() {
        start += 1;
    }
    while end > start && lines[end - 1].as_ref().trim().is_empty() {
        end -= 1;
    }
    &lines[start..end]
}

fn split_lines(text: &str) -> Vec<&str> {
    text.split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect()
}

fn normalize_body(body: &str) -> String {
    trim_blank_edges(&split_lines(body)).join("\n")
}

/// Pull `#tag` tokens (`#[\w-]+`, ASCII) out of a heading: the bare title and the tags.
fn split_heading(heading: &str) -> (String, Vec<String>) {
    let mut tags = Vec::new();
    let mut title = String::new();
    let mut rest = heading;
    while let Some(at) = rest.find('#') {
        let after = &rest[at + 1..];
        let len = after
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
            .count();
        if len == 0 {
            title.push_str(&rest[..=at]);
        } else {
            title.push_str(&rest[..at]);
            tags.push(after[..len].to_string());
        }
        rest = &after[len..];
    }
    title.push_str(rest);
    (title.trim().to_string(), tags)
}

pub fn parse_prompts(content: &str) -> Vec<Prompt> {
    if content.is_empty() {
        return Vec::new();
    }
    let lines = split_lines(content);
    let mut prompts = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if !is_heading(lines[i]) {
            i += 1;
            continue;
        }
        let (title, tags) = split_heading(&lines[i][3..]);
        let mut body = Vec::new();
        while i + 1 < lines.len() && !is_heading(lines[i + 1]) {
            i += 1;
            body.push(unescape_body_line(lines[i]));
        }
        prompts.push(Prompt {
            title,
            tags,
            body: trim_blank_edges(&body).join("\n"),
        });
        i += 1;
    }
    prompts
}

pub fn serialize_prompts(prompts: &[Prompt]) -> String {
    let mut result = String::from("# Prompts\n");
    for prompt in prompts {
        let tags: Vec<String> = prompt.tags.iter().map(|t| format!("#{t}")).collect();
        let tag_str = tags.join(" ");
        result.push_str(&format!("\n## {}", prompt.title));
        if !tag_str.is_empty() {
            result.push(' ');
            result.push_str(&tag_str);
        }
        result.push_str("\n\n");
        let lines: Vec<&str> = prompt.body.split('\n').collect();
        let body = trim_blank_edges(&lines)
            .iter()
            .map(|line| escape_body_line(line))
            .collect::<Vec<_>>()
            .join("\n");
        if !body.is_empty() {
            result.push_str(&body);
            result.push('\n');
        }
    }
    result
}

/// Appends a prompt; tags typed into the title merge with `tags`, deduplicated in order.
pub fn add_prompt(prompts: &[Prompt], title: &str, tags: &[String], body: &str) -> Vec<Prompt> {
    let (clean_title, inline) = split_heading(title);
    let mut merged: Vec<String> = Vec::new();
    for tag in tags.iter().chain(inline.iter()) {
        if !merged.contains(tag) {
            merged.push(tag.clone());
        }
    }
    let mut next = prompts.to_vec();
    next.push(Prompt {
        title: clean_title,
        tags: merged,
        body: normalize_body(body),
    });
    next
}

/// The prompts without the one titled `title` (exact, else case-insensitive); `None` when no
/// prompt has that title.
pub fn remove_prompt(prompts: &[Prompt], title: &str) -> Option<Vec<Prompt>> {
    let want = title.trim();
    let at = prompts.iter().position(|p| p.title == want).or_else(|| {
        prompts
            .iter()
            .position(|p| p.title.eq_ignore_ascii_case(want))
    })?;
    let mut next = prompts.to_vec();
    next.remove(at);
    Some(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(title: &str, tags: &[&str], body: &str) -> Prompt {
        Prompt {
            title: title.into(),
            tags: tags.iter().map(|t| t.to_string()).collect(),
            body: body.into(),
        }
    }

    fn s(tags: &[&str]) -> Vec<String> {
        tags.iter().map(|t| t.to_string()).collect()
    }

    #[test]
    fn parse_empty_or_headingless() {
        assert_eq!(parse_prompts(""), vec![]);
        assert_eq!(parse_prompts("# Prompts\n\nJust some prose.\n"), vec![]);
    }

    #[test]
    fn parse_single_with_tags() {
        let md = "# Prompts\n\n## Refactor to hooks #react #refactor\n\nConvert the component.\n";
        assert_eq!(
            parse_prompts(md),
            vec![p(
                "Refactor to hooks",
                &["react", "refactor"],
                "Convert the component."
            )]
        );
    }

    #[test]
    fn parse_no_tags() {
        assert_eq!(
            parse_prompts("## Plain title\n\nBody.\n"),
            vec![p("Plain title", &[], "Body.")]
        );
    }

    #[test]
    fn parse_multiline_body_keeps_inner_blank_lines() {
        let got = parse_prompts("## Title #t\n\nline one\n\nline three\n");
        assert_eq!(got[0].body, "line one\n\nline three");
    }

    #[test]
    fn parse_keeps_indentation_and_fences() {
        let got = parse_prompts("## Title\n\n```ts\n  const x = 1;\n```\n");
        assert_eq!(got[0].body, "```ts\n  const x = 1;\n```");
    }

    #[test]
    fn parse_consecutive() {
        let got = parse_prompts("## First #a\n\nbody a\n\n## Second #b\n\nbody b\n");
        let titles: Vec<_> = got.iter().map(|p| p.title.as_str()).collect();
        let bodies: Vec<_> = got.iter().map(|p| p.body.as_str()).collect();
        assert_eq!(titles, ["First", "Second"]);
        assert_eq!(bodies, ["body a", "body b"]);
    }

    #[test]
    fn parse_empty_body() {
        assert_eq!(
            parse_prompts("## Empty #x\n\n## Next\n\nbody\n"),
            vec![p("Empty", &["x"], ""), p("Next", &[], "body")]
        );
    }

    #[test]
    fn parse_unescapes_heading_marker() {
        assert_eq!(
            parse_prompts("## Title\n\n\\## not a new prompt\n"),
            vec![p("Title", &[], "## not a new prompt")]
        );
    }

    #[test]
    fn parse_ignores_non_level_two_headings() {
        let got = parse_prompts("## Real #t\n\n### Deeper heading\n# Top heading\n  ## Indented\n");
        assert_eq!(got.len(), 1);
        assert_eq!(
            got[0].body,
            "### Deeper heading\n# Top heading\n  ## Indented"
        );
    }

    #[test]
    fn parse_crlf() {
        assert_eq!(
            parse_prompts("# Prompts\r\n\r\n## Title #t\r\n\r\nbody line\r\n"),
            vec![p("Title", &["t"], "body line")]
        );
    }

    #[test]
    fn parse_duplicate_titles() {
        assert_eq!(parse_prompts("## Same\n\none\n\n## Same\n\ntwo\n").len(), 2);
    }

    #[test]
    fn heading_tag_edge_cases() {
        // `#` without a tag char stays; a tag inside a word is still a tag (as the regex does).
        let got = parse_prompts("## C# and a#b #x-y_1 # z\n\nb\n");
        assert_eq!(got[0].title, "C# and a  # z");
        assert_eq!(got[0].tags, s(&["b", "x-y_1"]));
    }

    #[test]
    fn serialize_heading_per_prompt() {
        assert_eq!(
            serialize_prompts(&[p(
                "Refactor to hooks",
                &["react", "refactor"],
                "Convert it."
            )]),
            "# Prompts\n\n## Refactor to hooks #react #refactor\n\nConvert it.\n"
        );
    }

    #[test]
    fn serialize_omits_tag_suffix() {
        assert_eq!(
            serialize_prompts(&[p("Plain", &[], "Body.")]),
            "# Prompts\n\n## Plain\n\nBody.\n"
        );
    }

    #[test]
    fn serialize_escapes_heading_like_line() {
        let md = serialize_prompts(&[p("T", &[], "## looks like a heading")]);
        assert!(md.contains("\\## looks like a heading"));
        assert_eq!(parse_prompts(&md)[0].body, "## looks like a heading");
    }

    #[test]
    fn serialize_empty_is_heading_only() {
        assert_eq!(serialize_prompts(&[]), "# Prompts\n");
    }

    fn cases() -> Vec<Vec<Prompt>> {
        vec![
            vec![],
            vec![p("Only one", &[], "body")],
            vec![
                p("First", &["a", "b"], "line one\n\nline three"),
                p("Second", &[], ""),
                p("Third", &["c"], "```ts\n  const x = 1;\n```"),
                p("Escaped", &[], "## heading-ish\n\\## already escaped"),
            ],
        ]
    }

    #[test]
    fn round_trip() {
        for prompts in cases() {
            assert_eq!(parse_prompts(&serialize_prompts(&prompts)), prompts);
        }
    }

    #[test]
    fn round_trip_idempotent() {
        let once = serialize_prompts(&cases()[2]);
        assert_eq!(serialize_prompts(&parse_prompts(&once)), once);
    }

    #[test]
    fn add_appends_without_mutating() {
        let existing = vec![p("Old", &[], "old")];
        let next = add_prompt(&existing, "New", &s(&["git"]), "new body");
        assert_eq!(existing.len(), 1);
        assert_eq!(next.len(), 2);
        assert_eq!(next[1], p("New", &["git"], "new body"));
    }

    #[test]
    fn add_merges_title_tags_deduplicated() {
        let got = add_prompt(&[], "Commit message #git #ai", &s(&["git"]), "body");
        assert_eq!(got[0], p("Commit message", &["git", "ai"], "body"));
    }

    #[test]
    fn add_trims_blank_lines_keeps_indentation() {
        let got = add_prompt(&[], "T", &[], "\n\n  indented\n\n");
        assert_eq!(got[0].body, "  indented");
    }

    #[test]
    fn removes_a_prompt_by_title() {
        let all = vec![p("A", &["x"], "one"), p("B", &[], "two")];
        assert_eq!(remove_prompt(&all, "b"), Some(vec![p("A", &["x"], "one")]));
        assert_eq!(remove_prompt(&all, "A"), Some(vec![p("B", &[], "two")]));
        assert_eq!(remove_prompt(&all, "C"), None);
    }
}
