//! Knowledge base files (`.kh/raw`, `.kh/wiki`, `.kh/journal`, `.kh/search.kb.json`): raw note
//! naming and content, the lists, the set-up plan and the managed section of `CLAUDE.md` /
//! `AGENTS.md`, the search index. Port of REF `console/lib/github-kb.ts` and `kb-skills.ts`
//! (the pure parts). The skill texts themselves are assets of the `kh` crate and come in as a
//! [`Scaffold`].

use jiff::Zoned;
use serde_json::Value;

pub const KB_DIR: &str = ".kh";
pub const RAW_DIR: &str = ".kh/raw";
pub const PROCESSED_DIR: &str = ".kh/raw/processed";
pub const WIKI_DIR: &str = ".kh/wiki";
pub const JOURNAL_DIR: &str = ".kh/journal";
pub const SEARCH_INDEX: &str = ".kh/search.kb.json";
pub const VERSION_FILE: &str = ".kh/.skill-version";
/// Version of the skills a set-up writes (REF `KB_SKILL_VERSION`).
pub const KB_SKILL_VERSION: &str = "1.9.0";
/// `CLAUDE.md`, and `AGENTS.md` for agents that read it instead; both get the same section.
pub const AGENT_INSTRUCTION_FILES: [&str; 2] = ["CLAUDE.md", "AGENTS.md"];

/// The four lists of the knowledge base.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KbDir {
    Raw,
    Wiki,
    Processed,
    Journal,
}

impl KbDir {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "raw" | "inbox" => Some(Self::Raw),
            "wiki" => Some(Self::Wiki),
            "processed" => Some(Self::Processed),
            "journal" => Some(Self::Journal),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Raw => "raw",
            Self::Wiki => "wiki",
            Self::Processed => "processed",
            Self::Journal => "journal",
        }
    }

    pub fn dir(self) -> &'static str {
        match self {
            Self::Raw => RAW_DIR,
            Self::Wiki => WIKI_DIR,
            Self::Processed => PROCESSED_DIR,
            Self::Journal => JOURNAL_DIR,
        }
    }

    pub const ALL: [KbDir; 4] = [Self::Raw, Self::Wiki, Self::Processed, Self::Journal];

    /// Whether `path` is a page of this list: a `.md` file directly in the folder (the wiki also
    /// takes subfolders), never `.gitkeep`.
    pub fn holds(self, path: &str) -> bool {
        let Some(rest) = path
            .strip_prefix(self.dir())
            .and_then(|r| r.strip_prefix('/'))
        else {
            return false;
        };
        rest.ends_with(".md") && (self == Self::Wiki || !rest.contains('/'))
    }
}

/// `[^a-z0-9]+` -> `-`, lowercase, at most 40, trimmed of `-`, else `note`.
pub fn raw_note_slug(title: &str) -> String {
    let mut out = String::new();
    let mut gap = false;
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            if gap && !out.is_empty() {
                out.push('-');
            }
            gap = false;
            out.push(c.to_ascii_lowercase());
        } else {
            gap = true;
        }
    }
    out.truncate(40);
    let slug = out.trim_end_matches('-');
    if slug.is_empty() {
        "note".into()
    } else {
        slug.into()
    }
}

/// The path and content of a raw note: `.kh/raw/<ms>-<slug>.md`, frontmatter as the console and
/// the extension write it (`processed: false`, the date in UTC). No tags = `general`.
pub fn raw_note(title: &str, text: &str, tags: &[String], now: &Zoned) -> (String, String) {
    let ms = now.timestamp().as_millisecond();
    let date = now.timestamp().strftime("%Y-%m-%d").to_string();
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let escaped = title.replace('"', "\\\"");
    let tags: Vec<&str> = tags
        .iter()
        .map(|t| t.trim())
        .filter(|t| !t.is_empty())
        .collect();
    let tag_list = if tags.is_empty() {
        "general".to_string()
    } else {
        tags.join(", ")
    };
    (
        format!("{RAW_DIR}/{ms}-{}.md", raw_note_slug(&title)),
        format!(
            "---\ntitle: \"{escaped}\"\nurl: ''\ndate: {date}\nprocessed: false\ntags: [{tag_list}]\n---\n\n{}\n",
            text.trim()
        ),
    )
}

// --- set-up -------------------------------------------------------------------------------

/// What a set-up writes. `data` files are created when missing and never overwritten (notes,
/// log, schema); `skills` are also rewritten when an older version installed them.
#[derive(Clone, Debug, Default)]
pub struct Scaffold {
    pub version: String,
    pub data: Vec<(String, String)>,
    pub skills: Vec<(String, String)>,
    /// The body of the managed section of `CLAUDE.md` / `AGENTS.md`.
    pub agent_section: String,
}

