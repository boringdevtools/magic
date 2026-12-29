//! What the engines found for one search: one entry per page, best first. Only in the cache.

use serde::{Deserialize, Serialize};
use std::path::Path;

/// One result of one engine, best first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hit {
    pub title: String,
    pub url: String,
    /// What the engine says the page holds.
    pub text: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    #[default]
    Searching,
    Reading,
    Ready,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Run {
    pub engine: String,
    pub words: String,
    /// `None` while it is on its way.
    pub count: Option<usize>,
    pub problem: Option<String>,
    pub ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Found {
    /// Its number, also of its file; never given twice.
    pub id: u32,
    pub title: String,
    pub url: String,
    pub text: String,
    pub by: Vec<String>,
    pub score: f64,
    /// Letters of its text; `None` = not read.
    pub chars: Option<usize>,
    pub problem: Option<String>,
    /// The user does not want it.
    pub dropped: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Results {
    pub question: String,
    pub stage: Stage,
    pub runs: Vec<Run>,
    pub found: Vec<Found>,
}

/// Of two addresses of the same page the same: no `www.`, no fragment, no tracking.
pub fn key(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let rest = rest.split('#').next().unwrap_or_default();
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (host, path) = path.split_once('/').unwrap_or((path, ""));
    let host = host.to_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    let tracking = |p: &str| {
        let name = p.split('=').next().unwrap_or_default();
        name.starts_with("utm_")
            || ["gclid", "fbclid", "msclkid", "mc_cid", "mc_eid", "igshid"].contains(&name)
    };
    let query: Vec<&str> = query
        .split('&')
        .filter(|p| !p.is_empty() && !tracking(p))
        .collect();
    let mut out = format!("{host}/{}", path.trim_end_matches('/'));
    if !query.is_empty() {
        out.push('?');
        out.push_str(&query.join("&"));
    }
    out
}

pub fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    host.strip_prefix("www.").unwrap_or(host)
}

impl Results {
    /// Takes in what one engine found. A page that several engines have high up goes first:
    /// reciprocal rank fusion, which needs no scores that can be compared.
    pub fn merge(&mut self, engine: &str, hits: &[Hit]) {
        for (rank, hit) in hits.iter().enumerate() {
            let score = 1.0 / (60.0 + rank as f64 + 1.0);
            let same = key(&hit.url);
            let text = super::note::line(&hit.text);
            let text: String = text.chars().take(4000).collect();
            if let Some(f) = self.found.iter_mut().find(|f| key(&f.url) == same) {
                f.score += score;
                if !f.by.iter().any(|b| b == engine) {
                    f.by.push(engine.to_owned());
                }
                if !f.text.contains(&text) {
                    f.text = format!("{}\n{text}", f.text).trim().to_owned();
                }
                if f.title.is_empty() {
                    f.title = super::note::line(&hit.title);
                }
                continue;
            }
            let id = self.found.iter().map(|f| f.id).max().unwrap_or(0) + 1;
            self.found.push(Found {
                id,
                title: super::note::line(&hit.title),
                url: hit.url.clone(),
                text,
                by: vec![engine.to_owned()],
                score,
                ..Found::default()
            });
        }
        self.found
            .sort_by(|a, b| b.score.total_cmp(&a.score).then(a.id.cmp(&b.id)));
    }

    pub fn find(&self, url: &str) -> Option<&Found> {
        let same = key(url);
        self.found.iter().find(|f| key(&f.url) == same)
    }

    pub fn find_mut(&mut self, url: &str) -> Option<&mut Found> {
        let same = key(url);
        self.found.iter_mut().find(|f| key(&f.url) == same)
    }

    /// The best ones that nobody tried to read yet, so that `most` are read in all.
    pub fn to_read(&self, most: usize) -> Vec<Found> {
        self.found
            .iter()
            .filter(|f| !f.dropped)
            .take(most)
            .filter(|f| f.chars.is_none() && f.problem.is_none())
            .cloned()
            .collect()
    }

    /// `exa 10, firecrawl 9, claude: not signed in`, of the words asked last.
    pub fn runs_line(&self) -> String {
        let Some(last) = self.runs.last() else {
            return String::new();
        };
        let all: Vec<String> = self
            .runs
            .iter()
            .filter(|r| r.words == last.words)
            .map(|r| match (&r.problem, r.count) {
                (Some(p), _) => format!("{}: {p}", r.engine),
                (_, Some(n)) => format!("{} {n}", r.engine),
                _ => format!("{} …", r.engine),
            })
            .collect();
        all.join(", ")
    }

    /// For Claude: what there is, and in which file.
    pub fn list(&self, dir: &Path) -> String {
        let mut out = format!("# Pages found for: {}\n\n", self.question);
        for f in self.found.iter().filter(|f| !f.dropped) {
            out.push_str(&format!(
                "- {} [{}]({}) · {}\n",
                f.id,
                f.title,
                f.url,
                f.by.join(", ")
            ));
            match f.chars {
                Some(n) => out.push_str(&format!(
                    "  read: {} ({n} characters)\n",
                    dir.join(page_file(f.id)).display()
                )),
                None => {
                    if let Some(p) = &f.problem {
                        out.push_str(&format!("  not read: {p}\n"));
                    }
                    let text: String = f.text.chars().take(600).collect();
                    if !text.is_empty() {
                        out.push_str(&format!(
                            "  the engine says: {}\n",
                            super::note::line(&text)
                        ));
                    }
                }
            }
        }
        out
    }
}

pub fn page_file(id: u32) -> String {
    format!("pages/{id:02}.txt")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(url: &str, text: &str) -> Hit {
        Hit {
            title: format!("T {url}"),
            url: url.into(),
            text: text.into(),
        }
    }

    #[test]
    fn the_same_page() {
        assert_eq!(
            key("https://www.A.com/x/?utm_source=b&q=1#top"),
            key("http://a.com/x?q=1")
        );
        assert_ne!(key("https://a.com/x?q=1"), key("https://a.com/x?q=2"));
        assert_ne!(key("https://a.com/X"), key("https://a.com/x"));
        assert_eq!(host("https://www.a.com/x"), "a.com");
    }

    #[test]
    fn found_by_two_goes_first() {
        let mut r = Results::default();
        r.merge(
            "exa",
            &[hit("https://a.com", "a"), hit("https://b.com", "b")],
        );
        r.merge(
            "claude",
            &[hit("https://c.com", ""), hit("https://www.b.com/", "bb")],
        );
        let order: Vec<&str> = r.found.iter().map(|f| f.url.as_str()).collect();
        assert_eq!(order, ["https://b.com", "https://a.com", "https://c.com"]);
        assert_eq!(r.found[0].by, ["exa", "claude"]);
        assert_eq!(r.found[0].text, "b\nbb");
        let mut ids: Vec<u32> = r.found.iter().map(|f| f.id).collect();
        ids.sort();
        assert_eq!(ids, [1, 2, 3]);
        r.find_mut("https://b.com").unwrap().chars = Some(5);
        r.find_mut("https://a.com").unwrap().dropped = true;
        assert_eq!(r.to_read(2).len(), 1);
        let list = r.list(Path::new("/c"));
        assert!(
            list.contains("read: /c/pages/02.txt (5 characters)"),
            "{list}"
        );
        assert!(!list.contains("a.com"));
    }

    #[test]
    fn what_the_engines_say() {
        let run = |engine: &str, words: &str, count, problem: Option<&str>| Run {
            engine: engine.into(),
            words: words.into(),
            count,
            problem: problem.map(Into::into),
            ms: 1,
        };
        let r = Results {
            runs: vec![
                run("exa", "old", Some(1), None),
                run("exa", "new", Some(3), None),
                run("claude", "new", None, None),
                run("tavily", "new", None, Some("limit")),
            ],
            ..Results::default()
        };
        assert_eq!(r.runs_line(), "exa 3, claude …, tavily: limit");
    }
}
