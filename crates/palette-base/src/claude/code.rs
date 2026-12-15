//! Built-in mode `>c`: Claude Code session launcher over the eee history.
//!
//! Owner: T2.7 (docs/plans/palette-3-plan.md), launcher added later. Repos come from magic's eee
//! history (`$EEE_HISTORY_FILE`, else `~/.config/eee/history`, one repo per line, most recent
//! first; a relative line is `~/github.com/<line>`). `owner/name` is read from the repo's git
//! `origin` (`.git/config`); a repo whose origin is not on github.com is skipped. The query is
//! the prompt; `owner/name <prompt>` puts that repo first.
//!
//! Rows: recent sessions (`sessions.rs`, one Enter relaunches; action `forget`), `New session…`,
//! then the repos. Enter on `New session…` or a repo asks with host prompt steps: profile (only
//! with 2+ profiles, `palette_core::claude_conf::effective`), local|cloud, then model (local
//! only), repo (unless chosen), prompt (unless typed). Local = terminal in the repo dir running
//! `[env CLAUDE_CONFIG_DIR=…] claude [--model m] [prompt]`; cloud =
//! `https://claude.ai/code?prompt=<q>&repo=<owner/name>&branch=main` (REF `claudeCodeUrl`) in
//! the profile's `chrome_profile` (`<chrome> --profile-directory=<p> <url>`), else the default
//! browser.
//!
//! Presets (`[[preset]]` in `claude.toml`, `palette_core::claude_conf::Preset`) lead `>c` and
//! show in the main search: one Enter starts the session, the typed text (row id, after the
//! preset name when the first word names it) is appended to the preset's `prompt`; nothing typed
//! + `ask_text` = one text step. A preset problem is one row; the other presets still work.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use palette_core::claude_conf::{
    ClaudeToml, Preset, Profile, effective, expand_home, load_toml, toml_path,
};
use palette_core::modes::{ActionReq, Mode, ModeMeta, Query, Sink};
use palette_core::proto::{Choice, Effect, Item, ItemAction, PromptStep, StepKind};
use serde_json::{Value, json};

use super::sessions::{self, Session};

const BASE_URL: &str = "https://claude.ai/code";
const ID_PREFIX: &str = "claude-code:";

/// The env values the mode reads (injected so tests do not touch the process env).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CcEnv {
    pub home: Option<PathBuf>,
    /// `EEE_HISTORY_FILE`.
    pub history_file: Option<PathBuf>,
    /// `OMARCHY_CLAUDE_USAGE_CONF` (last fallback for profiles).
    pub omarchy: Option<PathBuf>,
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
            omarchy: var("OMARCHY_CLAUDE_USAGE_CONF"),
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
    repo_dirs(env).into_iter().map(|(r, _)| r).collect()
}