const SECTION_START: &str =
    "<!-- kaihuman:start — managed by the kaihuman console; edits here are replaced -->";
const SECTION_END: &str = "<!-- kaihuman:end -->";

fn section(claude_md: &str) -> String {
    format!("{SECTION_START}\n{}\n{SECTION_END}\n", claude_md.trim())
}

/// An agent instruction file with kaihuman's section added or brought up to date. Only the
/// section between the markers is kaihuman's: the user's text around it is kept. A file an older
/// version wrote in full (no markers) is replaced, since all of it was kaihuman's.
pub fn merge_agent_instructions(existing: Option<&str>, claude_md: &str) -> String {
    let new = section(claude_md);
    let Some(existing) = existing.filter(|e| !e.trim().is_empty()) else {
        return new;
    };
    let old_file = existing.starts_with("# Knowledge Base")
        && existing["# Knowledge Base".len()..]
            .trim_start()
            .starts_with("This repo is a personal");
    if old_file {
        return new;
    }
    if let Some(start) = existing.find(SECTION_START)
        && let Some(end) = existing[start..]
            .find(SECTION_END)
            .map(|e| e + start)
            .filter(|e| *e > start)
    {
        let after = &existing[end + SECTION_END.len()..];
        let after = after.strip_prefix('\n').unwrap_or(after);
        return format!("{}{new}{after}", &existing[..start]);
    }
    format!("{}\n\n{new}", existing.trim_end())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupStatus {
    /// Never set up and `install` is off.
    Missing,
    Current,
    /// There are files to write.
    Outdated,
}

#[derive(Clone, Debug)]
pub struct SetupPlan {
    pub status: SetupStatus,
    /// The skill version the repository has, if any.
    pub installed: Option<String>,
    pub writes: Vec<(String, String)>,
}

/// Which files bring the repository up to date. `exists`/`read` answer for the repository;
/// the files to read are `VERSION_FILE` and [`AGENT_INSTRUCTION_FILES`]. A repository that was
/// never set up gets nothing unless `install` is set.
pub fn plan_setup(
    exists: &dyn Fn(&str) -> bool,
    read: &dyn Fn(&str) -> Option<String>,
    scaffold: &Scaffold,
    install: bool,
) -> SetupPlan {
    if !exists(VERSION_FILE) && !install {
        return SetupPlan {
            status: SetupStatus::Missing,
            installed: None,
            writes: Vec::new(),
        };
    }
    let installed = read(VERSION_FILE).map(|v| v.trim().to_string());
    let outdated = installed.as_deref() != Some(scaffold.version.as_str());
    let mut writes: Vec<(String, String)> = Vec::new();
    for (path, content) in scaffold.data.iter().chain(&scaffold.skills) {
        let is_skill = scaffold.skills.iter().any(|(p, _)| p == path);
        if !exists(path) || (outdated && is_skill) {
            writes.push((path.clone(), content.clone()));
        }
    }
    if !writes.is_empty() || AGENT_INSTRUCTION_FILES.iter().any(|p| !exists(p)) {
        for path in AGENT_INSTRUCTION_FILES {
            let existing = read(path);
            let merged = merge_agent_instructions(existing.as_deref(), &scaffold.agent_section);
            if existing.as_deref() != Some(merged.as_str()) {
                writes.push((path.to_string(), merged));
            }
        }
    }
    SetupPlan {
        status: if writes.is_empty() {
            SetupStatus::Current
        } else {
            SetupStatus::Outdated
        },
        installed,
        writes,
    }
}

/// The commit message of a set-up (REF `syncKB`).
pub fn setup_message(installed: Option<&str>, version: &str) -> String {
    match installed {
        None => "chore: set up kaihuman knowledge base and agent skills".to_string(),
        Some(_) => format!("chore: update kaihuman agent skills to v{version}"),
    }
}

// --- search index ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KbHit {
    /// Filename in `.kh/wiki`.
    pub page: String,
    pub title: Option<String>,
    pub kind: Option<String>,
    pub tags: Vec<String>,
    /// Query words found.
    pub score: usize,
}

/// Lowercase words of a query (split on anything that is not a letter or digit).
pub fn query_words(query: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for w in query
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
    {
        if !words.iter().any(|x| x == w) {
            words.push(w.to_string());
        }
    }
    words
}

