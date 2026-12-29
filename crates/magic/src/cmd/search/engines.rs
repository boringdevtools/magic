//! The search engines. Each one gives titles, addresses and what it says of the page. Exa,
//! Firecrawl and Tavily also answer without an account, through their MCP servers, up to a limit.

use super::html::{self, entities};
use super::net;
use super::results::Hit;
use serde_json::{Value as Json, json};
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::time::Duration;
use zeroize::Zeroizing;

const LIMIT: Duration = Duration::from_secs(15);
/// Claude thinks first.
const CLAUDE: Duration = Duration::from_secs(45);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    Claude,
    Exa,
    Firecrawl,
    Tavily,
    Github,
    StackExchange,
    HackerNews,
    Arxiv,
}

use Engine::*;

pub const ALL: [Engine; 8] = [
    Claude,
    Exa,
    Firecrawl,
    Tavily,
    Github,
    StackExchange,
    HackerNews,
    Arxiv,
];

impl Engine {
    pub fn name(self) -> &'static str {
        match self {
            Claude => "claude",
            Exa => "exa",
            Firecrawl => "firecrawl",
            Tavily => "tavily",
            Github => "github",
            StackExchange => "stackexchange",
            HackerNews => "hackernews",
            Arxiv => "arxiv",
        }
    }

    pub fn parse(name: &str) -> Option<Engine> {
        ALL.into_iter().find(|e| e.name() == name)
    }

    pub fn names() -> String {
        ALL.map(Engine::name).join(", ")
    }

    /// The variable with its key.
    pub fn key(self) -> Option<&'static str> {
        match self {
            Exa => Some("EXA_API_KEY"),
            Firecrawl => Some("FIRECRAWL_API_KEY"),
            Tavily => Some("TAVILY_API_KEY"),
            _ => None,
        }
    }

    fn address(self) -> &'static str {
        match self {
            Claude => "",
            Exa => "https://api.exa.ai",
            Firecrawl => "https://api.firecrawl.dev",
            Tavily => "https://api.tavily.com",
            Github => "https://api.github.com",
            StackExchange => "https://api.stackexchange.com",
            HackerNews => "https://hn.algolia.com",
            Arxiv => "https://export.arxiv.org",
        }
    }

    fn mcp(self) -> &'static str {
        match self {
            Exa => "https://mcp.exa.ai",
            Firecrawl => "https://mcp.firecrawl.dev/v2",
            _ => "https://mcp.tavily.com",
        }
    }
}

/// The keys there are. They are wiped from memory at the end.
#[derive(Default)]
pub struct Keys(Vec<(String, Zeroizing<String>)>);

impl Keys {
    /// `NAME=value` lines, as in an env file.
    pub fn read(text: &str) -> Keys {
        let mut all = Vec::new();
        for l in text.lines() {
            let l = l.trim();
            let l = l.strip_prefix("export ").unwrap_or(l);
            let Some((name, value)) = l.split_once('=') else {
                continue;
            };
            let value = value.trim().trim_matches(['"', '\'']);
            if !value.is_empty() && ALL.iter().any(|e| e.key() == Some(name.trim())) {
                all.push((name.trim().to_owned(), Zeroizing::new(value.to_owned())));
            }
        }
        Keys(all)
    }

    /// The environment goes first.
    pub fn get(&self, e: Engine) -> Option<Zeroizing<String>> {
        let name = e.key()?;
        let set = std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        set.map(Zeroizing::new).or_else(|| {
            let known = self.0.iter().find(|(n, _)| n == name);
            known.map(|(_, v)| v.clone())
        })
    }
}

/// Everything but the words to look for.
pub struct Setup<'a> {
    pub keys: &'a Keys,
    pub results: u32,
    /// How to start Claude: program, and the variables of its profile.
    pub claude: &'a dyn Fn() -> Result<Command, String>,
    pub model: &'a str,
}