/// Repos in history order with the local checkout of their first history entry.
pub fn repo_dirs(env: &CcEnv) -> Vec<(String, PathBuf)> {
    let Some(text) = env
        .history_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
    else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    parse_history(&text)
        .iter()
        .filter_map(|e| Some((resolve(env, e)?, env.repo_dir(e)?)))
        .filter(|(r, _)| seen.insert(r.clone()))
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

const NEW: &str = "claude-code:new";
const RECENT: &str = "claude-code:s:";

/// Items for `query` over `repos` (no recents).
pub fn items_for(repos: &[String], query: &str) -> Vec<Item> {
    let (first, prompt) = split_query(repos, query);
    let mut order: Vec<&String> = repos.iter().collect();
    if let Some(f) = &first {
        order.sort_by_key(|r| *r != f); // stable: the chosen repo first
    }
    let sub = if prompt.is_empty() {
        "type the prompt, or Enter to choose where".to_string()
    } else {
        prompt.to_string()
    };
    order
        .into_iter()
        .map(|repo| Item {
            id: format!("{ID_PREFIX}{repo}"),
            title: repo.clone(),
            subtitle: Some(sub.clone()),
            section: Some("Repositories".into()),
            // Order kept: the whole query is the prompt, not a filter.
            score: Some(0.0),
            ephemeral: true,
            ..Item::default()
        })
        .collect()
}

/// Recent session rows, then `New session…` (`query` = the raw query, for the subtitle).
pub fn head_items(recent: &[Session], repos: &[String], query: &str) -> Vec<Item> {
    let (_, prompt) = split_query(repos, query);
    let mut v: Vec<Item> = recent
        .iter()
        .map(|s| Item {
            id: format!("{RECENT}{}", s.key()),
            title: s.title(),
            subtitle: Some(if prompt.is_empty() {
                "Enter starts it again".into()
            } else {
                prompt.to_string()
            }),
            section: Some("Recent sessions".into()),
            score: Some(0.0),
            ephemeral: true,
            actions: vec![
                ItemAction {
                    id: "default".into(),
                    title: "Start".into(),
                    ..ItemAction::default()
                },
                ItemAction {
                    id: "forget".into(),
                    title: "Forget this session".into(),
                    key: Some("ctrl+d".into()),
                    destructive: true,
                    ..ItemAction::default()
                },
            ],
            ..Item::default()
        })
        .collect();
    v.push(Item {
        id: NEW.into(),
        title: "New session…".into(),
        subtitle: Some("profile, local or cloud, model, repository, prompt".into()),
        section: Some("Claude Code".into()),
        score: Some(0.0),
        ephemeral: true,
        ..Item::default()
    });
    v
}

const PRESET: &str = "claude-code:p:";

/// Row id of preset `name` with the text to append (kept in the id: actions carry no query).
fn preset_id(name: &str, text: &str) -> String {
    format!("{PRESET}{}", json!({"n": name, "t": text}))
}

fn preset_row(p: &Preset, text: &str, section: &str) -> Item {
    let mut sub: Vec<String> = vec![if p.cloud() { "cloud" } else { "local" }.into()];
    sub.extend(p.model.clone());
    sub.extend(p.repo.clone());
    let prompt = p.full_prompt(text);
    if !prompt.is_empty() {
        sub.push(prompt);
    } else if p.ask_text {
        sub.push("asks for the text".into());
    }
    Item {
        id: preset_id(&p.name, text),
        title: p.title.clone().unwrap_or_else(|| p.name.clone()),
        subtitle: Some(sub.join(" · ")),
        section: Some(section.into()),
        score: Some(0.0),
        ephemeral: true,
        ..Item::default()
    }
}

/// Preset rows. `>c` (`main` false): every preset; the one named by the first word comes first
/// and gets the rest as its text, the others get the whole query. Main search: nothing while
/// empty; the preset named by the first word (text = the rest), else presets whose name or title
/// contains the query (no text).
pub fn preset_items(presets: &[&Preset], query: &str, main: bool) -> Vec<Item> {
    let q = query.trim();
    let (first, rest) = q.split_once(char::is_whitespace).unwrap_or((q, ""));
    let named = presets
        .iter()
        .position(|p| !first.is_empty() && p.name.eq_ignore_ascii_case(first));
    if main {
        if q.is_empty() {
            return Vec::new();
        }
        if let Some(i) = named {
            return vec![preset_row(presets[i], rest, "Claude Code")];
        }
        let lower = q.to_lowercase();
        return presets
            .iter()
            .filter(|p| {
                p.name.to_lowercase().contains(&lower)
                    || p.title
                        .as_deref()
                        .is_some_and(|t| t.to_lowercase().contains(&lower))
            })
            .map(|p| preset_row(p, "", "Claude Code"))
            .collect();
    }
    let mut v: Vec<Item> = Vec::new();
    if let Some(i) = named {
        v.push(preset_row(presets[i], rest, "Presets"));
    }
    v.extend(
        presets
            .iter()
            .enumerate()
            .filter(|(i, _)| Some(*i) != named)
            .map(|(_, p)| preset_row(p, q, "Presets")),
    );
    v
}

/// The session preset `p` starts (`conf` = the effective file, the preset already checked).
/// Cloud repos become `owner/name` (`Err` names the preset otherwise).
pub fn preset_session(conf: &ClaudeToml, p: &Preset, home: &Path) -> Result<Session, String> {
    let profile = match &p.profile {
        Some(n) => conf.profile(n),
        None if conf.profiles.len() == 1 => conf.profiles.first(),
        None => None,
    };
    let repo = p.repo.clone().unwrap_or_default();
    let cloud = p.cloud();
    let (repo, dir) = if cloud {
        let r = github_repo(&repo)
            .or_else(|| is_repo_name(repo.trim()).then(|| repo.trim().to_string()))
            .ok_or_else(|| {
                format!(
                    "preset {:?}: cloud repo must be owner/name or a github.com url",
                    p.name
                )
            })?;
        (r, None)
    } else {
        let d = expand_home(repo.trim(), home).display().to_string();
        (repo, Some(d))
    };
    Ok(Session {
        profile: profile.map(|x| x.name.clone()),
        cloud,
        model: if cloud {
            None
        } else {
            p.model
                .clone()
                .or_else(|| profile.and_then(|x| conf.model_of(x)))
                .or_else(|| conf.defaults.model.clone())
        },
        repo,
        preset: Some(p.name.clone()),
        dir,
        prompt: p.prompt.clone().filter(|x| !x.trim().is_empty()),
        chrome: if cloud {
            p.chrome_profile.clone()
        } else {
            None
        },
    })
}

fn choice_step(name: &str, label: &str, choices: Vec<(String, String)>) -> PromptStep {
    PromptStep {
        name: name.into(),
        label: label.into(),
        kind: StepKind::Choice,
        placeholder: None,
        value: None,
        choices: choices
            .into_iter()
            .map(|(id, title)| Choice { id, title })
            .collect(),
        word: None,
    }
}

/// Model choices: the profile's model first, then `default` (no flag) and the aliases.
pub fn model_choices(own: Option<&str>) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = Vec::new();
    let own = own.filter(|m| !m.trim().is_empty());
    if let Some(m) = own {
        v.push((m.into(), format!("{m} (profile)")));
    }
    v.push(("default".into(), "default (Claude's own choice)".into()));
    for m in sessions::MODELS {
        if own != Some(*m) {
            v.push(((*m).into(), (*m).into()));
        }
    }
    v
}

