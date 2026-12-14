//! Built-in mode: Claude Code links from eee history.
//!
//! Owner: T2.7 (docs/plans/palette-3-plan.md). Repos come from magic's eee history
//! (`$EEE_HISTORY_FILE`, else `~/.config/eee/history`, one repo per line, most recent first; a
//! relative line is `~/github.com/<line>`). `owner/name` is read from the repo's git `origin`
//! (`.git/config`); a repo whose origin is not on github.com is skipped. The query is the prompt;
//! `owner/name <prompt>` puts that repo first. Enter opens
//! `https://claude.ai/code?prompt=<q>&repo=<owner/name>&branch=main` (REF `claudeCodeUrl`).

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use palette_core::modes::{ActionReq, Mode, ModeMeta, Query, Sink};
use palette_core::proto::Item;

const BASE_URL: &str = "https://claude.ai/code";
const ID_PREFIX: &str = "claude-code:";

/// The env values the mode reads (injected so tests do not touch the process env).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CcEnv {
    pub home: Option<PathBuf>,
    /// `EEE_HISTORY_FILE`.
    pub history_file: Option<PathBuf>,
}

impl CcEnv {
    pub fn from_env() -> CcEnv {
        let var = |k: &str| {
            std::env::var_os(k)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        CcEnv {
            home: var("HOME"),
            history_file: var("EEE_HISTORY_FILE"),
        }
    }

    fn history_path(&self) -> Option<PathBuf> {
        self.history_file
            .clone()
            .or_else(|| self.home.as_ref().map(|h| h.join(".config/eee/history")))
    }

    fn repo_dir(&self, entry: &str) -> Option<PathBuf> {
        let p = Path::new(entry);
        if p.is_absolute() {
            Some(p.to_path_buf())
        } else {
            self.home.as_ref().map(|h| h.join("github.com").join(entry))
        }
    }
}

/// History lines, trimmed, blanks and repeats dropped, order kept.
pub fn parse_history(text: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && seen.insert(l.to_string()))
        .map(String::from)
        .collect()
}

/// `owner/name` of a github.com remote url (https, ssh, scp-like), else None.
pub fn github_repo(url: &str) -> Option<String> {
    let url = url.trim();
    let rest = ["https://", "http://", "ssh://", "git://"]
        .iter()
        .find_map(|s| url.strip_prefix(s))
        .map(|r| r.split_once('@').map_or(r, |(_, h)| h))
        .or_else(|| {
            // scp-like: git@github.com:owner/name.git
            url.split_once('@')
                .map(|(_, r)| r)
                .filter(|r| r.contains(':'))
        })?;
    let path = rest
        .strip_prefix("github.com")
        .or_else(|| rest.strip_prefix("www.github.com"))?;
    let path = path
        .strip_prefix([':', '/'])
        .or_else(|| path.strip_prefix(":/"))?;
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    is_repo_name(path).then(|| path.to_string())
}

