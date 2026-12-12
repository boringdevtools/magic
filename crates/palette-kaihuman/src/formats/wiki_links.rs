//! `[[wikilinks]]` as the knowledge base writes them: `[[Target]]`, `[[Target|label]]` and
//! `[[Target#Heading]]`. Port of REF `ui/.../wiki-links.ts` (cases of `wiki-links.test.ts`).
//! Targets are page titles or filenames, resolved against the repository tree.

use std::collections::{BTreeMap, HashMap};
use std::sync::LazyLock;

use regex::Regex;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PageMeta {
    pub title: Option<String>,
    /// The `type:` field.
    pub kind: Option<String>,
    pub tags: Vec<String>,
}

pub const WIKILINK_SCHEME: &str = "wiki:";
pub const CLIENT_LINK_PREFIX: &str = "client:";

static WIKILINK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[\[([^\[\]\n]+?)\]\]").expect("wikilink regex"));
/// Code is left alone: a `[[x]]` inside a fence or backticks is an example, not a link.
static CODE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)```.*?```|~~~.*?~~~|`[^`\n]*`").expect("code regex"));
static FRONT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^---\r?\n((?s).*?)\r?\n---").expect("front regex"));
static FIELD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\w+):\s*(.*)$").expect("field regex"));

/// `^(["'])(.*)\1$` after a trim.
fn unquote(value: &str) -> String {
    let v = value.trim();
    for q in ['"', '\''] {
        if v.len() >= 2 && v.starts_with(q) && v.ends_with(q) {
            return v[1..v.len() - 1].to_string();
        }
    }
    v.to_string()
}

/// `client:acme-gmbh` -> `acme-gmbh`; `None` for other targets and for slugs no client can have.
pub fn client_link_slug(target: &str) -> Option<String> {
    if !target.starts_with(CLIENT_LINK_PREFIX) {
        return None;
    }
    let (page, _) = split_link(target);
    let slug = page.get(CLIENT_LINK_PREFIX.len()..)?.trim();
    let b = slug.as_bytes();
    let ok = (2..=40).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b[1..]
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-');
    ok.then(|| slug.to_string())
}

pub fn parse_frontmatter(content: &str) -> PageMeta {
    let mut meta = PageMeta::default();
    let Some(block) = FRONT.captures(content).and_then(|c| c.get(1)) else {
        return meta;
    };
    for line in block.as_str().split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let Some(m) = FIELD.captures(line) else {
            continue;
        };
        let value = m.get(2).map_or("", |v| v.as_str());
        match &m[1] {
            "title" => meta.title = Some(unquote(value)),
            "type" => meta.kind = Some(unquote(value)),
            "tags" => {
                let v = value.strip_prefix('[').unwrap_or(value);
                let v = v.strip_suffix(']').unwrap_or(v);
                meta.tags = v
                    .split(',')
                    .map(unquote)
                    .filter(|t| !t.is_empty())
                    .collect();
            }
            _ => {}
        }
    }
    meta
}

/// Applies `f` to the text outside code, keeps the code as it is.
fn outside_code(content: &str, f: impl Fn(&str) -> String) -> String {
    let mut out = String::new();
    let mut last = 0;
    for m in CODE.find_iter(content) {
        out.push_str(&f(&content[last..m.start()]));
        out.push_str(m.as_str());
        last = m.end();
    }
    out.push_str(&f(&content[last..]));
    out
}

/// `(page, label)`: the page without `#heading`, and the label (the whole target when none).
fn split_link(inner: &str) -> (String, String) {
    let mut parts = inner.split('|');
    let target = parts.next().unwrap_or("");
    let label = parts.next();
    let page = target.split('#').next().unwrap_or("").trim().to_string();
    (page, label.unwrap_or(target).trim().to_string())
}

pub fn wikilink_targets(content: &str) -> Vec<String> {
    let targets = std::cell::RefCell::new(Vec::new());
    outside_code(content, |text| {
        for m in WIKILINK.captures_iter(text) {
            let (target, _) = split_link(&m[1]);
            if !target.is_empty() {
                targets.borrow_mut().push(target);
            }
        }
        text.to_string()
    });
    targets.into_inner()
}

/// JS `encodeURIComponent`.
fn encode_component(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Rewrites wikilinks as Markdown links with a `wiki:` href a renderer can intercept.
pub fn linkify_wikilinks(content: &str) -> String {
    outside_code(content, |text| {
        WIKILINK
            .replace_all(text, |c: &regex::Captures| {
                let (target, label) = split_link(&c[1]);
                if target.is_empty() {
                    return c[0].to_string();
                }
                format!("[{label}]({WIKILINK_SCHEME}{})", encode_component(&target))
            })
            .into_owned()
    })
}

/// Lowercase, no `.md`, runs of other characters = `-`, trimmed.
pub fn slug(value: &str) -> String {
    let lower = value.to_lowercase();
    let lower = lower.strip_suffix(".md").unwrap_or(&lower);
    lower
        .split(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit()))
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn dirname(path: &str) -> &str {
    path.rfind('/').map_or("", |i| &path[..i])
}

/// The page a wikilink points at: by path, then filename, then slug, then frontmatter title.
/// When several pages match, the one next to the linking page wins.
pub fn resolve_wikilink(
    target: &str,
    paths: &[String],
    titles: &HashMap<String, String>,
    from_path: &str,
) -> Option<String> {
    let wanted = target.trim();
    if wanted.is_empty() || wanted.starts_with(CLIENT_LINK_PREFIX) {
        return None;
    }
    let with_ext = format!("{wanted}.md");
    if let Some(exact) = paths.iter().find(|p| **p == wanted || **p == with_ext) {
        return Some(exact.clone());
    }
    let wanted_slug = slug(basename(wanted));
    let matches: Vec<&String> = paths
        .iter()
        .filter(|p| {
            p.ends_with(".md")
                && (slug(basename(p)) == wanted_slug
                    || titles.get(*p).is_some_and(|t| slug(t) == wanted_slug))
        })
        .collect();
    let here = dirname(from_path);
    matches
        .iter()
        .find(|p| dirname(p) == here)
        .or(matches.first())
        .map(|p| (*p).clone())
}

/// Pages whose wikilinks resolve to `path`, sorted.
pub fn find_backlinks(
    path: &str,
    contents: &BTreeMap<String, String>,
    paths: &[String],
    titles: &HashMap<String, String>,
) -> Vec<String> {
    let mut found: Vec<String> = contents
        .iter()
        .filter(|(from, content)| {
            from.as_str() != path
                && wikilink_targets(content)
                    .iter()
                    .any(|t| resolve_wikilink(t, paths, titles, from).as_deref() == Some(path))
        })
        .map(|(from, _)| from.clone())
        .collect();
    found.sort();
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> Vec<String> {
        [
            ".kh/wiki/spaced-repetition.md",
            ".kh/wiki/memory.md",
            ".kh/wiki/anki.md",
            "notes/memory.md",
            "README.md",
        ]
        .map(String::from)
        .to_vec()
    }

    fn none() -> HashMap<String, String> {
        HashMap::new()
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn frontmatter_reads_title_type_and_inline_tags() {
        let meta = parse_frontmatter(
            "---\ntitle: \"Spaced Repetition\"\ntype: concept\ntags: [learning, \"memory\"]\n---\nbody",
        );
        assert_eq!(
            meta,
            PageMeta {
                title: Some("Spaced Repetition".into()),
                kind: Some("concept".into()),
                tags: s(&["learning", "memory"]),
            }
        );
    }

    #[test]
    fn frontmatter_absent_gives_no_tags() {
        assert_eq!(parse_frontmatter("# Just a page"), PageMeta::default());
    }

    #[test]
    fn targets_drop_labels_and_headings_and_ignore_code() {
        let md = "See [[Memory|how memory works]] and [[Anki#Setup]].\n`[[Not A Link]]`\n```\n[[Nope]]\n```";
        assert_eq!(wikilink_targets(md), s(&["Memory", "Anki"]));
    }

    #[test]
    fn linkify_turns_wikilinks_into_wiki_links_and_leaves_code() {
        assert_eq!(
            linkify_wikilinks("[[Spaced Repetition|SRS]] `[[x]]`"),
            "[SRS](wiki:Spaced%20Repetition) `[[x]]`"
        );
    }

    #[test]
    fn resolve_matches_titles_in_any_case_through_their_slug() {
        let p = paths();
        assert_eq!(
            resolve_wikilink("Spaced Repetition", &p, &none(), "").as_deref(),
            Some(".kh/wiki/spaced-repetition.md")
        );
        assert_eq!(
            resolve_wikilink("anki", &p, &none(), "").as_deref(),
            Some(".kh/wiki/anki.md")
        );
    }

    #[test]
    fn resolve_matches_exact_paths_with_or_without_the_extension() {
        let p = paths();
        assert_eq!(
            resolve_wikilink("README", &p, &none(), "").as_deref(),
            Some("README.md")
        );
        assert_eq!(
            resolve_wikilink("notes/memory.md", &p, &none(), "").as_deref(),
            Some("notes/memory.md")
        );
    }

    #[test]
    fn resolve_prefers_the_page_next_to_the_linking_page() {
        let p = paths();
        assert_eq!(
            resolve_wikilink("Memory", &p, &none(), "notes/today.md").as_deref(),
            Some("notes/memory.md")
        );
        assert_eq!(
            resolve_wikilink("Memory", &p, &none(), ".kh/wiki/anki.md").as_deref(),
            Some(".kh/wiki/memory.md")
        );
    }

    #[test]
    fn resolve_falls_back_to_frontmatter_titles() {
        let titles = HashMap::from([(
            ".kh/wiki/anki.md".to_string(),
            "Anki Flashcards".to_string(),
        )]);
        assert_eq!(
            resolve_wikilink("Anki Flashcards", &paths(), &titles, "").as_deref(),
            Some(".kh/wiki/anki.md")
        );
    }

    #[test]
    fn resolve_returns_none_for_missing_pages() {
        assert_eq!(resolve_wikilink("Nowhere", &paths(), &none(), ""), None);
    }

    #[test]
    fn backlinks_list_the_pages_linking_to_a_page() {
        let contents = BTreeMap::from([
            (
                ".kh/wiki/anki.md".to_string(),
                "Uses [[Spaced Repetition]].".to_string(),
            ),
            (
                ".kh/wiki/memory.md".to_string(),
                "Related: [[spaced-repetition|SRS]]".to_string(),
            ),
            (
                ".kh/wiki/spaced-repetition.md".to_string(),
                "Self link [[Spaced Repetition]]".to_string(),
            ),
        ]);
        assert_eq!(
            find_backlinks(
                ".kh/wiki/spaced-repetition.md",
                &contents,
                &paths(),
                &none()
            ),
            s(&[".kh/wiki/anki.md", ".kh/wiki/memory.md"])
        );
    }

    #[test]
    fn client_link_reads_the_slug_ignoring_label_and_heading() {
        assert_eq!(
            client_link_slug("client:acme-gmbh").as_deref(),
            Some("acme-gmbh")
        );
        assert_eq!(
            client_link_slug("client:acme-gmbh|Acme").as_deref(),
            Some("acme-gmbh")
        );
        assert_eq!(
            client_link_slug("client:acme-gmbh#Offers").as_deref(),
            Some("acme-gmbh")
        );
        assert_eq!(client_link_slug("acme-gmbh"), None);
    }

    #[test]
    fn client_link_rejects_invalid_slugs() {
        for bad in [
            "client:",
            "client:Acme",
            "client:a",
            "client:-acme",
            "client:a b",
            "client:../x",
        ] {
            assert_eq!(client_link_slug(bad), None, "{bad}");
        }
    }

    #[test]
    fn client_target_never_resolves_to_a_page() {
        let titles = HashMap::from([("client.md".to_string(), "client".to_string())]);
        assert_eq!(
            resolve_wikilink(
                "client:acme-gmbh",
                &["client.md".to_string()],
                &titles,
                "x.md"
            ),
            None
        );
    }

    #[test]
    fn linkify_encodes_client_links() {
        assert!(
            linkify_wikilinks("see [[client:acme-gmbh|Acme]]").contains("(wiki:client%3Aacme-gmbh")
        );
    }
}