/// Steps of the first prompt: profile (2+ profiles), local|cloud.
pub fn first_steps(conf: &ClaudeToml) -> Vec<PromptStep> {
    let mut steps = Vec::new();
    if conf.profiles.len() > 1 {
        steps.push(choice_step(
            "profile",
            "Claude profile",
            conf.profiles
                .iter()
                .map(|p| (p.name.clone(), format!("{}  {}", p.name, p.config_dir)))
                .collect(),
        ));
    }
    steps.push(choice_step(
        "where",
        "Where",
        vec![
            ("local".into(), "local: claude in a terminal".into()),
            ("cloud".into(), "cloud: claude.ai/code".into()),
        ],
    ));
    steps
}

/// Steps of the second prompt: model (local), repo (unless chosen), prompt (unless typed).
pub fn second_steps(
    model_own: Option<&str>,
    cloud: bool,
    repo: Option<&str>,
    prompt: &str,
    repos: &[String],
) -> Vec<PromptStep> {
    let mut steps = Vec::new();
    if !cloud {
        steps.push(choice_step("model", "Model", model_choices(model_own)));
    }
    if repo.is_none() {
        steps.push(choice_step(
            "repo",
            "Repository",
            repos.iter().map(|r| (r.clone(), r.clone())).collect(),
        ));
    }
    if prompt.is_empty() {
        steps.push(PromptStep {
            name: "prompt".into(),
            label: "Prompt (optional)".into(),
            kind: StepKind::Text,
            placeholder: Some("Enter = start without a prompt".into()),
            value: None,
            choices: Vec::new(),
            word: None,
        });
    }
    steps
}

fn parse_state(a: &ActionReq) -> Option<Value> {
    serde_json::from_str(a.item.as_deref()?).ok()
}

struct ClaudeCode {
    meta: ModeMeta,
    env: CcEnv,
    /// `Paths::config` (`<xdg>/magic/palette`).
    config: PathBuf,
    /// `<state>/claude-sessions.json`.
    sessions: PathBuf,
    /// The last query text (actions carry no query).
    last: String,
    which: fn(&str) -> bool,
}

impl ClaudeCode {
    fn conf(&self) -> Result<ClaudeToml, String> {
        effective(&self.config, self.env.omarchy.as_deref())
    }

