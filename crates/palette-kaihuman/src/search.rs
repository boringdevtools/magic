//! Search (kh plan section 6): file names, then contents, over the store's tree. Owner: C1.
//!
//! `scan(store, query, filter)`: filename hits (basename, case-insensitive: exact stem >
//! prefix > substring > path), content hits over text blobs (suffix allowlist, 1 MiB cap, no
//! `.enc`, binaries or pdf/xml). Kinds with a parser (todos, ideas, prompts, commands, action
//! logs) give one hit per record, ranked exact id > title prefix > title substring > tag > body;
//! every other file gives line hits. Ties by path. Blobs come through the [`BlobCache`].

use regex::{Regex, RegexBuilder};
use serde::Serialize;

use crate::error::KhError;
use crate::formats::kinds::kind_of;
use crate::gh::client::Client;
use crate::store::cache::BlobCache;
use crate::store::{Entry, Store};

/// Largest blob searched.
pub const MAX_BYTES: u64 = 1024 * 1024;
const TEXT_EXTENSIONS: [&str; 12] = [
    "md", "markdown", "txt", "csv", "tsv", "json", "jsonl", "yaml", "yml", "toml", "org", "rst",
];
const LINES_PER_FILE: usize = 10;

pub const EXACT: u32 = 1000;
pub const PREFIX: u32 = 800;
pub const SUBSTRING: u32 = 600;
pub const TAG: u32 = 400;
pub const PATH: u32 = 300;
pub const BODY: u32 = 200;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Hit {
    pub kind: String,
    pub path: String,
    /// 1-based line of a content hit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub text: String,
    pub score: u32,
    /// `name`, `content` or `remote`.
    pub matched: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

pub struct Filter {
    /// Only files of this kind (`formats::kinds`).
    pub kind: Option<String>,
    /// Filenames only: no blob is read.
    pub name_only: bool,
    pub regex: bool,
    /// 0 = all.
    pub limit: usize,
    pub cache: BlobCache,
}

impl Default for Filter {
    fn default() -> Self {
        Filter {
            kind: None,
            name_only: false,
            regex: false,
            limit: 50,
            cache: BlobCache::memory(),
        }
    }
}

enum Matcher {
    Sub(String),
    Re(Regex),
}

impl Matcher {
    fn new(query: &str, regex: bool) -> Result<Self, KhError> {
        if query.is_empty() {
            return Err(KhError::Usage("search needs a query".into()));
        }
        if !regex {
            return Ok(Matcher::Sub(query.to_lowercase()));
        }
        RegexBuilder::new(query)
            .case_insensitive(true)
            .multi_line(true)
            .size_limit(1 << 20)
            .build()
            .map(Matcher::Re)
            .map_err(|e| KhError::Usage(format!("bad regex: {e}")))
    }

    fn is_match(&self, s: &str) -> bool {
        match self {
            Matcher::Sub(q) => s.to_lowercase().contains(q.as_str()),
            Matcher::Re(r) => r.is_match(s),
        }
    }

    fn is_exact(&self, s: &str) -> bool {
        match self {
            Matcher::Sub(q) => s.to_lowercase() == *q,
            Matcher::Re(r) => r
                .find(s)
                .is_some_and(|m| m.start() == 0 && m.end() == s.len()),
        }
    }

    fn is_prefix(&self, s: &str) -> bool {
        match self {
            Matcher::Sub(q) => s.to_lowercase().starts_with(q.as_str()),
            Matcher::Re(r) => r.find(s).is_some_and(|m| m.start() == 0),
        }
    }
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn name_score(m: &Matcher, path: &str) -> u32 {
    let base = basename(path);
    let stem = base.split('.').next().unwrap_or(base);
    if m.is_exact(base) || m.is_exact(stem) {
        EXACT
    } else if m.is_prefix(base) {
        PREFIX
    } else if m.is_match(base) {
        SUBSTRING
    } else if m.is_match(path) {
        PATH
    } else {
        0
    }
}

fn searchable(e: &Entry) -> bool {
    if e.size > MAX_BYTES {
        return false;
    }
    let lower = e.path.to_lowercase();
    lower
        .rsplit_once('.')
        .is_some_and(|(_, ext)| TEXT_EXTENSIONS.contains(&ext))
}

/// One searchable thing of a file with a parser.
struct Rec {
    line: Option<usize>,
    id: Option<String>,
    title: String,
    tags: Vec<String>,
    body: Vec<String>,
}

fn rec_score(m: &Matcher, r: &Rec) -> u32 {
    if r.id.as_deref().is_some_and(|i| m.is_exact(i)) {
        EXACT
    } else if m.is_prefix(&r.title) {
        PREFIX
    } else if m.is_match(&r.title) {
        SUBSTRING
    } else if r.tags.iter().any(|t| m.is_match(t)) {
        TAG
    } else if r.body.iter().any(|b| m.is_match(b)) {
        BODY
    } else {
        0
    }
}

fn records(kind: &str, path: &str, text: &str) -> Vec<Rec> {
    use crate::formats::{action_log, commands, ideas, prompts, todos};
    match kind {
        "todo" => {
            let data = todos::parse_todos(text);
            let lines: Vec<usize> = text
                .lines()
                .enumerate()
                .filter(|(_, l)| l.trim_start().starts_with("- ["))
                .map(|(i, _)| i + 1)
                .collect();
            let aligned = lines.len() == data.items.len();
            data.items
                .into_iter()
                .enumerate()
                .map(|(i, it)| Rec {
                    line: aligned.then(|| lines[i]),
                    id: it.todo_id,
                    title: it.text,
                    tags: it.tags,
                    body: vec![],
                })
                .collect()
        }
        "idea" => {
            let idea = ideas::parse_idea(text);
            let slug = path
                .rsplit('/')
                .next()
                .and_then(|n| n.strip_suffix(".md"))
                .map(String::from);
            let mut body = vec![idea.summary];
            body.extend(idea.log.into_iter().map(|l| l.text));
            body.extend(idea.challenges.into_iter().map(|c| c.text));
            body.push(idea.braindump);
            body.extend(idea.product);
            vec![Rec {
                line: None,
                id: slug,
                title: idea.title,
                tags: idea.tags,
                body,
            }]
        }
        "prompts" => prompts::parse_prompts(text)
            .into_iter()
            .map(|p| Rec {
                line: None,
                id: None,
                title: p.title,
                tags: p.tags,
                body: vec![p.body],
            })
            .collect(),
        "commands" => commands::parse_commands(text)
            .into_iter()
            .map(|c| Rec {
                line: None,
                id: None,
                title: c.title,
                tags: c.tags,
                body: vec![c.command, c.note],
            })
            .collect(),
        "actionlog" => action_log::parse_action_log(text)
            .entries
            .into_iter()
            .map(|e| Rec {
                line: None,
                id: None,
                title: e.description,
                tags: e.tags,
                body: vec![e.timestamp],
            })
            .collect(),
        "bookmarks" => crate::formats::bookmarks::parse_bookmarks(text)
            .bookmarks
            .into_iter()
            .map(|b| Rec {
                line: None,
                id: Some(b.id),
                title: b.title,
                tags: b.tags,
                body: vec![b.url],
            })
            .collect(),
        "wiki" => {
            let meta = crate::formats::wiki_links::parse_frontmatter(text);
            let slug = path
                .rsplit('/')
                .next()
                .map(|n| n.strip_suffix(".md").unwrap_or(n).to_string());
            vec![Rec {
                line: None,
                id: slug.clone(),
                title: meta.title.or(slug).unwrap_or_default(),
                tags: meta.tags,
                body: vec![],
            }]
        }
        _ => vec![],
    }
}

fn clip(s: &str) -> String {
    let t = s.trim();
    match t.char_indices().nth(200) {
        Some((i, _)) => format!("{}…", &t[..i]),
        None => t.to_string(),
    }
}

fn content_hits(m: &Matcher, kind: &str, path: &str, text: &str) -> Vec<Hit> {
    let lines: Vec<&str> = text.lines().collect();
    let first_line = |r: &Rec| {
        r.line
            .or_else(|| lines.iter().position(|l| m.is_match(l)).map(|i| i + 1))
    };
    let mut hits = Vec::new();
    for r in records(kind, path, text) {
        let score = rec_score(m, &r);
        if score > 0 {
            hits.push(Hit {
                kind: kind.into(),
                path: path.into(),
                line: first_line(&r),
                id: r.id.clone(),
                title: Some(r.title.clone()),
                text: clip(&r.title),
                score,
                matched: "content",
                url: None,
            });
        }
    }
    if !hits.is_empty() {
        return hits;
    }
    lines
        .iter()
        .enumerate()
        .filter(|(_, l)| m.is_match(l))
        .take(LINES_PER_FILE)
        .map(|(i, l)| Hit {
            kind: kind.into(),
            path: path.into(),
            line: Some(i + 1),
            id: None,
            title: None,
            text: clip(l),
            score: BODY,
            matched: "content",
            url: None,
        })
        .collect()
}

fn is_text(bytes: &[u8]) -> Option<&str> {
    if bytes.iter().take(8192).any(|b| *b == 0) {
        return None;
    }
    std::str::from_utf8(bytes).ok()
}

/// Filename and content hits for `query`, best first.
pub fn scan(store: &dyn Store, query: &str, filter: &Filter) -> Result<Vec<Hit>, KhError> {
    let m = Matcher::new(query, filter.regex)?;
    let tree = store.tree()?;
    let entries: Vec<(&Entry, &'static str)> = tree
        .iter()
        .map(|e| (e, kind_of(&e.path)))
        .filter(|(_, k)| filter.kind.as_deref().is_none_or(|w| w == *k))
        .collect();
    let mut hits = Vec::new();
    for (e, kind) in &entries {
        let score = name_score(&m, &e.path);
        if score > 0 {
            hits.push(Hit {
                kind: (*kind).into(),
                path: e.path.clone(),
                line: None,
                id: None,
                title: None,
                text: e.path.clone(),
                score,
                matched: "name",
                url: None,
            });
        }
    }
    if !filter.name_only {
        let wanted: Vec<(&Entry, &str)> = entries
            .iter()
            .filter(|(e, k)| *k != "enc" && searchable(e))
            .map(|(e, k)| (*e, *k))
            .collect();
        let refs: Vec<&Entry> = wanted.iter().map(|(e, _)| *e).collect();
        // a local clone is read from disk; hashing and caching it would only cost
        let scratch = BlobCache::memory();
        let cache = if store.kind() == "local" {
            &scratch
        } else {
            &filter.cache
        };
        let blobs = cache.load(store, &refs)?;
        for ((e, kind), blob) in wanted.iter().zip(blobs) {
            let Some(text) = blob.as_deref().and_then(|b| is_text(b)) else {
                continue;
            };
            if !m.is_match(text) {
                continue;
            }
            hits.extend(content_hits(&m, kind, &e.path, text));
        }
    }
    hits.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.line.cmp(&b.line))
    });
    if filter.limit > 0 {
        hits.truncate(filter.limit);
    }
    Ok(hits)
}

