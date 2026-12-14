//! `buildLinkUrl`, default engines, assistants and link tools (port of REF `formats/palette-settings.ts`).
//!
//! Owner: T1.2 (docs/plans/palette-3-plan.md). `{query}` in a URL or a parameter value is
//! replaced by the typed text; the order of a list is the order in the palette.

use crate::proto::{LinkEntry, LinkParam};

/// Replaced by what is typed, in a URL or a parameter value.
pub const QUERY_PLACEHOLDER: &str = "{query}";

/// Percent-encode everything but `keep` and ASCII alphanumerics; `space_plus` writes a space as `+`.
fn encode(s: &str, keep: &str, space_plus: bool) -> String {
    let mut o = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || keep.as_bytes().contains(&b) {
            o.push(b as char);
        } else if b == b' ' && space_plus {
            o.push('+');
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

/// JS `encodeURIComponent`.
fn component(s: &str) -> String {
    encode(s, "-_.!~*'()", false)
}

/// The text as a form submits it (`URLSearchParams`): `rust book` → `rust+book`.
fn form(s: &str) -> String {
    encode(s, "*-._", true)
}

/// The link for `query` (trimmed): `{query}` filled in everywhere, the parameters appended.
/// A `+` in a path is a plus, not a space: the path gets `%20`, the query string the form's `+`.
pub fn build_link_url(url: &str, params: &[LinkParam], query: &str) -> String {
    let term = query.trim();
    // A `#fragment` stays last: parameters go before it.
    let (url, fragment) = match url.find('#') {
        Some(i) => (&url[..i], &url[i..]),
        None => (url, ""),
    };
    let (path, search) = match url.find('?') {
        Some(i) => (&url[..i], &url[i..]),
        None => (url, ""),
    };
    let mut out = path.replace(QUERY_PLACEHOLDER, &component(term))
        + &search.replace(QUERY_PLACEHOLDER, &form(term));
    let fragment = fragment.replace(QUERY_PLACEHOLDER, &component(term));
    if params.is_empty() {
        return out + &fragment;
    }
    let pairs: Vec<String> = params
        .iter()
        .map(|p| {
            let value = match &p.empty {
                Some(e) if term.is_empty() => e.clone(),
                _ => p.value.replace(QUERY_PLACEHOLDER, term),
            };
            format!("{}={}", form(&p.key), form(&value))
        })
        .collect();
    out.push(if out.contains('?') { '&' } else { '?' });
    out.push_str(&pairs.join("&"));
    out + &fragment
}

/// [`build_link_url`] for an entry.
pub fn build(entry: &LinkEntry, query: &str) -> String {
    build_link_url(&entry.url, &entry.params, query)
}

/// `https://` or `http://` with a host, after `{query}` is filled with a dummy.
pub fn is_web_url(template: &str) -> bool {
    let t = template.replace(QUERY_PLACEHOLDER, "x");
    let Some(rest) = t
        .strip_prefix("https://")
        .or_else(|| t.strip_prefix("http://"))
    else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    !host.is_empty() && !host.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn entry(name: &str, prefix: Option<&str>, url: &str, description: Option<&str>) -> LinkEntry {
    LinkEntry {
        name: name.into(),
        prefix: prefix.map(Into::into),
        url: url.into(),
        params: Vec::new(),
        description: description.map(Into::into),
    }
}

/// Search engines, in palette order; the first is the one Enter searches.
pub fn default_engines() -> Vec<LinkEntry> {
    [
        ("Google", "https://www.google.com/search?q={query}"),
        ("DuckDuckGo", "https://duckduckgo.com/?q={query}"),
        ("Ecosia", "https://www.ecosia.org/search?q={query}"),
        ("Amazon", "https://www.amazon.com/s?k={query}"),
        ("Amazon.de", "https://www.amazon.de/s?k={query}"),
        ("Reddit", "https://www.reddit.com/search/?q={query}"),
        ("Bing", "https://www.bing.com/search?q={query}"),
        ("Brave Search", "https://search.brave.com/search?q={query}"),
        ("Startpage", "https://www.startpage.com/do/search?q={query}"),
        (
            "Wikipedia",
            "https://en.wikipedia.org/w/index.php?search={query}",
        ),
        (
            "YouTube",
            "https://www.youtube.com/results?search_query={query}",
        ),
        ("GitHub", "https://github.com/search?q={query}"),
        (
            "Stack Overflow",
            "https://stackoverflow.com/search?q={query}",
        ),
        ("Yahoo", "https://search.yahoo.com/search?p={query}"),
        ("Qwant", "https://www.qwant.com/?q={query}"),
    ]
    .into_iter()
    .map(|(n, u)| entry(n, None, u, None))
    .collect()
}

/// AI assistants `a` asks. Gemini and Copilot ignore the question in the link: the `ask` mode
/// also copies it.
pub fn default_assistants() -> Vec<LinkEntry> {
    [
        ("ChatGPT", "https://chatgpt.com/?q={query}"),
        ("Claude", "https://claude.ai/new?q={query}"),
        ("Gemini", "https://gemini.google.com/app?q={query}"),
        ("GitHub Copilot", "https://github.com/copilot?q={query}"),
        ("Perplexity", "https://www.perplexity.ai/search?q={query}"),
    ]
    .into_iter()
    .map(|(n, u)| entry(n, None, u, None))
    .collect()
}

/// Built-in link tools `m n i` (`l e` come from the kaihuman plugin's `contribute`).
pub fn default_tools() -> Vec<LinkEntry> {
    vec![
        entry(
            "Google Maps",
            Some("m"),
            "https://www.google.com/maps/search/{query}",
            Some("Google Maps, searching for a place or an address"),
        ),
        entry(
            "npm",
            Some("n"),
            "https://www.npmjs.com/search?q={query}",
            Some("Packages on npm"),
        ),
        entry(
            "IMDb",
            Some("i"),
            "https://www.imdb.com/find/?q={query}",
            Some("Films, series and people on IMDb"),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine(name: &str) -> LinkEntry {
        default_engines()
            .into_iter()
            .find(|e| e.name == name)
            .unwrap_or_else(|| panic!("no engine {name}"))
    }

    fn param(key: &str, value: &str) -> LinkParam {
        LinkParam {
            key: key.into(),
            value: value.into(),
            empty: None,
        }
    }

    #[test]
    fn default_engines_results_pages() {
        let want = [
            ("Google", "https://www.google.com/search?q=rust+book"),
            ("DuckDuckGo", "https://duckduckgo.com/?q=rust+book"),
            ("Ecosia", "https://www.ecosia.org/search?q=rust+book"),
            ("Amazon", "https://www.amazon.com/s?k=rust+book"),
            ("Amazon.de", "https://www.amazon.de/s?k=rust+book"),
            ("Reddit", "https://www.reddit.com/search/?q=rust+book"),
            ("Bing", "https://www.bing.com/search?q=rust+book"),
            (
                "Brave Search",
                "https://search.brave.com/search?q=rust+book",
            ),
            (
                "Startpage",
                "https://www.startpage.com/do/search?q=rust+book",
            ),
            (
                "Wikipedia",
                "https://en.wikipedia.org/w/index.php?search=rust+book",
            ),
            (
                "YouTube",
                "https://www.youtube.com/results?search_query=rust+book",
            ),
            ("GitHub", "https://github.com/search?q=rust+book"),
            (
                "Stack Overflow",
                "https://stackoverflow.com/search?q=rust+book",
            ),
            ("Yahoo", "https://search.yahoo.com/search?p=rust+book"),
            ("Qwant", "https://www.qwant.com/?q=rust+book"),
        ];
        assert_eq!(default_engines().len(), want.len());
        for (name, url) in want {
            assert_eq!(build(&engine(name), "rust book"), url, "{name}");
        }
    }

    #[test]
    fn params_go_before_a_fragment() {
        let p = [LinkParam {
            key: "k".into(),
            value: "{query}".into(),
            empty: None,
        }];
        assert_eq!(
            build_link_url("https://x.example/#/s", &p, "a b"),
            "https://x.example/?k=a+b#/s"
        );
        assert_eq!(
            build_link_url("https://x.example/#/s/{query}", &[], "a b"),
            "https://x.example/#/s/a%20b"
        );
    }

    #[test]
    fn encodes_characters_that_change_the_url() {
        let url = build(&engine("Google"), "a&b=c #d?");
        assert_eq!(url, "https://www.google.com/search?q=a%26b%3Dc+%23d%3F");
        assert!(!url.contains('#'));
    }

    #[test]
    fn default_assistants_ask_the_question() {
        let ask = |name: &str| {
            let a = default_assistants()
                .into_iter()
                .find(|a| a.name == name)
                .unwrap();
            build(&a, "why is the sky blue?")
        };
        assert_eq!(
            ask("ChatGPT"),
            "https://chatgpt.com/?q=why+is+the+sky+blue%3F"
        );
        assert_eq!(
            ask("Claude"),
            "https://claude.ai/new?q=why+is+the+sky+blue%3F"
        );
        assert_eq!(
            ask("Gemini"),
            "https://gemini.google.com/app?q=why+is+the+sky+blue%3F"
        );
        assert_eq!(
            ask("GitHub Copilot"),
            "https://github.com/copilot?q=why+is+the+sky+blue%3F"
        );
        assert_eq!(
            ask("Perplexity"),
            "https://www.perplexity.ai/search?q=why+is+the+sky+blue%3F"
        );
        assert_eq!(default_assistants().len(), 5);
    }

    #[test]
    fn default_tools_are_the_builtin_prefixes() {
        let prefixes: Vec<_> = default_tools()
            .into_iter()
            .filter_map(|t| t.prefix)
            .collect();
        assert_eq!(prefixes, crate::modes::TOOL_PREFIXES);
        let maps = &default_tools()[0];
        assert_eq!(
            build(maps, "Berlin Mitte"),
            "https://www.google.com/maps/search/Berlin%20Mitte"
        );
        let imdb = &default_tools()[2];
        assert_eq!(build(imdb, "alien"), "https://www.imdb.com/find/?q=alien");
    }

    #[test]
    fn params_after_the_urls_own() {
        // REF: the Tsuga default (param `query`), the empty case and trimming.
        let tsuga = "https://app.tsuga.com/explorer";
        let p = [param("query", "{query}")];
        assert_eq!(
            build_link_url(tsuga, &p, ""),
            "https://app.tsuga.com/explorer?query="
        );
        assert_eq!(
            build_link_url(tsuga, &p, " search term "),
            "https://app.tsuga.com/explorer?query=search+term"
        );
        assert_eq!(
            build_link_url("https://x.test/s?lang=de", &[param("q", "{query}!")], "a b"),
            "https://x.test/s?lang=de&q=a+b%21"
        );
    }

    #[test]
    fn empty_value_replaces_when_nothing_is_typed() {
        let p = [LinkParam {
            key: "query".into(),
            value: "level:error AND \"{query}\"".into(),
            empty: Some("level:error".into()),
        }];
        assert_eq!(
            build_link_url("https://x.test/e", &p, "  "),
            "https://x.test/e?query=level%3Aerror"
        );
        assert_eq!(
            build_link_url("https://x.test/e", &p, "boom"),
            "https://x.test/e?query=level%3Aerror+AND+%22boom%22"
        );
    }

    #[test]
    fn path_uses_percent20_query_uses_plus() {
        assert_eq!(
            build_link_url(
                "https://dict.leo.org/german-english/{query}",
                &[],
                "guten Morgen"
            ),
            "https://dict.leo.org/german-english/guten%20Morgen"
        );
        assert_eq!(
            build_link_url("https://x.test/{query}/?q={query}", &[], "a+b c"),
            "https://x.test/a%2Bb%20c/?q=a%2Bb+c"
        );
        // encodeURIComponent keeps !~*'() ; the form encoder keeps only *-._
        assert_eq!(
            build_link_url("https://x.test/{query}", &[], "a!~*'()b"),
            "https://x.test/a!~*'()b"
        );
        assert_eq!(
            build_link_url("https://x.test/?q={query}", &[], "a!~'()b"),
            "https://x.test/?q=a%21%7E%27%28%29b"
        );
        assert_eq!(
            build_link_url("https://x.test/?q={query}", &[], "日本"),
            "https://x.test/?q=%E6%97%A5%E6%9C%AC"
        );
    }

    #[test]
    fn web_url_check() {
        for ok in [
            "https://a.test/?q={query}",
            "http://localhost:8080/{query}",
            "https://x",
        ] {
            assert!(is_web_url(ok), "{ok}");
        }
        for bad in [
            "javascript:alert(1)",
            "file:///ask",
            "ftp://x",
            "https://",
            "https:///p",
            "a.test",
            "https://a b/",
        ] {
            assert!(!is_web_url(bad), "{bad}");
        }
    }
}