    fn profile<'a>(
        conf: &'a ClaudeToml,
        name: Option<&str>,
    ) -> Result<Option<&'a Profile>, String> {
        match name {
            Some(n) => conf
                .profile(n)
                .map(Some)
                .ok_or_else(|| format!("profile {n} is not in claude.toml any more")),
            None if conf.profiles.len() == 1 => Ok(conf.profiles.first()),
            None => Ok(None),
        }
    }

    /// Run `s` with `prompt`: effects + `done`, or an error; recorded on success.
    fn launch(&self, s: &Session, prompt: &str, sink: &Sink) {
        let conf = match self.conf() {
            Ok(c) => c,
            Err(e) => return sink.error(e),
        };
        let profile = match Self::profile(&conf, s.profile.as_deref()) {
            Ok(p) => p,
            Err(e) => return sink.error(e),
        };
        let prompt = s.full_prompt(prompt);
        let prompt = prompt.as_str();
        if s.cloud {
            let url = sessions::cloud_url(&s.repo, prompt);
            let cp = s
                .chrome
                .as_deref()
                .or_else(|| profile.and_then(|p| p.chrome_profile.as_deref()));
            let bin = match profile {
                Some(p) => conf.chrome_bin_of(p),
                None => conf.defaults.chrome_bin.clone(),
            };
            let chrome =
                cp.and_then(|cp| sessions::chrome_argv(&url, cp, bin.as_deref(), &self.which));
            match chrome {
                Some(argv) => sink.effect(Effect::RunBackground {
                    argv,
                    notify: false,
                }),
                None => sink.effect(Effect::OpenUrl { url }),
            }
        } else {
            let dir = match &s.dir {
                Some(d) => Some(PathBuf::from(d)).filter(|d| d.is_dir()),
                None => repo_dirs(&self.env)
                    .into_iter()
                    .find(|(r, _)| *r == s.repo)
                    .map(|(_, d)| d)
                    .filter(|d| d.is_dir()),
            };
            let Some(dir) = dir else {
                return sink.error(match &s.dir {
                    Some(d) => format!("{d} is not a directory"),
                    None => format!("no local checkout of {} (eee history)", s.repo),
                });
            };
            let home = self.env.home.clone().unwrap_or_else(|| PathBuf::from("."));
            let cfg = profile.and_then(|p| sessions::config_env(&p.config_dir, &home));
            sink.effect(Effect::RunTerminal {
                argv: sessions::local_argv(&dir, cfg.as_deref(), s.model.as_deref(), prompt),
            });
        }
        let mut list = sessions::load(&self.sessions);
        sessions::record(&mut list, s.clone());
        if let Err(e) = sessions::save(&self.sessions, &list) {
            eprintln!("claude_code: cannot write {}: {e}", self.sessions.display());
        }
        sink.effect(Effect::Hide);
        sink.done(None);
    }

    /// Enter on `New session…` (repo None) or a repo row: the profile/where prompt.
    fn start(&self, repo: Option<String>, sink: &Sink) {
        let conf = match self.conf() {
            Ok(c) => c,
            Err(e) => return sink.error(e),
        };
        let all = repos(&self.env);
        let (typed_repo, prompt) = split_query(&all, &self.last);
        let state = json!({"repo": repo.or(typed_repo), "prompt": prompt});
        sink.prompt(
            "Claude Code session",
            "cc_where",
            Some(state.to_string()),
            first_steps(&conf),
        );
    }

    /// After profile/where: ask model/repo/prompt, or launch when nothing is left to ask.
    fn where_chosen(&self, a: &ActionReq, sink: &Sink) {
        let Some(st) = parse_state(a) else {
            return sink.error("lost the session choice; start again");
        };
        let conf = match self.conf() {
            Ok(c) => c,
            Err(e) => return sink.error(e),
        };
        let cloud = a.inputs.get("where").map(String::as_str) == Some("cloud");
        let pname = a
            .inputs
            .get("profile")
            .cloned()
            .or_else(|| (conf.profiles.len() == 1).then(|| conf.profiles[0].name.clone()));
        let model_own = pname
            .as_deref()
            .and_then(|n| conf.profile(n))
            .and_then(|p| conf.model_of(p));
        let repo = st["repo"].as_str().map(String::from);
        let prompt = st["prompt"].as_str().unwrap_or_default().to_string();
        let steps = second_steps(
            model_own.as_deref(),
            cloud,
            repo.as_deref(),
            &prompt,
            &repos(&self.env),
        );
        let next = json!({"profile": pname, "cloud": cloud, "repo": repo, "prompt": prompt});
        if steps.is_empty() {
            let go = ActionReq {
                id: a.id,
                action: "cc_go".into(),
                item: Some(next.to_string()),
                inputs: Default::default(),
            };
            return self.go(&go, sink);
        }
        sink.prompt(
            "Claude Code session",
            "cc_go",
            Some(next.to_string()),
            steps,
        );
    }

    fn go(&self, a: &ActionReq, sink: &Sink) {
        let Some(st) = parse_state(a) else {
            return sink.error("lost the session choice; start again");
        };
        let cloud = st["cloud"].as_bool().unwrap_or(false);
        let repo = a
            .inputs
            .get("repo")
            .cloned()
            .or_else(|| st["repo"].as_str().map(String::from));
        let Some(repo) = repo.filter(|r| !r.is_empty()) else {
            return sink.error("No repository chosen");
        };
        let model = a
            .inputs
            .get("model")
            .filter(|m| !cloud && m.as_str() != "default")
            .cloned();
        let prompt = match a.inputs.get("prompt") {
            Some(p) => p.trim().to_string(),
            None => st["prompt"].as_str().unwrap_or_default().to_string(),
        };
        let s = Session {
            profile: st["profile"].as_str().map(String::from),
            cloud,
            model,
            repo,
            ..Session::default()
        };
        self.launch(&s, &prompt, sink);
    }

    /// Enter on a preset row (`text` from the row id) or the answer of its text step.
    fn preset(&self, name: &str, text: Option<&str>, ask: bool, sink: &Sink) {
        let conf = match self.conf() {
            Ok(c) => c,
            Err(e) => return sink.error(e),
        };
        let Some(p) = conf.presets.iter().find(|p| p.name == name) else {
            return sink.error(format!("preset {name} is not in claude.toml any more"));
        };
        if let Some(e) = conf.preset_problem(p) {
            return sink.error(e);
        }
        let text = text.unwrap_or_default();
        if ask && p.ask_text && text.trim().is_empty() {
            let label = match p.prompt.as_deref() {
                Some(pre) if !pre.trim().is_empty() => format!("Text after {pre}"),
                _ => "Prompt".into(),
            };
            return sink.prompt(
                p.title.as_deref().unwrap_or(&p.name),
                "cc_preset",
                Some(json!({"n": name}).to_string()),
                vec![PromptStep {
                    name: "text".into(),
                    label,
                    kind: StepKind::Text,
                    placeholder: Some("Enter = start without it".into()),
                    value: None,
                    choices: Vec::new(),
                    word: None,
                }],
            );
        }
        let home = self.env.home.clone().unwrap_or_else(|| PathBuf::from("."));
        match preset_session(&conf, p, &home) {
            Ok(s) => self.launch(&s, text, sink),
            Err(e) => sink.error(e),
        }
    }
}