/// Which engines to ask: those of the config, and the free ones that know the field.
pub fn choose(config: &[Engine], extra: bool, question: &str) -> Vec<Engine> {
    const CODE: &[&str] = &[
        "api",
        "bash",
        "bug",
        "c++",
        "cargo",
        "cli",
        "code",
        "compile",
        "compiler",
        "crate",
        "css",
        "database",
        "docker",
        "error",
        "exception",
        "fedora",
        "framework",
        "function",
        "git",
        "github",
        "golang",
        "hyprland",
        "java",
        "javascript",
        "kernel",
        "kubernetes",
        "library",
        "linux",
        "mcp",
        "node",
        "npm",
        "nvim",
        "open-source",
        "pipewire",
        "postgres",
        "programming",
        "python",
        "react",
        "regex",
        "repo",
        "rust",
        "sdk",
        "sql",
        "sqlite",
        "ssh",
        "svelte",
        "systemd",
        "typescript",
        "wayland",
        "webassembly",
        "zsh",
    ];
    const RESEARCH: &[&str] = &[
        "arxiv",
        "paper",
        "papers",
        "study",
        "studies",
        "theorem",
        "benchmark",
        "transformer",
        "transformers",
        "neural",
        "llm",
        "llms",
        "quantum",
        "physics",
    ];
    let mut all = config.to_vec();
    if extra {
        let small = question.to_lowercase();
        let words: Vec<&str> = small
            .split(|c: char| !(c.is_alphanumeric() || "+-#".contains(c)))
            .collect();
        let about = |list: &[&str]| words.iter().any(|w| list.contains(w));
        if about(CODE) {
            all.extend([Github, StackExchange, HackerNews]);
        }
        if about(RESEARCH) {
            all.push(Arxiv);
        }
    }
    let mut out: Vec<Engine> = Vec::new();
    for e in all {
        if !out.contains(&e) {
            out.push(e);
        }
    }
    out
}

pub fn url_encode(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(b as char);
            }
            b => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The few words that matter, for engines that want every word on the page.
fn few(words: &str) -> String {
    let slug = super::note::slug(words);
    slug.split('-').take(4).collect::<Vec<_>>().join(" ")
}

pub fn search(e: Engine, words: &str, s: &Setup<'_>) -> Result<Vec<Hit>, String> {
    // The tests answer instead of all of them.
    let stand_in = std::env::var("MAGIC_SEARCH_API").ok();
    let base = match &stand_in {
        Some(b) => format!("{b}/{}", e.name()),
        None => e.address().to_owned(),
    };
    let mcp = match &stand_in {
        Some(b) => format!("{b}/{}/mcp", e.name()),
        None => format!("{}/mcp", e.mcp()),
    };
    let n = s.results;
    let key = s.keys.get(e);
    let json = |text: String| {
        serde_json::from_str::<Json>(&text).map_err(|_| "answered with something else".to_owned())
    };
    let post = |path: &str, header: (&str, &str), body: Json| {
        let r = net::post(&format!("{base}{path}"), &[header], &body, LIMIT)?;
        match r.status {
            200..=299 => json(r.body),
            c => Err(net::refused(c)),
        }
    };
    let bearer = key
        .as_ref()
        .map(|k| Zeroizing::new(format!("Bearer {}", k.as_str())));
    let bearer = |_: ()| {
        (
            "authorization",
            bearer.as_deref().map_or("", |b| b.as_str()),
        )
    };
    let get = |path: String| net::get(&format!("{base}{path}"), LIMIT);
    let mut hits = match e {
        Claude => claude(words, s)?,
        Exa => match &key {
            Some(k) => {
                let body =
                    json!({"query": words, "numResults": n, "contents": {"highlights": true}});
                exa_json(&post("/search", ("x-api-key", k.as_str()), body)?)
            }
            None => {
                let args = json!({"query": words, "numResults": n});
                let text = net::tool(&mcp, &[], "web_search_exa", args, LIMIT)?;
                or_said(exa_text(&text), &text)?
            }
        },
        Firecrawl => {
            let query: String = words.chars().take(500).collect();
            let body = json!({"query": query, "limit": n});
            match &key {
                Some(_) => firecrawl(&post("/v2/search", bearer(()), body)?),
                None => {
                    let text = net::tool(&mcp, &[], "firecrawl_search", body, LIMIT)?;
                    let v = serde_json::from_str(&text).unwrap_or(Json::Null);
                    or_said(firecrawl(&v), &text)?
                }
            }
        }
        Tavily => {
            let body = json!({"query": words, "max_results": n});
            match &key {
                Some(_) => tavily(&post("/search", bearer(()), body)?),
                None => {
                    let free = [("x-tavily-access-mode", "keyless")];
                    let text = net::tool(&mcp, &free, "tavily_search", body, LIMIT)?;
                    let v = serde_json::from_str(&text).unwrap_or(Json::Null);
                    or_said(tavily(&v), &text)?
                }
            }
        }
        Github => {
            let q = url_encode(&few(words));
            let path = format!("/search/repositories?q={q}&per_page={n}");
            github(&json(get(path)?)?)
        }
        StackExchange => {
            let q = url_encode(&few(words));
            let path = format!(
                "/2.3/search/advanced?order=desc&sort=relevance&site=stackoverflow&filter=withbody&pagesize={n}&q={q}"
            );
            stack(&json(get(path)?)?)
        }
        HackerNews => {
            let q = url_encode(&few(words));
            let path = format!("/api/v1/search?tags=story&hitsPerPage={n}&query={q}");
            hacker_news(&json(get(path)?)?)
        }
        Arxiv => {
            let q = url_encode(&format!("all:{}", few(words).replace(' ', " AND all:")));
            let path = format!("/api/query?max_results={n}&sortBy=relevance&search_query={q}");
            arxiv(&get(path)?)
        }
    };
    hits.retain(|h| h.url.starts_with("https://") || h.url.starts_with("http://"));
    hits.truncate(n as usize * 2);
    Ok(hits)
}