/// REF `is_repo_name`: `owner/name` of `[A-Za-z0-9._-]`, not `.` / `..`.
pub fn is_repo_name(v: &str) -> bool {
    let ok = |p: &str| {
        !p.is_empty()
            && p != "."
            && p != ".."
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    matches!(v.split_once('/'), Some((o, n)) if ok(o) && ok(n))
}

/// The `url` of `[remote "origin"]` in a git config.
pub fn origin_url(config: &str) -> Option<String> {
    let mut in_origin = false;
    for line in config.lines().map(str::trim) {
        if line.starts_with('[') {
            in_origin = line.replace(' ', "") == "[remote\"origin\"]";
        } else if in_origin
            && let Some((k, v)) = line.split_once('=')
            && k.trim() == "url"
        {
            return Some(v.trim().to_string());
        }
    }
    None
}

/// What to do with a history entry: its github repo, or skip.
fn resolve(env: &CcEnv, entry: &str) -> Option<String> {
    let dir = env.repo_dir(entry)?;
    match std::fs::read_to_string(dir.join(".git/config")) {
        Ok(cfg) => match origin_url(&cfg) {
            Some(url) => github_repo(&url),
            // No origin: the dir sits under ~/github.com, trust a `owner/name` entry.
            None => is_repo_name(entry).then(|| entry.to_string()),
        },
        Err(_) => is_repo_name(entry).then(|| entry.to_string()),
    }
}

/// Repos in history order, each once.
pub fn repos(env: &CcEnv) -> Vec<String> {
    let Some(text) = env
        .history_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
    else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    parse_history(&text)
        .iter()
        .filter_map(|e| resolve(env, e))
        .filter(|r| seen.insert(r.clone()))
        .collect()
}

/// `encodeURIComponent` with spaces as `+` (REF `plus`).
fn encode(v: &str) -> String {
    let mut out = String::new();
    for b in v.bytes() {
        match b {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// REF `claudeCodeUrl`: spaces in the prompt as `+`, the repo's slash kept.
pub fn claude_code_url(repo: &str, prompt: &str, branch: &str) -> String {
    let repo_path: Vec<String> = repo
        .split('/')
        .map(|p| encode(p).replace('+', "%20"))
        .collect();
    format!(
        "{BASE_URL}?prompt={}&repo={}&branch={}",
        encode(prompt),
        repo_path.join("/"),
        encode(branch)
    )
}

/// Split `owner/name rest` when the first word is a known repo; else the whole query is the prompt.
fn split_query<'a>(repos: &[String], q: &'a str) -> (Option<String>, &'a str) {
    let q = q.trim();
    let (first, rest) = q.split_once(char::is_whitespace).unwrap_or((q, ""));
    match repos.iter().find(|r| r.eq_ignore_ascii_case(first)) {
        Some(r) => (Some(r.clone()), rest.trim()),
        None => (None, q),
    }
}

/// Items for `query` over `repos`.
pub fn items_for(repos: &[String], query: &str) -> Vec<Item> {
    let (first, prompt) = split_query(repos, query);
    let mut order: Vec<&String> = repos.iter().collect();
    if let Some(f) = &first {
        order.sort_by_key(|r| *r != f); // stable: the chosen repo first
    }
    order
        .into_iter()
        .map(|repo| Item {
            id: format!("{ID_PREFIX}{repo}"),
            title: repo.clone(),
            subtitle: Some(if prompt.is_empty() {
                "type the prompt".into()
            } else {
                prompt.into()
            }),
            // Order kept: the whole query is the prompt, not a filter.
            score: Some(0.0),
            url: (!prompt.is_empty()).then(|| claude_code_url(repo, prompt, "main")),
            ..Item::default()
        })
        .collect()
}

struct ClaudeCode {
    meta: ModeMeta,
    env: CcEnv,
}

impl Mode for ClaudeCode {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }

    fn query(&mut self, q: &Query, sink: Sink) {
        let repos = repos(&self.env);
        if repos.is_empty() {
            let file = self
                .env
                .history_path()
                .map_or_else(String::new, |p| p.display().to_string());
            sink.empty(format!("No repositories in the eee history {file}"));
        } else {
            sink.items(items_for(&repos, &q.text));
        }
    }

    /// Enter on a repo with no prompt typed (with one, the host opens the `url`).
    fn action(&mut self, _a: &ActionReq, sink: Sink) {
        sink.error("Type a prompt for Claude Code");
    }
}

/// Registry constructor (signature frozen).
pub fn new(ctx: palette_core::modes::Ctx) -> Box<dyn palette_core::modes::Mode> {
    with_env(ctx.meta, CcEnv::from_env())
}

fn with_env(meta: ModeMeta, env: CcEnv) -> Box<dyn Mode> {
    Box::new(ClaudeCode { meta, env })
}

#[cfg(test)]
mod tests {
    use super::*;
    use palette_core::proto::PluginMsg;

    #[test]
    fn urls_like_ref() {
        assert_eq!(
            claude_code_url("o/r", "fix the bug & go", "main"),
            "https://claude.ai/code?prompt=fix+the+bug+%26+go&repo=o/r&branch=main"
        );
        assert_eq!(
            claude_code_url("a-b/c.d", "ü?", "feat/x y"),
            "https://claude.ai/code?prompt=%C3%BC%3F&repo=a-b/c.d&branch=feat%2Fx+y"
        );
    }

    #[test]
    fn github_urls() {
        for u in [
            "git@github.com:o/r.git",
            "https://github.com/o/r",
            "https://github.com/o/r.git",
            "https://user:tok@github.com/o/r.git/",
            "ssh://git@github.com/o/r.git",
        ] {
            assert_eq!(github_repo(u).as_deref(), Some("o/r"), "{u}");
        }
        for u in [
            "git@gitlab.com:o/r.git",
            "https://example.com/o/r",
            "https://github.com/o",
            "https://github.com/o/r/x",
            "/local/path",
            "",
        ] {
            assert_eq!(github_repo(u), None, "{u}");
        }
    }

    #[test]
    fn origin_section_only() {
        let cfg = "[core]\n\turl = nope\n[remote \"up\"]\n\turl = u1\n[remote \"origin\"]\n\tfetch = x\n\turl = git@github.com:o/r.git\n";
        assert_eq!(origin_url(cfg).as_deref(), Some("git@github.com:o/r.git"));
        assert_eq!(origin_url("[core]\n"), None);
    }

    #[test]
    fn history_dedups_in_order() {
        assert_eq!(parse_history("b/x\n\n a/y \nb/x\n"), ["b/x", "a/y"]);
    }

    fn fixture() -> (tempfile::TempDir, CcEnv) {
        let t = tempfile::tempdir().unwrap();
        let home = t.path().to_path_buf();
        let mk = |name: &str, cfg: Option<&str>| {
            let d = home.join("github.com").join(name);
            std::fs::create_dir_all(d.join(".git")).unwrap();
            if let Some(c) = cfg {
                std::fs::write(d.join(".git/config"), c).unwrap();
            }
        };
        mk(
            "org/a",
            Some("[remote \"origin\"]\n\turl = git@github.com:renamed/a.git\n"),
        );
        mk(
            "org/b",
            Some("[remote \"origin\"]\n\turl = git@gitlab.com:org/b.git\n"),
        );
        mk("org/c", None);
        std::fs::write(home.join("hist"), "org/a\norg/b\norg/c\norg/gone\norg/a\n").unwrap();
        let env = CcEnv {
            home: Some(home.clone()),
            history_file: Some(home.join("hist")),
        };
        (t, env)
    }

    #[test]
    fn repos_from_history_skip_non_github() {
        let (_t, env) = fixture();
        assert_eq!(repos(&env), ["renamed/a", "org/c", "org/gone"]);
        // default path honours HOME when no override
        let env2 = CcEnv {
            history_file: None,
            ..env.clone()
        };
        assert!(repos(&env2).is_empty());
        let h = env.home.as_ref().unwrap().join(".config/eee");
        std::fs::create_dir_all(&h).unwrap();
        std::fs::write(h.join("history"), "x/y\n").unwrap();
        assert_eq!(repos(&env2), ["x/y"]);
    }

    #[test]
    fn items_prompt_and_repo_choice() {
        let repos = vec!["o/a".to_string(), "o/b".to_string()];
        let none = items_for(&repos, "");
        assert!(none.iter().all(|i| i.url.is_none()));
        let it = items_for(&repos, "add tests");
        assert_eq!(
            it[0].url.as_deref(),
            Some("https://claude.ai/code?prompt=add+tests&repo=o/a&branch=main")
        );
        let it = items_for(&repos, "o/b add tests");
        assert_eq!(it[0].title, "o/b");
        assert_eq!(
            it[0].url.as_deref(),
            Some("https://claude.ai/code?prompt=add+tests&repo=o/b&branch=main")
        );
        assert!(it[0].host_enter());
    }

    #[test]
    fn mode_answers_and_errors_without_prompt() {
        let (_t, env) = fixture();
        let meta = ModeMeta {
            id: "claude_code".into(),
            prefix: "c".into(),
            ..ModeMeta::default()
        };
        let mut m = with_env(meta, env);
        let (sink, rx) = Sink::pair(1, "claude_code");
        m.query(
            &Query {
                id: 1,
                text: "hi".into(),
                ..Query::default()
            },
            sink,
        );
        match &rx.try_recv().unwrap().msg {
            PluginMsg::Items {
                items, more: false, ..
            } => assert_eq!(items.len(), 3),
            o => panic!("{o:?}"),
        }
        let (sink, rx) = Sink::pair(2, "claude_code");
        m.action(
            &ActionReq {
                id: 2,
                action: "default".into(),
                ..ActionReq::default()
            },
            sink,
        );
        assert!(matches!(
            rx.try_recv().unwrap().msg,
            PluginMsg::Error { .. }
        ));
        // missing history: empty list with a message
        let mut m = with_env(ModeMeta::default(), CcEnv::default());
        let (sink, rx) = Sink::pair(3, "claude_code");
        m.query(&Query::default(), sink);
        assert!(matches!(
            rx.try_recv().unwrap().msg,
            PluginMsg::Items {
                empty_text: Some(_),
                ..
            }
        ));
    }
}
