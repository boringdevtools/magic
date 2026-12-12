//! `msh.toml` (T4): serde schema, unknown-key warnings, `[env]` resolution, `path` list.
use crate::envsrc::{text_word, var_refs};
use crate::expand::word_str;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Variable space (D1: everything lives in the environment).
///
/// Special parameters live under non-identifier keys: `?` status, `#` arg count, `$` pid, `0`..`9`
/// positionals (see `set_params`). `env()` yields only real environment variables, so exec must pass
/// `env()` to children, never the raw map.
#[derive(Debug, Default, Clone)]
pub struct Vars(pub BTreeMap<String, String>);

fn is_ident(k: &str) -> bool {
    !k.is_empty()
        && !k.starts_with(|c: char| c.is_ascii_digit())
        && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

impl Vars {
    pub fn get(&self, k: &str) -> Option<&str> {
        self.0.get(k).map(String::as_str)
    }
    pub fn set(&mut self, k: &str, v: &str) {
        self.0.insert(k.to_string(), v.to_string());
    }
    /// `$0`, `$1`.., `$#`; replaces the previous positionals.
    pub fn set_params(&mut self, argv0: &str, args: &[String]) {
        self.0
            .retain(|k, _| k.is_empty() || !k.bytes().all(|b| b.is_ascii_digit()));
        self.set("0", argv0);
        for (i, a) in args.iter().enumerate() {
            self.set(&(i + 1).to_string(), a);
        }
        self.set("#", &args.len().to_string());
    }
    pub fn set_status(&mut self, status: i32) {
        self.set("?", &status.to_string());
    }
    /// Positional arguments `$1..$#`.
    pub fn args(&self) -> Vec<&str> {
        let n: usize = self.get("#").and_then(|v| v.parse().ok()).unwrap_or(0);
        (1..=n)
            .map(|i| self.get(&i.to_string()).unwrap_or(""))
            .collect()
    }
    /// Real environment variables only (valid identifiers).
    pub fn env(&self) -> impl Iterator<Item = (&String, &String)> {
        self.0.iter().filter(|(k, _)| is_ident(k))
    }
}

/// `[fn]` body: a native line, or `{ sh = "<script>" }` run by the fallback shell.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum FnDef {
    Native(String),
    Sh { sh: String },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct PromptCfg {
    pub parts: Vec<String>,
    pub symbol: String,
    pub dir_parts: usize,
    pub hide_branches: Vec<String>,
    pub duration_min_ms: u64,
    pub git_timeout_ms: u64,
    pub user: String,
    pub k8s_alias: BTreeMap<String, String>,
    pub style: BTreeMap<String, String>,
}
impl Default for PromptCfg {
    fn default() -> Self {
        PromptCfg {
            parts: ["dir", "git", "node", "k8s", "gcloud", "duration", "user"]
                .map(String::from)
                .to_vec(),
            symbol: "❯ ".into(),
            dir_parts: 4,
            hide_branches: vec!["main".into(), "master".into()],
            duration_min_ms: 2000,
            git_timeout_ms: 200,
            user: "ssh".into(),
            k8s_alias: BTreeMap::new(),
            style: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct CompleteCfg {
    pub cobra: Vec<String>,
    pub timeout_ms: u64,
}
impl Default for CompleteCfg {
    fn default() -> Self {
        CompleteCfg {
            cobra: vec![],
            timeout_ms: 500,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct HistoryCfg {
    pub size: usize,
    pub atuin: String,
}
impl Default for HistoryCfg {
    fn default() -> Self {
        HistoryCfg {
            size: 10000,
            atuin: "auto".into(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct TermCfg {
    pub title: bool,
    pub osc7: bool,
}
impl Default for TermCfg {
    fn default() -> Self {
        TermCfg {
            title: true,
            osc7: true,
        }
    }
}

/// Contents of `msh.toml`.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Config {
    pub fallback: String,
    pub path: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub alias: BTreeMap<String, String>,
    #[serde(rename = "fn")]
    pub fns: BTreeMap<String, FnDef>,
    pub prompt: PromptCfg,
    pub complete: CompleteCfg,
    pub history: HistoryCfg,
    pub term: TermCfg,
}
impl Default for Config {
    fn default() -> Self {
        Config {
            fallback: "sh".into(),
            path: vec![],
            env: BTreeMap::new(),
            alias: BTreeMap::new(),
            fns: BTreeMap::new(),
            prompt: PromptCfg::default(),
            complete: CompleteCfg::default(),
            history: HistoryCfg::default(),
            term: TermCfg::default(),
        }
    }
}

const TOP: &[&str] = &[
    "fallback", "path", "env", "alias", "fn", "prompt", "complete", "history", "term",
];
const PROMPT: &[&str] = &[
    "parts",
    "symbol",
    "dir_parts",
    "hide_branches",
    "duration_min_ms",
    "git_timeout_ms",
    "user",
    "k8s_alias",
    "style",
];
const COMPLETE: &[&str] = &["cobra", "timeout_ms"];
const HISTORY: &[&str] = &["size", "atuin"];
const TERM: &[&str] = &["title", "osc7"];

fn unknown_keys(t: &toml::Table) -> Vec<String> {
    let mut w = Vec::new();
    let mut walk = |sub: &str, known: &[&str], tbl: &toml::Table| {
        for k in tbl.keys() {
            if !known.contains(&k.as_str()) {
                let name = if sub.is_empty() {
                    k.clone()
                } else {
                    format!("{sub}.{k}")
                };
                w.push(format!("unknown key `{name}`"));
            }
        }
    };
    walk("", TOP, t);
    for (sub, known) in [
        ("prompt", PROMPT),
        ("complete", COMPLETE),
        ("history", HISTORY),
        ("term", TERM),
    ] {
        if let Some(toml::Value::Table(s)) = t.get(sub) {
            walk(sub, known, s);
        }
    }
    w
}

fn line_of(text: &str, offset: usize) -> usize {
    text[..offset.min(text.len())].matches('\n').count() + 1
}

/// Line of the first line mentioning `needle` (1 when absent).
fn line_with(text: &str, needle: &str) -> usize {
    text.lines()
        .position(|l| l.contains(needle))
        .map_or(1, |i| i + 1)
}

fn valid_name(n: &str) -> bool {
    !n.is_empty()
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.@%+-".contains(c))
}

impl Config {
    /// Parse `msh.toml` text: `(config, warnings)` or `(line, message)` (D6).
    pub fn parse(text: &str) -> Result<(Config, Vec<String>), (usize, String)> {
        let at = |e: toml::de::Error| {
            let line = e.span().map_or(1, |s| line_of(text, s.start));
            (line, e.message().to_string())
        };
        let table: toml::Table = text.parse().map_err(at)?;
        let warnings = unknown_keys(&table);
        let cfg: Config = toml::from_str(text).map_err(at)?;
        for name in cfg.alias.keys().chain(cfg.fns.keys()) {
            if !valid_name(name) {
                return Err((
                    line_with(text, name),
                    format!("invalid alias/fn name `{name}`"),
                ));
            }
        }
        Ok((cfg, warnings))
    }

    /// Read a config file; error text is `<file>:<line>: <msg>` (D6). A missing file = defaults.
    pub fn load(path: &Path) -> Result<(Config, Vec<String>), String> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok((Config::default(), vec![]));
            }
            Err(e) => return Err(format!("{}:1: {e}", path.display())),
        };
        Config::parse(&text).map_err(|(l, m)| format!("{}:{l}: {m}", path.display()))
    }
}

/// `$MSH_CONFIG`, else `$XDG_CONFIG_HOME/magic/msh.toml`, else `~/.config/magic/msh.toml`.
pub fn config_path(env: &BTreeMap<String, String>) -> PathBuf {
    if let Some(p) = env.get("MSH_CONFIG").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    let base = match env.get("XDG_CONFIG_HOME").filter(|p| !p.is_empty()) {
        Some(x) => PathBuf::from(x),
        None => PathBuf::from(env.get("HOME").cloned().unwrap_or_default()).join(".config"),
    };
    base.join("magic").join("msh.toml")
}

/// Resolve `[env]`: refs to other `[env]` keys resolve first (any order), a self reference reads the
/// inherited value, a cycle is an error naming the keys. Does not touch `PATH`.
fn resolve_env(
    cfg: &Config,
    env: &BTreeMap<String, String>,
) -> Result<Vec<(String, String)>, String> {
    let mut vars = Vars(env.clone());
    let mut done: Vec<(String, String)> = Vec::new();
    let mut state: BTreeMap<&str, bool> = BTreeMap::new(); // false = in progress, true = done

    fn visit<'a>(
        k: &'a str,
        cfg: &'a Config,
        vars: &mut Vars,
        state: &mut BTreeMap<&'a str, bool>,
        done: &mut Vec<(String, String)>,
        stack: &mut Vec<&'a str>,
    ) -> Result<(), String> {
        match state.get(k) {
            Some(true) => return Ok(()),
            Some(false) => {
                let from = stack.iter().position(|s| *s == k).unwrap_or(0);
                let mut cyc: Vec<&str> = stack[from..].to_vec();
                cyc.push(k);
                return Err(format!("[env] cycle: {}", cyc.join(" -> ")));
            }
            None => {}
        }
        state.insert(k, false);
        stack.push(k);
        let word = text_word(&cfg.env[k]).map_err(|e| format!("[env] {k}: {e}"))?;
        let mut refs = Vec::new();
        var_refs(&word, &mut refs);
        for r in refs {
            if r != k
                && let Some((name, _)) = cfg.env.get_key_value(&r)
            {
                visit(name, cfg, vars, state, done, stack)?;
            }
        }
        let val = word_str(&word, vars).map_err(|e| format!("[env] {k}: {}", e.0))?;
        vars.set(k, &val);
        done.push((k.to_string(), val));
        stack.pop();
        state.insert(k, true);
        Ok(())
    }

    for k in cfg.env.keys() {
        visit(k, cfg, &mut vars, &mut state, &mut done, &mut Vec::new())?;
    }
    Ok(done)
}

/// Existing, deduplicated `path` entries (`~`, `$VAR` expanded against `vars`).
pub fn path_list(cfg: &Config, vars: &Vars) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in &cfg.path {
        let Ok(w) = text_word(raw) else { continue };
        let Ok(p) = word_str(&w, vars) else { continue };
        if Path::new(&p).is_dir() && !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

/// Variables msh sets at startup from config: `[env]` first, then `PATH` = `path` entries in front of
/// the inherited `PATH` (entries already in it move to the front, once).
pub fn apply_env(
    cfg: &Config,
    env: &BTreeMap<String, String>,
) -> Result<Vec<(String, String)>, String> {
    let mut out = resolve_env(cfg, env)?;
    let mut vars = Vars(env.clone());
    for (k, v) in &out {
        vars.set(k, v);
    }
    let front = path_list(cfg, &vars);
    if !front.is_empty() {
        let old = vars.get("PATH").unwrap_or("").to_string();
        let mut parts = front.clone();
        parts.extend(
            old.split(':')
                .filter(|p| !p.is_empty() && !front.iter().any(|f| f == p))
                .map(String::from),
        );
        out.retain(|(k, _)| k != "PATH");
        out.push(("PATH".into(), parts.join(":")));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn env(kv: &[(&str, &str)]) -> BTreeMap<String, String> {
        kv.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }
    fn cfg(t: &str) -> Config {
        Config::parse(t).unwrap().0
    }
    fn get<'a>(v: &'a [(String, String)], k: &str) -> Option<&'a str> {
        v.iter().find(|(a, _)| a == k).map(|(_, b)| b.as_str())
    }

    #[test]
    fn example_parses_without_warnings() {
        let t = include_str!("../msh.example.toml");
        let (c, w) = Config::parse(t).unwrap();
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(c.fallback, "bash");
        assert_eq!(c.alias["gst"], "git status");
        assert!(matches!(c.fns["tp"], FnDef::Sh { .. }));
        assert!(matches!(c.fns["mkcd"], FnDef::Native(_)));
        assert_eq!(c.prompt.k8s_alias["kind-dev"], "dev");
        assert_eq!(c.complete.cobra.len(), 4);
        assert_eq!(c.history.atuin, "auto");
        apply_env(
            &c,
            &env(&[("HOME", "/nonexistent-h"), ("PATH", "/usr/bin")]),
        )
        .unwrap();
    }

    #[test]
    fn path_dedup_missing_and_old_path() {
        let d = tempfile::tempdir().unwrap();
        let h = d.path().to_str().unwrap();
        fs::create_dir_all(d.path().join(".local/bin")).unwrap();
        let c = cfg("path = [\"~/.local/bin\", \"~/missing\", \"$HOME/.local/bin\"]");
        let out = apply_env(&c, &env(&[("HOME", h), ("PATH", "/usr/bin")])).unwrap();
        assert_eq!(
            get(&out, "PATH"),
            Some(format!("{h}/.local/bin:/usr/bin").as_str())
        );
        // already present in the old PATH: once, at the front
        let old = format!("/usr/bin:{h}/.local/bin");
        let out = apply_env(&c, &env(&[("HOME", h), ("PATH", &old)])).unwrap();
        assert_eq!(
            get(&out, "PATH"),
            Some(format!("{h}/.local/bin:/usr/bin").as_str())
        );
        // nothing existing: PATH untouched
        let out = apply_env(&cfg("path = [\"~/missing\"]"), &env(&[("HOME", h)])).unwrap();
        assert_eq!(get(&out, "PATH"), None);
    }

    #[test]
    fn env_order_cycle_default() {
        let c = cfg(
            "[env]\nB = \"$A-x\"\nA = \"1\"\nC = \"${UNSET:-d}\"\nD = \"~/g\"\nPATHX = \"$PATHX:z\"",
        );
        let out = apply_env(&c, &env(&[("HOME", "/h"), ("PATHX", "q")])).unwrap();
        assert_eq!(get(&out, "B"), Some("1-x"));
        assert_eq!(get(&out, "C"), Some("d"));
        assert_eq!(get(&out, "D"), Some("/h/g"));
        assert_eq!(get(&out, "PATHX"), Some("q:z"));
        let c = cfg("[env]\nA = \"$B\"\nB = \"$A\"");
        let e = apply_env(&c, &env(&[])).unwrap_err();
        assert!(
            e.contains('A') && e.contains('B') && e.contains("cycle"),
            "{e}"
        );
    }

    #[test]
    fn unknown_key_warns_once() {
        let (_, w) = Config::parse("prmpt = 1\n[prompt]\nsymbol = \"> \"").unwrap();
        assert_eq!(w, ["unknown key `prmpt`"]);
        let (_, w) = Config::parse("[prompt]\nsymbl = 1").unwrap();
        assert_eq!(w, ["unknown key `prompt.symbl`"]);
    }

    #[test]
    fn bad_toml_has_line() {
        let (l, _) = Config::parse("fallback = \"sh\"\n\n[env\nA = 1").unwrap_err();
        assert_eq!(l, 3);
        let (l, _) = Config::parse("fallback = \"sh\"\npath = 3").unwrap_err();
        assert_eq!(l, 2);
    }

    #[test]
    fn fn_forms_and_alias_name() {
        let c = cfg("[fn]\nx = { sh = \"echo hi\" }\ny = \"echo yo\"");
        assert_eq!(
            c.fns["x"],
            FnDef::Sh {
                sh: "echo hi".into()
            }
        );
        assert_eq!(c.fns["y"], FnDef::Native("echo yo".into()));
        let (l, m) = Config::parse("[alias]\nok = \"x\"\n\"a b\" = \"x\"").unwrap_err();
        assert_eq!(l, 3);
        assert!(m.contains("a b"));
        assert!(Config::parse("[alias]\n\"..\" = \"cd ..\"").is_ok());
    }

    #[test]
    fn load_formats_and_missing() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("m.toml");
        assert!(Config::load(&p).unwrap().0.alias.is_empty());
        fs::write(&p, "a = [").unwrap();
        let e = Config::load(&p).unwrap_err();
        assert!(e.starts_with(&format!("{}:1:", p.display())), "{e}");
    }

    #[test]
    fn config_path_order() {
        assert_eq!(
            config_path(&env(&[("MSH_CONFIG", "/x/m.toml")])),
            PathBuf::from("/x/m.toml")
        );
        assert_eq!(
            config_path(&env(&[("XDG_CONFIG_HOME", "/c"), ("HOME", "/h")])),
            PathBuf::from("/c/magic/msh.toml")
        );
        assert_eq!(
            config_path(&env(&[("HOME", "/h")])),
            PathBuf::from("/h/.config/magic/msh.toml")
        );
    }

    #[test]
    fn vars_params() {
        let mut v = Vars::default();
        v.set("A", "1");
        v.set_params("n", &["x".into(), "y".into()]);
        v.set_status(2);
        assert_eq!(v.args(), ["x", "y"]);
        v.set_params("n", &[]);
        assert!(v.args().is_empty() && v.get("1").is_none());
        assert_eq!(v.env().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["A"]);
    }
}