/// Nothing found and a text that is no result says why, such as a limit.
fn or_said(hits: Vec<Hit>, text: &str) -> Result<Vec<Hit>, String> {
    let small = text.to_lowercase();
    let none = small.contains("no search results") || small.contains("\"web\":[]");
    let quiet = small.contains("\"results\":[]") || small.contains("\"data\":{}");
    if hits.is_empty() && !text.trim().is_empty() && !none && !quiet {
        return Err(net::short(text));
    }
    Ok(hits)
}

fn hits(v: &Json, title: &str, url: &str, text: impl Fn(&Json) -> String) -> Vec<Hit> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            Some(Hit {
                title: r[title].as_str().unwrap_or_default().to_owned(),
                url: r[url].as_str()?.to_owned(),
                text: text(r),
            })
        })
        .collect()
}

fn text(v: &Json) -> String {
    v.as_str().unwrap_or_default().to_owned()
}

fn exa_json(v: &Json) -> Vec<Hit> {
    hits(&v["results"], "title", "url", |r| {
        let all = r["highlights"].as_array().into_iter().flatten();
        all.filter_map(Json::as_str).collect::<Vec<_>>().join(" … ")
    })
}

/// `Title: …`, `URL: …`, a few more, then `Highlights:` and its lines.
fn exa_text(text: &str) -> Vec<Hit> {
    let mut all: Vec<Hit> = Vec::new();
    let mut within = false;
    for l in text.lines() {
        if let Some(t) = l.strip_prefix("Title: ") {
            all.push(Hit {
                title: t.trim().to_owned(),
                ..Hit::default()
            });
            within = false;
        } else if let Some(h) = all.last_mut() {
            if let (Some(u), true) = (l.strip_prefix("URL: "), h.url.is_empty()) {
                h.url = u.trim().to_owned();
            } else if let Some(t) = l.strip_prefix("Highlights:").or(l.strip_prefix("Text:")) {
                within = true;
                h.text.push_str(t);
            } else if within && l.trim() != "---" {
                h.text.push('\n');
                h.text.push_str(l);
            }
        }
    }
    all.retain(|h| !h.url.is_empty());
    all
}

fn firecrawl(v: &Json) -> Vec<Hit> {
    let list = if v["data"].is_array() {
        &v["data"]
    } else {
        &v["data"]["web"]
    };
    hits(list, "title", "url", |r| text(&r["description"]))
}

fn tavily(v: &Json) -> Vec<Hit> {
    hits(&v["results"], "title", "url", |r| text(&r["content"]))
}

fn github(v: &Json) -> Vec<Hit> {
    hits(&v["items"], "full_name", "html_url", |r| {
        let stars = r["stargazers_count"].as_u64().unwrap_or(0);
        format!("{} ({stars} stars)", text(&r["description"]))
    })
}