impl Mode for ClaudeCode {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }

    fn query(&mut self, q: &Query, sink: Sink) {
        if q.main {
            // Main search: presets only, and no file read beyond claude.toml when it has none.
            let has = load_toml(&toml_path(&self.config))
                .and_then(Result::ok)
                .is_some_and(|t| !t.presets.is_empty());
            let conf = if has { self.conf().ok() } else { None };
            let items = conf.map_or_else(Vec::new, |c| {
                preset_items(&c.presets_checked().0, &q.text, true)
            });
            return sink.items(items);
        }
        self.last = q.text.clone();
        let repos = repos(&self.env);
        let mut items = Vec::new();
        match self.conf() {
            Err(e) => items.push(Item {
                id: "claude-code:conf".into(),
                title: "claude.toml has an error".into(),
                subtitle: Some(e),
                score: Some(0.0),
                ephemeral: true,
                ..Item::default()
            }),
            Ok(c) => {
                let (ok, bad) = c.presets_checked();
                items.extend(bad.into_iter().enumerate().map(|(i, e)| Item {
                    id: format!("claude-code:problem:{i}"),
                    title: "claude.toml preset problem".into(),
                    subtitle: Some(e),
                    score: Some(0.0),
                    ephemeral: true,
                    ..Item::default()
                }));
                items.extend(preset_items(&ok, &q.text, false));
            }
        }
        if repos.is_empty() {
            let file = self
                .env
                .history_path()
                .map_or_else(String::new, |p| p.display().to_string());
            if items.is_empty() {
                return sink.empty(format!("No repositories in the eee history {file}"));
            }
            return sink.items(items);
        }
        items.extend(head_items(&sessions::load(&self.sessions), &repos, &q.text));
        items.extend(items_for(&repos, &q.text));
        sink.items(items);
    }

    fn action(&mut self, a: &ActionReq, sink: Sink) {
        match a.action.as_str() {
            "cc_where" => return self.where_chosen(a, &sink),
            "cc_go" => return self.go(a, &sink),
            "cc_preset" => {
                let n = parse_state(a).and_then(|v| v["n"].as_str().map(String::from));
                let text = a.inputs.get("text").map(String::as_str);
                return match n {
                    Some(n) => self.preset(&n, text, false, &sink),
                    None => sink.error("lost the preset; start again"),
                };
            }
            _ => {}
        }
        let item = a.item.as_deref().unwrap_or_default();
        if let Some(v) = item
            .strip_prefix(PRESET)
            .and_then(|j| serde_json::from_str::<Value>(j).ok())
        {
            return match v["n"].as_str() {
                Some(n) => self.preset(n, v["t"].as_str(), true, &sink),
                None => sink.error("unknown preset"),
            };
        }
        if let Some(key) = item.strip_prefix(RECENT) {
            let Some(s) = serde_json::from_str::<Value>(key)
                .ok()
                .as_ref()
                .and_then(Session::from_json)
            else {
                return sink.error("unknown session");
            };
            if a.action == "forget" {
                let mut list = sessions::load(&self.sessions);
                list.retain(|x| *x != s);
                return match sessions::save(&self.sessions, &list) {
                    Ok(()) => sink.done(Some("Forgotten".into())),
                    Err(e) => sink.error(format!("cannot write {}: {e}", self.sessions.display())),
                };
            }
            let all = repos(&self.env);
            let (_, prompt) = split_query(&all, &self.last);
            return self.launch(&s, prompt, &sink);
        }
        if item == NEW {
            return self.start(None, &sink);
        }
        match item.strip_prefix(ID_PREFIX) {
            Some(repo) if !repo.is_empty() => self.start(Some(repo.to_string()), &sink),
            _ => sink.error("unknown row"),
        }
    }
}

/// Registry constructor (signature frozen).
pub fn new(ctx: palette_core::modes::Ctx) -> Box<dyn palette_core::modes::Mode> {
    with_env(
        ctx.meta,
        CcEnv::from_env(),
        ctx.paths.config.clone(),
        ctx.paths.state.join(sessions::FILE),
    )
}

