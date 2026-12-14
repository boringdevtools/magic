//! Built-in mode: web quicklinks (`[[quicklink]]` in `palette.toml`), queried from the root search.
//!
//! `gh rust async` with `alias = "gh"` gives one row that opens the link's `url` with `{query}`
//! replaced by the percent-encoded rest (`rust async`). Without an alias word, links whose name
//! contains the typed text are listed and open with an empty query. The links are read from
//! `palette.toml` when the mode is built (a settings reload needs a restart).

use palette_core::modes::{ActionReq, Ctx, Mode, ModeMeta, Query, Sink};
use palette_core::proto::{Effect, Item};
use palette_core::settings::{Quicklink, Settings};

/// `http(s)://host…`, a host present.
fn url_ok(url: &str) -> bool {
    ["http://", "https://"]
        .iter()
        .any(|p| url.strip_prefix(p).is_some_and(|rest| !rest.is_empty()))
}

/// One problem line per quicklink whose url is not http(s) (`palette.toml: quicklink ...`).
pub fn problems(links: &[Quicklink]) -> Vec<String> {
    links
        .iter()
        .filter(|l| !url_ok(&l.url))
        .map(|l| {
            format!(
                "palette.toml: quicklink {:?}: url must be http(s) and may contain {{query}}",
                l.name
            )
        })
        .collect()
}

/// Percent-encodes everything but unreserved characters (RFC 3986).
fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The url with every `{query}` replaced by the encoded query.
fn expand(url: &str, query: &str) -> String {
    url.replace("{query}", &percent_encode(query))
}

/// Rows for the typed text; invalid links never show.
fn rows(links: &[Quicklink], text: &str) -> Vec<Item> {
    let text = text.trim();
    if text.is_empty() {
        return Vec::new();
    }
    let (word, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    let rest = rest.trim();
    let row = |l: &Quicklink, query: &str| {
        let url = expand(&l.url, query);
        let mut i = Item::new(format!("web:{url}"), l.name.clone());
        i.subtitle = Some(url.clone());
        i.url = Some(url);
        i.score = Some(0.0);
        i
    };
    let by_alias: Vec<Item> = links
        .iter()
        .filter(|l| url_ok(&l.url))
        .filter(|l| {
            l.alias
                .as_deref()
                .is_some_and(|a| a.eq_ignore_ascii_case(word))
        })
        .map(|l| row(l, rest))
        .collect();
    if !by_alias.is_empty() {
        return by_alias;
    }
    let lower = text.to_lowercase();
    links
        .iter()
        .filter(|l| url_ok(&l.url) && l.name.to_lowercase().contains(&lower))
        .map(|l| row(l, ""))
        .collect()
}

struct Web {
    meta: ModeMeta,
    links: Vec<Quicklink>,
}

/// Registry constructor (signature frozen).
pub fn new(ctx: Ctx) -> Box<dyn Mode> {
    let links = std::fs::read_to_string(ctx.paths.settings_file())
        .ok()
        .and_then(|t| Settings::parse(&t).ok())
        .map(|s| s.quicklinks)
        .unwrap_or_default();
    Box::new(Web {
        meta: ctx.meta,
        links,
    })
}

impl Mode for Web {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }

    fn query(&mut self, q: &Query, sink: Sink) {
        sink.items(rows(&self.links, &q.text));
    }

    fn action(&mut self, a: &ActionReq, sink: Sink) {
        match a.item.as_deref().and_then(|i| i.strip_prefix("web:")) {
            Some(url) if url_ok(url) => {
                sink.effect(Effect::OpenUrl { url: url.into() });
                sink.effect(Effect::Hide);
                sink.done(None);
            }
            _ => sink.error("unknown item"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(name: &str, url: &str, alias: Option<&str>) -> Quicklink {
        Quicklink {
            name: name.into(),
            url: url.into(),
            alias: alias.map(String::from),
        }
    }

    #[test]
    fn quicklink_row_and_url() {
        let links = [
            link(
                "GitHub search",
                "https://github.com/search?q={query}",
                Some("gh"),
            ),
            link("Docs", "https://example.com/docs", None),
        ];
        let r = rows(&links, "gh rust & async");
        assert_eq!(r.len(), 1);
        assert_eq!(
            r[0].url.as_deref(),
            Some("https://github.com/search?q=rust%20%26%20async")
        );
        assert_eq!(r[0].title, "GitHub search");
        let r = rows(&links, "docs");
        assert_eq!(r[0].url.as_deref(), Some("https://example.com/docs"));
        assert!(rows(&links, "").is_empty());
        assert!(rows(&links, "nothing").is_empty());
        assert_eq!(
            expand("https://x/{query}/{query}", "é"),
            "https://x/%C3%A9/%C3%A9"
        );
    }

    #[test]
    fn quicklink_bad_url_problem() {
        let links = [
            link("Bad", "ftp://x/{query}", Some("b")),
            link("Good", "https://x", None),
        ];
        assert_eq!(
            problems(&links),
            ["palette.toml: quicklink \"Bad\": url must be http(s) and may contain {query}"]
        );
        assert!(rows(&links, "b hi").is_empty());
    }
}