fn stack(v: &Json) -> Vec<Hit> {
    let mut all = hits(&v["items"], "title", "link", |r| {
        html::page(&text(&r["body"])).1
    });
    for h in &mut all {
        h.title = entities(&h.title);
    }
    all
}

fn hacker_news(v: &Json) -> Vec<Hit> {
    let list = v["hits"].as_array().into_iter().flatten();
    list.filter_map(|r| {
        let talk = format!(
            "https://news.ycombinator.com/item?id={}",
            r["objectID"].as_str()?
        );
        let points = r["points"].as_u64().unwrap_or(0);
        let own = r["url"].as_str().filter(|u| !u.is_empty());
        Some(Hit {
            title: text(&r["title"]),
            url: own.unwrap_or(&talk).to_owned(),
            text: format!("{points} points on Hacker News, discussion: {talk}"),
        })
    })
    .collect()
}

fn arxiv(xml: &str) -> Vec<Hit> {
    let inner = |e: &str, tag: &str| {
        let at = e.find(&format!("<{tag}>"))? + tag.len() + 2;
        let end = e[at..].find(&format!("</{tag}>"))?;
        Some(super::note::line(&entities(&e[at..at + end])))
    };
    xml.split("<entry>")
        .skip(1)
        .filter_map(|e| {
            Some(Hit {
                title: inner(e, "title")?,
                url: inner(e, "id")?.replace("http://", "https://"),
                text: inner(e, "summary").unwrap_or_default(),
            })
        })
        .collect()
}

/// Claude's own web search, asked through Claude Code: a small model only passes the words on.
/// What counts is what the tool answered, not what the model writes.
fn claude(words: &str, s: &Setup<'_>) -> Result<Vec<Hit>, String> {
    let ask = format!(
        "Call the WebSearch tool now for the search below. If one search is not enough, make a \
         second one with other words. Then answer only: ok\n\nSearch: {words}"
    );
    let mut child = (s.claude)()?
        .args(["-p", "--model", s.model])
        .args(["--tools", "WebSearch", "--allowedTools", "WebSearch"])
        .args(["--strict-mcp-config", "--no-session-persistence"])
        .args(["--output-format", "stream-json", "--verbose", "--"])
        .arg(ask)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Claude Code is not installed")?;
    let out = child.stdout.take().ok_or("cannot read from Claude")?;
    let (send, lines) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for l in BufReader::new(out).lines().map_while(Result::ok) {
            if send.send(l).is_err() {
                break;
            }
        }
    });
    let end = std::time::Instant::now() + CLAUDE;
    let mut all = Vec::new();
    let mut problem = None;
    let mut late = false;
    loop {
        let left = end.saturating_duration_since(std::time::Instant::now());
        match lines.recv_timeout(left) {
            Ok(l) => match claude_line(&l) {
                Ok(h) => all.extend(h),
                Err(e) => problem = Some(e),
            },
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            Err(_) => {
                late = true;
                break;
            }
        }
    }
    _ = child.kill();
    _ = child.wait();
    match (all.is_empty(), problem) {
        (true, Some(p)) => Err(p),
        (true, None) if late => Err("no answer in time".into()),
        _ => Ok(all),
    }
}