fn with_env(meta: ModeMeta, env: CcEnv, config: PathBuf, sessions: PathBuf) -> Box<dyn Mode> {
    Box::new(ClaudeCode {
        meta,
        env,
        config,
        sessions,
        last: String::new(),
        which: palette_core::fx::term::on_path,
    })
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
            omarchy: None,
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
        assert!(none.iter().all(|i| i.url.is_none() && !i.host_enter()));
        let it = items_for(&repos, "o/b add tests");
        assert_eq!(it[0].title, "o/b");
        assert_eq!(it[0].subtitle.as_deref(), Some("add tests"));
        let s = Session {
            profile: Some("w".into()),
            cloud: false,
            model: Some("opus".into()),
            repo: "o/a".into(),
            ..Session::default()
        };
        let head = head_items(std::slice::from_ref(&s), &repos, "o/b go");
        assert_eq!(head.len(), 2);
        assert_eq!(head[0].title, "w · local · opus · o/a");
        assert_eq!(head[0].subtitle.as_deref(), Some("go"));
        assert!(head[0].actions.iter().any(|a| a.id == "forget"));
        assert_eq!(head[1].id, NEW);
    }

    #[test]
    fn steps_follow_the_choices() {
        let one = palette_core::claude_conf::parse_toml(
            "[[profile]]\nname = \"a\"\nconfig_dir = \"~/a\"\n",
        )
        .unwrap();
        let names = |v: Vec<PromptStep>| v.into_iter().map(|s| s.name).collect::<Vec<_>>();
        assert_eq!(names(first_steps(&one)), ["where"]);
        assert_eq!(names(first_steps(&ClaudeToml::default())), ["where"]);
        let repos = ["o/r".to_string()];
        assert_eq!(
            names(second_steps(None, false, None, "", &repos)),
            ["model", "repo", "prompt"]
        );
        assert_eq!(
            names(second_steps(None, true, Some("o/r"), "p", &repos)),
            Vec::<String>::new()
        );
        assert_eq!(
            model_choices(Some("sonnet"))
                .iter()
                .map(|c| c.0.as_str())
                .collect::<Vec<_>>(),
            ["sonnet", "default", "opus", "haiku"]
        );
        assert_eq!(model_choices(None)[0].0, "default");
    }

    const TOML: &str = "[[profile]]\nname = \"work\"\nconfig_dir = \"~/.claude-work\"\nchrome_profile = \"Profile 1\"\nmodel = \"opus\"\n\n[[profile]]\nname = \"home\"\nconfig_dir = \"~/.claude\"\n";

    fn mode(env: CcEnv, toml: Option<&str>) -> ClaudeCode {
        let home = env.home.clone().unwrap();
        let config = home.join("cfg/magic/palette");
        if let Some(t) = toml {
            std::fs::create_dir_all(home.join("cfg/magic")).unwrap();
            std::fs::write(home.join("cfg/magic/claude.toml"), t).unwrap();
        }
        ClaudeCode {
            meta: ModeMeta::default(),
            env,
            config,
            sessions: home.join("state/claude-sessions.json"),
            last: String::new(),
            which: |b| b == "chromium",
        }
    }

    fn run(
        m: &mut ClaudeCode,
        action: &str,
        item: Option<String>,
        inputs: &[(&str, &str)],
    ) -> Vec<PluginMsg> {
        let (sink, rx) = Sink::pair(9, "claude_code");
        m.action(
            &ActionReq {
                id: 9,
                action: action.into(),
                item,
                inputs: inputs
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
            },
            sink,
        );
        rx.try_iter().map(|a| a.msg).collect()
    }

    fn query(m: &mut ClaudeCode, text: &str) -> Vec<Item> {
        let (sink, rx) = Sink::pair(1, "claude_code");
        m.query(
            &Query {
                id: 1,
                text: text.into(),
                ..Query::default()
            },
            sink,
        );
        match rx.try_recv().unwrap().msg {
            PluginMsg::Items { items, .. } => items,
            o => panic!("{o:?}"),
        }
    }

    fn prompt_of(msgs: &[PluginMsg]) -> (String, Option<String>, Vec<String>) {
        match msgs {
            [
                PluginMsg::Prompt {
                    action,
                    item,
                    steps,
                    ..
                },
            ] => (
                action.clone(),
                item.clone(),
                steps.iter().map(|s| s.name.clone()).collect(),
            ),
            o => panic!("{o:?}"),
        }
    }

    #[test]
    fn local_flow_records_and_relaunches() {
        let (_t, env) = fixture();
        let home = env.home.clone().unwrap();
        let mut m = mode(env, Some(TOML));
        let items = query(&mut m, "fix it");
        assert_eq!(items[0].id, NEW);
        assert_eq!(items.len(), 4);
        let (action, item, steps) = prompt_of(&run(&mut m, "default", Some(NEW.into()), &[]));
        assert_eq!(
            (action.as_str(), steps),
            ("cc_where", vec!["profile".to_string(), "where".into()])
        );
        let msgs = run(
            &mut m,
            "cc_where",
            item,
            &[("profile", "work"), ("where", "local")],
        );
        let (action, item, steps) = prompt_of(&msgs);
        // prompt typed: no prompt step; the profile's model is the first choice
        assert_eq!(
            (action.as_str(), steps),
            ("cc_go", vec!["model".to_string(), "repo".into()])
        );
        match &msgs[0] {
            PluginMsg::Prompt { steps, .. } => assert_eq!(steps[0].choices[0].id, "opus"),
            _ => unreachable!(),
        }
        let msgs = run(
            &mut m,
            "cc_go",
            item,
            &[("model", "opus"), ("repo", "org/c")],
        );
        let dir = home.join("github.com/org/c").display().to_string();
        let cfg = format!("CLAUDE_CONFIG_DIR={}", home.join(".claude-work").display());
        match &msgs[..] {
            [
                PluginMsg::Effect {
                    effect: Effect::RunTerminal { argv },
                    ..
                },
                PluginMsg::Effect {
                    effect: Effect::Hide,
                    ..
                },
                PluginMsg::Done { toast: None, .. },
            ] => assert_eq!(
                argv[4..],
                [
                    dir.as_str(),
                    "env",
                    &cfg,
                    "claude",
                    "--model",
                    "opus",
                    "fix it"
                ]
            ),
            o => panic!("{o:?}"),
        }
        // the combination comes back first, one Enter relaunches it (no prompt typed now)
        let items = query(&mut m, "");
        assert_eq!(items[0].title, "work · local · opus · org/c");
        let msgs = run(&mut m, "default", Some(items[0].id.clone()), &[]);
        match &msgs[0] {
            PluginMsg::Effect {
                effect: Effect::RunTerminal { argv },
                ..
            } => assert_eq!(argv.last().unwrap(), "opus"),
            o => panic!("{o:?}"),
        }
        // forget it
        let msgs = run(&mut m, "forget", Some(items[0].id.clone()), &[]);
        assert!(matches!(
            &msgs[..],
            [PluginMsg::Done { toast: Some(_), .. }]
        ));
        assert_eq!(query(&mut m, "")[0].id, NEW);
    }

    #[test]
    fn cloud_from_a_repo_row_opens_the_chrome_profile() {
        let (_t, env) = fixture();
        let mut m = mode(env, Some(TOML));
        query(&mut m, "add tests");
        let (_, item, _) = prompt_of(&run(
            &mut m,
            "default",
            Some(format!("{ID_PREFIX}renamed/a")),
            &[],
        ));
        // repo and prompt known, cloud has no model: launches at once
        let msgs = run(
            &mut m,
            "cc_where",
            item,
            &[("profile", "work"), ("where", "cloud")],
        );
        match &msgs[0] {
            PluginMsg::Effect {
                effect: Effect::RunBackground { argv, .. },
                ..
            } => assert_eq!(
                argv[3..],
                [
                    "chromium",
                    "--profile-directory=Profile 1",
                    "https://claude.ai/code?prompt=add+tests&repo=renamed/a&branch=main"
                ]
            ),
            o => panic!("{o:?}"),
        }
        // the profile without chrome_profile opens the default browser
        query(&mut m, "x");
        let (_, item, _) = prompt_of(&run(
            &mut m,
            "default",
            Some(format!("{ID_PREFIX}org/c")),
            &[],
        ));
        let msgs = run(
            &mut m,
            "cc_where",
            item,
            &[("profile", "home"), ("where", "cloud")],
        );
        assert!(matches!(
            &msgs[0],
            PluginMsg::Effect {
                effect: Effect::OpenUrl { .. },
                ..
            }
        ));
        let titles: Vec<String> = query(&mut m, "").iter().map(|i| i.title.clone()).collect();
        assert_eq!(
            titles[..2],
            ["home · cloud · org/c", "work · cloud · renamed/a"]
        );
    }

    #[test]
    fn no_profiles_default_dir_and_errors() {
        let (_t, env) = fixture();
        let mut m = mode(env.clone(), None);
        query(&mut m, "");
        let (_, item, steps) = prompt_of(&run(&mut m, "default", Some(NEW.into()), &[]));
        assert_eq!(steps, ["where"]);
        let (_, item, steps) = prompt_of(&run(&mut m, "cc_where", item, &[("where", "local")]));
        assert_eq!(steps, ["model", "repo", "prompt"]);
        let msgs = run(
            &mut m,
            "cc_go",
            item.clone(),
            &[("model", "default"), ("repo", "org/c"), ("prompt", "")],
        );
        match &msgs[0] {
            PluginMsg::Effect {
                effect: Effect::RunTerminal { argv },
                ..
            } => assert_eq!(argv[5..], ["claude"]),
            o => panic!("{o:?}"),
        }
        // a repo without a checkout cannot run locally
        let msgs = run(
            &mut m,
            "cc_go",
            item,
            &[("model", "default"), ("repo", "org/gone"), ("prompt", "")],
        );
        assert!(matches!(&msgs[..], [PluginMsg::Error { .. }]));
        assert!(matches!(
            &run(&mut m, "default", None, &[])[..],
            [PluginMsg::Error { .. }]
        ));
        // an invalid claude.toml shows a row and refuses to start
        let mut m = mode(env, Some("nope = ["));
        assert_eq!(query(&mut m, "")[0].title, "claude.toml has an error");
        assert!(matches!(
            &run(&mut m, "default", Some(NEW.into()), &[])[..],
            [PluginMsg::Error { .. }]
        ));
        // missing history: empty list with a message
        let mut m = with_env(
            ModeMeta::default(),
            CcEnv::default(),
            "/nonexistent/c".into(),
            "/nonexistent/s".into(),
        );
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

    const PRESETS: &str = "[[profile]]\nname = \"work\"\nconfig_dir = \"~/.claude-work\"\nchrome_profile = \"Profile 1\"\nmodel = \"sonnet\"\n\n[[profile]]\nname = \"home\"\nconfig_dir = \"~/.claude\"\n\n[[preset]]\nname = \"demo\"\ntitle = \"Demo skill\"\nprofile = \"work\"\nwhere = \"local\"\nrepo = \"~/github.com/org/c\"\nmodel = \"opus\"\nprompt = \"/my-demo-skill\"\nask_text = true\n\n[[preset]]\nname = \"web\"\nprofile = \"work\"\nwhere = \"cloud\"\nrepo = \"https://github.com/o/r.git\"\nchrome_profile = \"Profile 3\"\n\n[[preset]]\nname = \"bad\"\nprofile = \"nope\"\nwhere = \"local\"\nrepo = \"/x\"\n";

    fn query_main(m: &mut ClaudeCode, text: &str) -> Vec<Item> {
        let (sink, rx) = Sink::pair(1, "claude_code");
        m.query(
            &Query {
                id: 1,
                text: text.into(),
                main: true,
                ..Query::default()
            },
            sink,
        );
        match rx.try_recv().unwrap().msg {
            PluginMsg::Items { items, .. } => items,
            o => panic!("{o:?}"),
        }
    }

    fn argv_of(msgs: &[PluginMsg]) -> Vec<String> {
        match msgs.first() {
            Some(PluginMsg::Effect {
                effect: Effect::RunTerminal { argv } | Effect::RunBackground { argv, .. },
                ..
            }) => argv.clone(),
            o => panic!("{o:?}"),
        }
    }

    #[test]
    fn preset_rows_in_c_and_main_search() {
        let (_t, env) = fixture();
        let mut m = mode(env, Some(PRESETS));
        let items = query(&mut m, "");
        assert_eq!(items[0].title, "claude.toml preset problem");
        assert!(
            items[0]
                .subtitle
                .as_deref()
                .unwrap()
                .contains("unknown profile")
        );
        assert_eq!(items[1].title, "Demo skill");
        assert_eq!(items[2].title, "web");
        assert_eq!(items[3].id, NEW);
        // the first word names a preset: it leads and the rest is its text
        let items = query(&mut m, "web fix the login bug");
        assert_eq!(items[1].title, "web");
        assert!(
            items[1]
                .subtitle
                .as_deref()
                .unwrap()
                .ends_with("fix the login bug")
        );
        assert!(
            items[2]
                .subtitle
                .as_deref()
                .unwrap()
                .ends_with("/my-demo-skill web fix the login bug")
        );
        // main search: nothing while empty, by name (text = rest) or by title
        assert!(query_main(&mut m, "").is_empty());
        let it = query_main(&mut m, "demo fix it");
        assert_eq!(it.len(), 1);
        assert!(
            it[0]
                .subtitle
                .as_deref()
                .unwrap()
                .ends_with("/my-demo-skill fix it")
        );
        assert_eq!(query_main(&mut m, "skill")[0].title, "Demo skill");
        assert!(query_main(&mut m, "bad").is_empty());
        assert!(query_main(&mut m, "zzz").is_empty());
        // no presets: main search reads nothing more and shows nothing
        let (_t2, env2) = fixture();
        assert!(query_main(&mut mode(env2, Some(TOML)), "work").is_empty());
    }

    #[test]
    fn preset_launches_local_with_text_and_asks_without() {
        let (_t, env) = fixture();
        let home = env.home.clone().unwrap();
        let mut m = mode(env, Some(PRESETS));
        let text = r#"fix "it" $HOME `id`"#;
        let it = query(&mut m, &format!("demo {text}"));
        let msgs = run(&mut m, "default", Some(it[1].id.clone()), &[]);
        let dir = home.join("github.com/org/c").display().to_string();
        let cfg = format!("CLAUDE_CONFIG_DIR={}", home.join(".claude-work").display());
        let want_prompt = format!("/my-demo-skill {text}");
        assert_eq!(
            argv_of(&msgs)[4..],
            [
                dir.as_str(),
                "env",
                &cfg,
                "claude",
                "--model",
                "opus",
                &want_prompt
            ]
        );
        assert!(matches!(msgs.last(), Some(PluginMsg::Done { .. })));
        // recorded with the preset; relaunch from recents appends the new text
        let items = query(&mut m, "");
        let rec = items
            .iter()
            .find(|i| i.section.as_deref() == Some("Recent sessions"))
            .unwrap();
        assert_eq!(rec.title, "demo · work · local · opus · ~/github.com/org/c");
        query(&mut m, "again");
        let argv = argv_of(&run(&mut m, "default", Some(rec.id.clone()), &[]));
        assert_eq!(argv.last().unwrap(), "/my-demo-skill again");
        // nothing typed + ask_text: a text step, then launch
        let it = query(&mut m, "");
        let (action, item, steps) = prompt_of(&run(&mut m, "default", Some(it[1].id.clone()), &[]));
        assert_eq!(
            (action.as_str(), steps),
            ("cc_preset", vec!["text".to_string()])
        );
        let argv = argv_of(&run(&mut m, "cc_preset", item.clone(), &[("text", "go")]));
        assert_eq!(argv.last().unwrap(), "/my-demo-skill go");
        let argv = argv_of(&run(&mut m, "cc_preset", item, &[("text", "")]));
        assert_eq!(argv.last().unwrap(), "/my-demo-skill");
    }

    #[test]
    fn preset_cloud_uses_its_chrome_profile_and_prompt() {
        let (_t, env) = fixture();
        let mut m = mode(env, Some(PRESETS));
        let it = query_main(&mut m, "web add tests");
        let argv = argv_of(&run(&mut m, "default", Some(it[0].id.clone()), &[]));
        assert_eq!(
            argv[3..],
            [
                "chromium",
                "--profile-directory=Profile 3",
                "https://claude.ai/code?prompt=add+tests&repo=o/r&branch=main"
            ]
        );
        // a bad preset refuses with its problem
        let msgs = run(&mut m, "default", Some(preset_id("bad", "")), &[]);
        assert!(matches!(&msgs[..], [PluginMsg::Error { .. }]));
        // a cloud repo that is no github repo
        let conf =
            conf_of("[[preset]]\nname = \"x\"\nwhere = \"cloud\"\nrepo = \"gitlab.com/a/b/c\"\n");
        let p = &conf.presets[0];
        assert!(preset_session(&conf, p, Path::new("/h")).is_err());
    }

    fn conf_of(t: &str) -> ClaudeToml {
        palette_core::claude_conf::parse_toml(t).unwrap()
    }
}