/// Looks the words of `query` up in the `index` map of `.kh/search.kb.json` and ranks pages by
/// the number of words that hit (ties by filename). `None`: the text is not an index.
pub fn search_index(text: &str, query: &str, limit: usize) -> Option<Vec<KbHit>> {
    let v: Value = serde_json::from_str(text).ok()?;
    let index = v.get("index")?.as_object()?;
    let pages = v.get("pages").and_then(Value::as_object);
    let mut score: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for word in query_words(query) {
        let mut hit: Vec<&str> = Vec::new();
        for (term, files) in index {
            if *term == word
                && let Some(files) = files.as_array()
            {
                hit.extend(files.iter().filter_map(Value::as_str));
            }
        }
        hit.sort_unstable();
        hit.dedup();
        for f in hit {
            *score.entry(f.to_string()).or_default() += 1;
        }
    }
    let mut ranked: Vec<(String, usize)> = score.into_iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Some(
        ranked
            .into_iter()
            .take(limit)
            .map(|(page, score)| {
                let meta = pages.and_then(|p| p.get(&page));
                let text = |k: &str| {
                    meta.and_then(|m| m.get(k))
                        .and_then(Value::as_str)
                        .map(String::from)
                };
                KbHit {
                    title: text("title"),
                    kind: text("type"),
                    tags: meta
                        .and_then(|m| m.get("tags"))
                        .and_then(Value::as_array)
                        .map(|a| {
                            a.iter()
                                .filter_map(Value::as_str)
                                .map(String::from)
                                .collect()
                        })
                        .unwrap_or_default(),
                    page,
                    score,
                }
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    const SECTION_BODY: &str = "# Knowledge Base\n\nManaged.\n";

    fn now() -> Zoned {
        "2026-12-12T10:00:00+01:00[Europe/Berlin]".parse().unwrap()
    }

    #[test]
    fn raw_note_is_named_by_millis_and_slug() {
        let (path, content) = raw_note("Spaced  \"Repetition\" works", "Body.\n", &[], &now());
        assert_eq!(
            path,
            format!("{RAW_DIR}/1797066000000-spaced-repetition-works.md")
        );
        assert_eq!(
            content,
            "---\ntitle: \"Spaced \\\"Repetition\\\" works\"\nurl: ''\ndate: 2026-12-12\nprocessed: false\ntags: [general]\n---\n\nBody.\n"
        );
        let (_, tagged) = raw_note("T", "x", &["a".into(), "b".into()], &now());
        assert!(tagged.contains("tags: [a, b]\n"));
    }

    #[test]
    fn slug_falls_back_and_cuts() {
        assert_eq!(raw_note_slug("!!!"), "note");
        assert!(raw_note_slug(&"ab ".repeat(30)).len() <= 40);
        assert!(!raw_note_slug(&"ab ".repeat(30)).ends_with('-'));
    }

    #[test]
    fn lists_hold_direct_children_only_except_the_wiki() {
        assert!(KbDir::Raw.holds(".kh/raw/1-a.md"));
        assert!(!KbDir::Raw.holds(".kh/raw/processed/1-a.md"));
        assert!(KbDir::Processed.holds(".kh/raw/processed/1-a.md"));
        assert!(!KbDir::Raw.holds(".kh/raw/.gitkeep"));
        assert!(KbDir::Wiki.holds(".kh/wiki/sub/page.md"));
        assert!(!KbDir::Journal.holds(".kh/journal/2026/x.md"));
        assert_eq!(KbDir::parse("inbox"), Some(KbDir::Raw));
        assert_eq!(KbDir::parse("nope"), None);
    }

    #[test]
    fn merge_writes_only_the_section_when_there_is_no_file_or_an_empty_one() {
        let section = section(SECTION_BODY);
        assert_eq!(merge_agent_instructions(None, SECTION_BODY), section);
        assert_eq!(merge_agent_instructions(Some(" \n"), SECTION_BODY), section);
    }

    #[test]
    fn merge_appends_to_the_users_file_and_keeps_their_text() {
        let own = "# My repo\n\nUse pnpm.\n";
        assert_eq!(
            merge_agent_instructions(Some(own), SECTION_BODY),
            format!("# My repo\n\nUse pnpm.\n\n{}", section(SECTION_BODY))
        );
    }

    #[test]
    fn merge_replaces_only_the_section_between_the_markers() {
        let file = format!("# Mine\n\n{SECTION_START}\nold text\n{SECTION_END}\n## Also mine\n");
        assert_eq!(
            merge_agent_instructions(Some(&file), SECTION_BODY),
            format!("# Mine\n\n{}## Also mine\n", section(SECTION_BODY))
        );
    }

    #[test]
    fn merge_is_stable_and_replaces_a_whole_old_file() {
        let once = merge_agent_instructions(Some("# Mine\n"), SECTION_BODY);
        assert_eq!(merge_agent_instructions(Some(&once), SECTION_BODY), once);
        let old = "# Knowledge Base\n\nThis repo is a personal AI knowledge base.\n";
        assert_eq!(
            merge_agent_instructions(Some(old), SECTION_BODY),
            section(SECTION_BODY)
        );
    }

    fn scaffold() -> Scaffold {
        Scaffold {
            version: "2.0.0".into(),
            data: vec![
                (".kh/schema.md".into(), "schema".into()),
                (".kh/raw/.gitkeep".into(), String::new()),
            ],
            skills: vec![
                (VERSION_FILE.into(), "2.0.0".into()),
                (".claude/commands/kb-ask.md".into(), "ask".into()),
            ],
            agent_section: SECTION_BODY.into(),
        }
    }

    fn plan(files: &[(&str, &str)], install: bool) -> SetupPlan {
        let map: HashMap<String, String> = files
            .iter()
            .map(|(p, c)| (p.to_string(), c.to_string()))
            .collect();
        plan_setup(
            &|p| map.contains_key(p),
            &|p| map.get(p).cloned(),
            &scaffold(),
            install,
        )
    }

    #[test]
    fn a_repo_never_set_up_gets_nothing_unless_install() {
        let p = plan(&[("README.md", "x")], false);
        assert_eq!(p.status, SetupStatus::Missing);
        assert!(p.writes.is_empty());
        let p = plan(&[("README.md", "x")], true);
        assert_eq!(p.status, SetupStatus::Outdated);
        let paths: Vec<_> = p.writes.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(
            paths,
            [
                ".kh/schema.md",
                ".kh/raw/.gitkeep",
                VERSION_FILE,
                ".claude/commands/kb-ask.md",
                "CLAUDE.md",
                "AGENTS.md"
            ]
        );
        assert_eq!(
            setup_message(p.installed.as_deref(), "2.0.0"),
            "chore: set up kaihuman knowledge base and agent skills"
        );
    }

    #[test]
    fn a_current_repo_has_nothing_to_write() {
        let section = section(SECTION_BODY);
        let files = [
            (VERSION_FILE, "2.0.0\n"),
            (".kh/schema.md", "mine"),
            (".kh/raw/.gitkeep", ""),
            (".claude/commands/kb-ask.md", "ask"),
            ("CLAUDE.md", section.as_str()),
            ("AGENTS.md", section.as_str()),
        ];
        let p = plan(&files, false);
        assert_eq!(p.status, SetupStatus::Current);
        assert!(p.writes.is_empty());
    }

    #[test]
    fn an_old_version_rewrites_skills_but_never_data_files() {
        let section = section(SECTION_BODY);
        let files = [
            (VERSION_FILE, "1.0.0"),
            (".kh/schema.md", "mine"),
            (".kh/raw/.gitkeep", ""),
            (".claude/commands/kb-ask.md", "old ask"),
            ("CLAUDE.md", section.as_str()),
            ("AGENTS.md", section.as_str()),
        ];
        let p = plan(&files, false);
        let paths: Vec<_> = p.writes.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(paths, [VERSION_FILE, ".claude/commands/kb-ask.md"]);
        assert_eq!(
            setup_message(p.installed.as_deref(), "2.0.0"),
            "chore: update kaihuman agent skills to v2.0.0"
        );
    }

    #[test]
    fn index_search_ranks_by_words_hit() {
        let index = r#"{"version":"1","pages":{"a.md":{"title":"A","type":"concept","tags":["x"]},"b.md":{"title":"B"}},
            "index":{"react":["a.md","b.md"],"hooks":["a.md"]}}"#;
        let hits = search_index(index, "React hooks!", 10).unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(
            (
                hits[0].page.as_str(),
                hits[0].score,
                hits[0].title.as_deref()
            ),
            ("a.md", 2, Some("A"))
        );
        assert_eq!(hits[0].tags, ["x"]);
        assert_eq!((hits[1].page.as_str(), hits[1].score), ("b.md", 1));
        assert_eq!(search_index(index, "nothing", 10).unwrap(), vec![]);
        assert_eq!(search_index(index, "react", 1).unwrap().len(), 1);
        assert!(search_index("not json", "x", 5).is_none());
    }
}