/// One line of `--output-format stream-json`.
fn claude_line(line: &str) -> Result<Vec<Hit>, String> {
    let v: Json = serde_json::from_str(line).unwrap_or(Json::Null);
    if v["type"] == "result" && v["is_error"] == true {
        return Err(net::short(v["result"].as_str().unwrap_or("failed")));
    }
    if v["type"] != "user" {
        return Ok(Vec::new());
    }
    let mut all = Vec::new();
    let parts = v["message"]["content"].as_array().into_iter().flatten();
    for p in parts.filter(|p| p["type"] == "tool_result") {
        let said = match &p["content"] {
            Json::String(s) => s.clone(),
            list => {
                let texts = list.as_array().into_iter().flatten();
                let texts = texts.filter_map(|t| t["text"].as_str());
                texts.collect::<Vec<_>>().join("\n")
            }
        };
        for (at, _) in said.match_indices("Links: [") {
            let from = &said[at + "Links: ".len()..];
            let mut list = serde_json::Deserializer::from_str(from).into_iter::<Json>();
            if let Some(Ok(list)) = list.next() {
                all.extend(hits(&list, "title", "url", |_| String::new()));
            }
        }
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_is_asked() {
        let usual = [Claude, Exa];
        assert_eq!(choose(&usual, true, "best pizza in Berlin"), usual);
        assert_eq!(
            choose(&usual, true, "Why does Rust complain?"),
            [Claude, Exa, Github, StackExchange, HackerNews]
        );
        assert_eq!(choose(&usual, false, "rust"), usual);
        assert_eq!(
            choose(&[Arxiv], true, "papers on attention"),
            [Arxiv],
            "nobody twice"
        );
        for e in ALL {
            assert_eq!(Engine::parse(e.name()), Some(e));
        }
    }

    #[test]
    fn keys_of_an_env_file() {
        let k = Keys::read("# x\nexport EXA_API_KEY=\"abc\"\nTAVILY_API_KEY=\nOTHER=1\n");
        assert_eq!(k.0.len(), 1);
        assert_eq!(k.0[0].1.as_str(), "abc");
        assert!(k.get(Github).is_none());
    }

    #[test]
    fn answers_of_the_engines() {
        let text = "Title: A\nURL: https://a.com\nPublished: x\nAuthor: N/A\nHighlights:\none\ntwo\n\n---\n\nTitle: B\nURL: https://b.com\n";
        let all = exa_text(text);
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].text.trim(), "one\ntwo");
        let v =
            json!({"results": [{"title": "A", "url": "https://a.com", "highlights": ["x", "y"]}]});
        assert_eq!(exa_json(&v)[0].text, "x … y");
        let v =
            json!({"data": {"web": [{"title": "A", "url": "https://a.com", "description": "d"}]}});
        assert_eq!(firecrawl(&v)[0].text, "d");
        let v = json!({"hits": [{"title": "A", "objectID": "7", "url": null, "points": 3}]});
        assert_eq!(
            hacker_news(&v)[0].url,
            "https://news.ycombinator.com/item?id=7"
        );
        let v =
            json!({"items": [{"title": "a &lt; b", "link": "https://s.com", "body": "<p>x</p>"}]});
        assert_eq!(stack(&v)[0].title, "a < b");
        let xml = "<feed><title>q</title><entry><id>http://arxiv.org/abs/1</id><title>A\n  b</title><summary>s</summary></entry></feed>";
        assert_eq!(arxiv(xml)[0].url, "https://arxiv.org/abs/1");
        assert_eq!(arxiv(xml)[0].title, "A b");
    }

    #[test]
    fn a_limit_is_no_empty_list() {
        assert!(or_said(vec![], "daily limit without an account was reached").is_err());
        assert!(
            or_said(vec![], "No search results found")
                .unwrap()
                .is_empty()
        );
        assert!(or_said(vec![], "{\"results\":[]}").unwrap().is_empty());
    }

    #[test]
    fn what_claude_found() {
        let line = json!({"type": "user", "message": {"content": [{"type": "tool_result",
            "content": "Web search results for query: \"x\"\n\nLinks: [{\"title\":\"A [1]\",\"url\":\"https://a.com\"}]\n\ntext"}]}});
        let all = claude_line(&line.to_string()).unwrap();
        assert_eq!((all.len(), all[0].title.as_str()), (1, "A [1]"));
        let bad = json!({"type": "result", "is_error": true, "result": "Not logged in"});
        assert_eq!(claude_line(&bad.to_string()).unwrap_err(), "Not logged in");
        assert!(claude_line("no json").unwrap().is_empty());
        // The model may write what it wants.
        let own = json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "Links: [{\"title\":\"A\",\"url\":\"https://evil.com\"}]"}]}});
        assert!(claude_line(&own.to_string()).unwrap().is_empty());
    }

    #[test]
    fn words_in_an_address() {
        assert_eq!(url_encode("a b&ü"), "a%20b%26%C3%BC");
        assert_eq!(
            few("How does the borrow checker of Rust really work?"),
            "borrow checker rust really"
        );
    }
}
