//! `$XDG_CONFIG_HOME/magic/search.toml`: every key optional; an unknown key or a bad value is one
//! problem line and the default is used for it.

use super::engines::Engine;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub engines: Vec<Engine>,
    /// GitHub, Stack Exchange, Hacker News or arXiv when the question is for them.
    pub extra: bool,
    /// Results per engine.
    pub results: u32,
    /// Pages to read per search.
    pub pages: u32,
    /// Name in `claude.toml`; empty = like the cospace profile in use, else the usual one.
    pub profile: String,
    /// Claude's model for the answer; empty = the one Claude Code uses.
    pub model: String,
    /// The model that only passes on what Claude's web search finds.
    pub search_model: String,
    /// The `ee` file with the keys of the engines.
    pub keys: String,
    pub keep_days: u32,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            engines: vec![Engine::Claude, Engine::Exa, Engine::Firecrawl],
            extra: true,
            results: 10,
            pages: 12,
            profile: String::new(),
            model: String::new(),
            search_model: "haiku".into(),
            keys: "search".into(),
            keep_days: 30,
        }
    }
}

/// Parse `text`; returns the config and one line per problem (`search.toml: <key>: …`).
pub fn parse(text: &str) -> (Config, Vec<String>) {
    let mut c = Config::default();
    let mut bad = Vec::new();
    let table: toml::Table = match text.parse() {
        Ok(t) => t,
        Err(e) => {
            let first = e.to_string().lines().next().unwrap_or("").to_string();
            return (c, vec![format!("search.toml: {first}")]);
        }
    };
    let word = |s: &str| !s.starts_with('-') && !s.contains(char::is_whitespace);
    for (k, v) in &table {
        let mut problem =
            |what: &str| bad.push(format!("search.toml: {k}: {what}, using the default"));
        let text = v.as_str().map(str::trim).filter(|s| word(s));
        let number = |least, most| {
            v.as_integer()
                .filter(|n| (least..=most).contains(n))
                .map(|n| n as u32)
        };
        match k.as_str() {
            "engines" => {
                let all: Option<Vec<Engine>> = v
                    .as_array()
                    .and_then(|a| a.iter().map(|x| Engine::parse(x.as_str()?)).collect());
                match all.filter(|a| !a.is_empty()) {
                    Some(mut a) => {
                        let mut seen = Vec::new();
                        a.retain(|e| {
                            !seen.contains(e) && {
                                seen.push(*e);
                                true
                            }
                        });
                        c.engines = a;
                    }
                    None => problem(&format!("expected some of {}", Engine::names())),
                }
            }
            "extra" => match v.as_bool() {
                Some(b) => c.extra = b,
                None => problem("expected true or false"),
            },
            "results" => match number(1, 20) {
                Some(n) => c.results = n,
                None => problem("expected a number 1-20"),
            },
            "pages" => match number(1, 30) {
                Some(n) => c.pages = n,
                None => problem("expected a number 1-30"),
            },
            "keep_days" => match number(1, 3650) {
                Some(n) => c.keep_days = n,
                None => problem("expected a number 1-3650"),
            },
            "profile" | "model" => match text {
                Some(s) if k == "profile" => c.profile = s.into(),
                Some(s) => c.model = s.into(),
                None => problem("expected one word"),
            },
            "search_model" | "keys" => match text.filter(|s| !s.is_empty()) {
                Some(s) if k == "keys" => c.keys = s.into(),
                Some(s) => c.search_model = s.into(),
                None => problem("expected one word"),
            },
            _ => bad.push(format!("search.toml: unknown key {k:?}")),
        }
    }
    (c, bad)
}

pub fn path(xdg: Option<&str>, home: &Path) -> PathBuf {
    match xdg {
        Some(x) if !x.is_empty() => PathBuf::from(x),
        _ => home.join(".config"),
    }
    .join("magic/search.toml")
}

/// Problems go to stderr.
pub fn load(p: &Path) -> Config {
    let text = std::fs::read_to_string(p).unwrap_or_default();
    let (c, bad) = parse(&text);
    for line in bad {
        eprintln!("{line}");
    }
    c
}

pub const TEMPLATE: &str = r#"# magic search

# Asked at the same time: claude, exa, firecrawl, tavily, github, stackexchange, hackernews, arxiv
engines = ["claude", "exa", "firecrawl"]
# Also ask GitHub, Stack Exchange and Hacker News about programming, and arXiv about research
extra = true

# Results per engine, and pages to read for the answer
results = 10
pages = 12

# Claude for the answer: a profile of claude.toml (empty = the one named like the cospace profile in use, else the
# usual one) and a model (empty = what Claude Code uses)
profile = ""
model = ""
# Only passes on what Claude's own web search finds
search_model = "haiku"

# The ee file with EXA_API_KEY, FIRECRAWL_API_KEY and TAVILY_API_KEY
keys = "search"

# Page texts are only in the cache of this computer, for so many days
keep_days = 30
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_template_is_the_default() {
        assert_eq!(parse(TEMPLATE), (Config::default(), vec![]));
        assert_eq!(parse(""), (Config::default(), vec![]));
    }

    #[test]
    fn a_bad_value_is_one_line() {
        let (c, bad) = parse(
            "engines = [\"exa\", \"exa\"]\nresults = 99\nmodel = \"a b\"\nprofile = \"work\"\nx = 1",
        );
        assert_eq!(c.engines, [Engine::Exa]);
        assert_eq!((c.results, c.profile.as_str()), (10, "work"));
        assert_eq!(bad.len(), 3, "{bad:?}");
        assert!(parse("engines = [\"google\"]").1[0].contains("firecrawl"));
        assert!(parse("engines = []").1.len() == 1);
    }
}