/// GitHub code search (`--remote`): paths only, no blob is fetched.
pub fn remote(client: &Client, query: &str, limit: usize) -> Result<Vec<Hit>, KhError> {
    if query.is_empty() {
        return Err(KhError::Usage("search needs a query".into()));
    }
    let found = client.search(query).map_err(|e| {
        if e.contains("rate limited") {
            KhError::Other(e)
        } else {
            KhError::Net(e)
        }
    })?;
    let mut hits: Vec<Hit> = found
        .into_iter()
        .map(|h| Hit {
            kind: kind_of(&h.path).into(),
            text: h.name,
            url: Some(h.url),
            path: h.path,
            line: None,
            id: None,
            title: None,
            score: 0,
            matched: "remote",
        })
        .collect();
    if limit > 0 {
        hits.truncate(limit);
    }
    Ok(hits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::mem::MemStore;

    fn f() -> Filter {
        Filter::default()
    }

    #[test]
    fn names_rank_exact_prefix_substring_path() {
        let s = MemStore::with(&[
            ("a/foo.md", "x"),
            ("foobar.md", "x"),
            ("barfoo.md", "x"),
            ("foo/other.md", "x"),
        ]);
        let h = scan(
            &s,
            "foo",
            &Filter {
                name_only: true,
                ..f()
            },
        )
        .unwrap();
        let p: Vec<_> = h.iter().map(|h| (h.path.as_str(), h.score)).collect();
        assert_eq!(
            p,
            [
                ("a/foo.md", EXACT),
                ("foobar.md", PREFIX),
                ("barfoo.md", SUBSTRING),
                ("foo/other.md", PATH)
            ]
        );
    }

    #[test]
    fn todo_records_rank_id_title_tag() {
        let s = MemStore::with(&[(
            "t.todos.md",
            "- [ ] alpha task\n::id:: abcd1234\n- [ ] zeta #alpha\n- [ ] beta alpha thing\n",
        )]);
        let h = scan(&s, "alpha", &f()).unwrap();
        let t: Vec<_> = h.iter().map(|h| (h.score, h.line)).collect();
        assert_eq!(t, [(PREFIX, Some(1)), (SUBSTRING, Some(4)), (TAG, Some(3))]);
        let by_id = scan(&s, "abcd1234", &f()).unwrap();
        assert_eq!(
            (by_id[0].score, by_id[0].id.as_deref()),
            (EXACT, Some("abcd1234"))
        );
    }

    #[test]
    fn bookmark_and_wiki_records_rank_title_tag_url() {
        let s = MemStore::with(&[
            (
                "my.bookmarks.json",
                r#"{"bookmarks":[{"id":"b1","title":"Rust book","url":"https://doc.rust-lang.org","tags":["lang"],"createdAt":"","updatedAt":"","useCount":0}]}"#,
            ),
            (
                ".kh/wiki/alpha.md",
                "---\ntitle: Alpha Plan\ntags: [roadmap]\n---\nbody\n",
            ),
        ]);
        let b = scan(&s, "rust book", &f()).unwrap();
        assert_eq!(
            (b[0].kind.as_str(), b[0].id.as_deref()),
            ("bookmarks", Some("b1"))
        );
        assert!(b.iter().any(|h| h.title.as_deref() == Some("Rust book")));
        let u = scan(&s, "rust-lang", &f()).unwrap();
        assert!(u.iter().any(|h| h.id.as_deref() == Some("b1")));
        let w = scan(&s, "alpha plan", &f()).unwrap();
        let hit = w
            .iter()
            .find(|h| h.kind == "wiki" && h.matched == "content" && h.title.is_some())
            .expect("wiki record");
        assert_eq!(hit.title.as_deref(), Some("Alpha Plan"));
    }

    #[test]
    fn lines_regex_limit_binary_and_enc() {
        let s = MemStore::with(&[
            ("n.md", "one\ntwo Foo\nthree foo\n"),
            ("x.enc", "foo"),
            ("b.md", "foo\0"),
        ]);
        let h = scan(&s, "foo", &f()).unwrap();
        assert_eq!(
            h.iter().map(|h| h.line).collect::<Vec<_>>(),
            [Some(2), Some(3)]
        );
        let h = scan(&s, r"^tw\w+ foo$", &Filter { regex: true, ..f() }).unwrap();
        assert_eq!(h.len(), 1);
        assert_eq!(
            scan(&s, "foo", &Filter { limit: 1, ..f() }).unwrap().len(),
            1
        );
        assert_eq!(
            scan(&s, "(", &Filter { regex: true, ..f() })
                .unwrap_err()
                .code(),
            "usage"
        );
        assert_eq!(scan(&s, "", &f()).unwrap_err().code(), "usage");
    }

    #[test]
    fn warm_search_over_2k_files_is_fast() {
        let s = MemStore::new();
        for i in 0..2000 {
            let body: String = (0..20)
                .map(|l| format!("line {l} of file {i} with some filler words to scan\n"))
                .collect();
            let body = if i % 100 == 0 {
                format!("{body}needle here\n")
            } else {
                body
            };
            s.set(&format!("dir{}/file{i}.md", i % 20), body.as_bytes());
        }
        let filter = f();
        assert_eq!(scan(&s, "needle", &filter).unwrap().len(), 20); // cold: fills the cache
        let t = std::time::Instant::now();
        let h = scan(&s, "needle", &filter).unwrap();
        let ms = t.elapsed().as_millis();
        eprintln!("warm search over 2000 files: {ms} ms");
        assert_eq!(h.len(), 20);
        // 150 ms is the release target; an unoptimised build gets ten times that
        let limit = if cfg!(debug_assertions) { 1500 } else { 150 };
        assert!(ms < limit, "{ms} ms");
    }
}
