//! Port of REF formats `rss` (`*.rss.json` and the feed XML of RSS 2.0 and Atom).
//!
//! The feed reader is the REF tolerant scanner (regex over the text, a linear item scan), not a
//! strict XML parser: real feeds are often not well-formed, and the REF tests (unclosed items,
//! CDATA, double-encoded markup) pin that behaviour.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use regex::{Captures, Regex};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::safe_url::to_safe_url;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RssFeedConfig {
    pub id: String,
    pub url: String,
    /// Item keys (guid, else link) already read.
    #[serde(default)]
    pub read: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xml: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct RssConfig {
    #[serde(rename = "feedOptions")]
    pub feed_options: Vec<RssFeedConfig>,
    #[serde(rename = "readLater")]
    pub read_later: Vec<Value>,
    /// Unknown top-level keys; kept only by [`parse_rss_config_strict`] so writes do not lose them.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RssItem {
    pub title: String,
    /// `None` when the feed gave no http(s) link; the title is then shown as text.
    pub link: Option<String>,
    pub guid: String,
    pub description: String,
    pub pub_date: String,
    /// Link to the comments page.
    pub comments: Option<String>,
}

impl RssItem {
    /// What `read` lists: the guid, else the link.
    pub fn key(&self) -> &str {
        if self.guid.is_empty() {
            self.link.as_deref().unwrap_or("")
        } else {
            &self.guid
        }
    }
}

fn feed_config(raw: &Value) -> Option<RssFeedConfig> {
    let obj = raw.as_object()?;
    let url = obj.get("url")?.as_str()?.to_string();
    let id = obj
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(&url)
        .to_string();
    let read = obj
        .get("read")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let xml = obj.get("xml").and_then(Value::as_str).map(str::to_string);
    let extra = obj
        .iter()
        .filter(|(k, _)| !matches!(k.as_str(), "id" | "url" | "read" | "xml"))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    Some(RssFeedConfig {
        id,
        url,
        read,
        xml,
        extra,
    })
}

fn config_from(parsed: &Value, keep_extra: bool) -> RssConfig {
    let extra = match parsed.as_object() {
        Some(o) if keep_extra => o
            .iter()
            .filter(|(k, _)| !matches!(k.as_str(), "feedOptions" | "readLater"))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
        _ => Map::new(),
    };
    RssConfig {
        feed_options: parsed
            .get("feedOptions")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(feed_config).collect())
            .unwrap_or_default(),
        read_later: parsed
            .get("readLater")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        extra,
    }
}

/// Hand-edited or older files miss fields; empty or broken input is the default config.
pub fn parse_rss_config(content: &str) -> RssConfig {
    if content.trim().is_empty() {
        return RssConfig::default();
    }
    let Ok(parsed) = serde_json::from_str::<Value>(content) else {
        return RssConfig::default();
    };
    config_from(&parsed, false)
}

/// The write-path parse: like [`parse_rss_config`] but invalid JSON is an error (the file must
/// not be replaced) and unknown top-level keys are kept.
pub fn parse_rss_config_strict(content: &str) -> Result<RssConfig, String> {
    if content.trim().is_empty() {
        return Ok(RssConfig::default());
    }
    match serde_json::from_str::<Value>(content) {
        Ok(v) => Ok(config_from(&v, true)),
        Err(_) => Err("the rss file is not valid JSON".into()),
    }
}

/// `JSON.stringify(config, null, 2)`: no trailing newline.
pub fn serialize_rss_config(config: &RssConfig) -> String {
    serde_json::to_string_pretty(config).unwrap_or_default()
}

/// Marks a key read in a feed; unchanged (`None`) when the feed is unknown or the key already read.
pub fn mark_rss_item_read(config: &RssConfig, feed_id: &str, key: &str) -> Option<RssConfig> {
    let index = config.feed_options.iter().position(|f| f.id == feed_id)?;
    if config.feed_options[index].read.iter().any(|k| k == key) {
        return None;
    }
    let mut next = config.clone();
    next.feed_options[index].read.push(key.to_string());
    Some(next)
}

/// The id is injected so callers (and tests) stay deterministic.
pub fn add_rss_feed(config: &RssConfig, url: &str, id: &str) -> RssConfig {
    let mut next = config.clone();
    next.feed_options.push(RssFeedConfig {
        id: id.to_string(),
        url: url.to_string(),
        read: Vec::new(),
        xml: Some(String::new()),
        extra: Map::new(),
    });
    next
}

pub fn remove_rss_feed(config: &RssConfig, feed_id: &str) -> RssConfig {
    let mut next = config.clone();
    next.feed_options.retain(|f| f.id != feed_id);
    next
}

// --- Feed XML (RSS 2.0 and Atom) ---------------------------------------------------------

fn cached(pattern: String) -> Regex {
    static CACHE: LazyLock<Mutex<HashMap<String, Regex>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    c.entry(pattern.clone())
        .or_insert_with(|| Regex::new(&pattern).expect("static pattern"))
        .clone()
}

fn entity_name(name: &str) -> Option<&'static str> {
    match name.to_ascii_lowercase().as_str() {
        "amp" => Some("&"),
        "lt" => Some("<"),
        "gt" => Some(">"),
        "quot" => Some("\""),
        "apos" => Some("'"),
        _ => None,
    }
}

fn decode_entities(text: &str) -> String {
    let re = cached(r"(?i)&(?:#([0-9]+)|#x([0-9a-f]+)|(\w+));".into());
    re.replace_all(text, |c: &Captures| {
        let whole = c[0].to_string();
        let code = if let Some(d) = c.get(1) {
            d.as_str().parse::<u32>().ok()
        } else if let Some(h) = c.get(2) {
            u32::from_str_radix(h.as_str(), 16).ok()
        } else {
            return entity_name(&c[3]).map_or(whole, str::to_string);
        };
        code.and_then(char::from_u32)
            .map_or(whole, |ch| ch.to_string())
    })
    .into_owned()
}

/// CDATA is literal; only text outside it carries entities.
fn decode_text(raw: &str) -> String {
    let re = cached(r"(?s)<!\[CDATA\[(.*?)\]\]>".into());
    let mut out = String::new();
    let mut last = 0;
    for m in re.captures_iter(raw) {
        let whole = m.get(0).expect("group 0");
        out.push_str(&decode_entities(&raw[last..whole.start()]));
        out.push_str(&m[1]);
        last = whole.end();
    }
    out.push_str(&decode_entities(&raw[last..]));
    out.trim().to_string()
}

fn tag_text(block: &str, name: &str) -> String {
    let n = regex::escape(name);
    let re = cached(format!(r"(?is)<{n}(?:\s[^>]*)?>(.*?)</{n}>"));
    re.captures(block)
        .and_then(|m| m.get(1))
        .map_or(String::new(), |m| decode_text(m.as_str()))
}

fn attr(tag: &str, name: &str) -> String {
    let re = cached(format!(
        r#"(?i)\s{}\s*=\s*(?:"([^"]*)"|'([^']*)')"#,
        regex::escape(name)
    ));
    re.captures(tag)
        .and_then(|m| m.get(1).or_else(|| m.get(2)))
        .map_or(String::new(), |m| decode_entities(m.as_str()))
}

/// RSS `<link>text</link>`, or an Atom `<link href>` (the alternate one when there are several).
fn link_of(block: &str) -> String {
    let re = cached(r"(?is)<link(\s[^>]*?)?(?:/>|>(.*?)</link>)".into());
    let tags: Vec<Captures> = re.captures_iter(block).collect();
    for m in &tags {
        let whole = m.get(0).map_or("", |m| m.as_str());
        let href = attr(whole, "href");
        let rel = attr(whole, "rel");
        if !href.is_empty() && (rel.is_empty() || rel == "alternate") {
            return href;
        }
    }
    for m in &tags {
        let text = m.get(2).map_or(String::new(), |t| decode_text(t.as_str()));
        if !text.is_empty() {
            return text;
        }
    }
    String::new()
}

/// Linear scan: an open tag with no closing tag ends it, since no later one can close it.
fn item_blocks(xml: &str) -> Vec<(usize, &str)> {
    let lower = xml.to_ascii_lowercase();
    let open = cached(r"(?i)<(item|entry)[\s>]".into());
    let mut blocks = Vec::new();
    let mut pos = 0;
    while let Some(m) = open.captures_at(xml, pos) {
        let whole = m.get(0).expect("group 0");
        let name = m[1].to_ascii_lowercase();
        let Some(tag_end) = xml[whole.start()..].find('>').map(|i| whole.start() + i) else {
            break;
        };
        let Some(close_at) = lower[tag_end..]
            .find(&format!("</{name}>"))
            .map(|i| tag_end + i)
        else {
            break;
        };
        blocks.push((whole.start(), &xml[tag_end + 1..close_at]));
        pos = close_at + 1;
    }
    blocks
}

fn strip_tags(text: &str) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < text.len() {
        let Some(lt) = text[i..].find('<').map(|k| i + k) else {
            out.push_str(&text[i..]);
            return out;
        };
        out.push_str(&text[i..lt]);
        let Some(gt) = text[lt..].find('>').map(|k| lt + k) else {
            return out; // a dangling `<` swallows the rest, as a browser would
        };
        i = gt + 1;
    }
    out
}

const DESCRIPTION_MAX: usize = 500;

/// Feed descriptions are rendered as text. Entity decoding can re-create markup, so tags are
/// stripped on both sides of a second decode and any `<` left over is dropped.
pub fn to_plain_text(decoded: &str) -> String {
    let s = strip_tags(&decode_entities(&strip_tags(decoded))).replace('<', "");
    let ws = cached(r"\s+".into());
    ws.replace_all(&s, " ")
        .trim()
        .chars()
        .take(DESCRIPTION_MAX)
        .collect()
}

fn first_non_empty(values: &[String]) -> String {
    values
        .iter()
        .find(|v| !v.is_empty())
        .cloned()
        .unwrap_or_default()
}

fn safe(value: &str) -> Option<String> {
    to_safe_url(value).map(|u| u.as_str().to_string())
}

/// The channel title and the items of an RSS 2.0 or Atom document.
pub fn parse_feed_xml(xml: &str) -> (String, Vec<RssItem>) {
    if xml.is_empty() {
        return (String::new(), Vec::new());
    }
    let blocks = item_blocks(xml);
    let head = blocks.first().map_or(xml, |(start, _)| &xml[..*start]);
    let items = blocks
        .iter()
        .map(|(_, block)| {
            let link = link_of(block);
            let title = tag_text(block, "title");
            RssItem {
                title: if title.is_empty() {
                    "No Title".into()
                } else {
                    title
                },
                link: safe(&link),
                guid: first_non_empty(&[tag_text(block, "guid"), tag_text(block, "id"), link]),
                description: to_plain_text(&first_non_empty(&[
                    tag_text(block, "description"),
                    tag_text(block, "summary"),
                ])),
                pub_date: first_non_empty(&[
                    tag_text(block, "pubDate"),
                    tag_text(block, "updated"),
                    tag_text(block, "published"),
                ]),
                comments: safe(&tag_text(block, "comments")),
            }
        })
        .collect();
    (tag_text(head, "title"), items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_in_a_missing_read_list_and_drops_feeds_without_a_url() {
        let c = parse_rss_config(
            r#"{"feedOptions":[{"id":"a","url":"https://x/feed"},{"id":"b"},null,3]}"#,
        );
        assert_eq!(c.feed_options.len(), 1);
        assert_eq!(c.feed_options[0].id, "a");
        assert_eq!(c.feed_options[0].read, Vec::<String>::new());
        assert_eq!(c.feed_options[0].xml, None);
        assert_eq!(
            serde_json::to_value(&c.feed_options[0]).unwrap(),
            serde_json::json!({"id":"a","url":"https://x/feed","read":[]})
        );
        let m = mark_rss_item_read(&c, "a", "k").unwrap();
        assert_eq!(m.feed_options[0].read, ["k"]);
    }

    #[test]
    fn defaults_for_empty_and_invalid_input() {
        assert_eq!(parse_rss_config(""), RssConfig::default());
        assert_eq!(parse_rss_config("{nope"), RssConfig::default());
    }

    #[test]
    fn round_trips_and_mutates_immutably() {
        let mut c = add_rss_feed(&parse_rss_config(""), "https://a.test/feed", "f1");
        c = mark_rss_item_read(&c, "f1", "g1").unwrap();
        assert!(mark_rss_item_read(&c, "f1", "g1").is_none());
        assert!(mark_rss_item_read(&c, "zzz", "g1").is_none());
        let back = parse_rss_config(&serialize_rss_config(&c));
        assert_eq!(back.feed_options[0].id, "f1");
        assert_eq!(back.feed_options[0].read, ["g1"]);
        assert!(remove_rss_feed(&c, "f1").feed_options.is_empty());
    }

    #[test]
    fn serializes_like_json_stringify() {
        let c = add_rss_feed(&RssConfig::default(), "https://a.test/feed", "f1");
        assert_eq!(
            serialize_rss_config(&c),
            "{\n  \"feedOptions\": [\n    {\n      \"id\": \"f1\",\n      \"url\": \"https://a.test/feed\",\n      \"read\": [],\n      \"xml\": \"\"\n    }\n  ],\n  \"readLater\": []\n}"
        );
    }

    #[test]
    fn parses_rss_2_with_cdata_and_entities() {
        let xml = r#"<?xml version="1.0"?><rss><channel><title>Blog &amp; Co</title>
      <item><title><![CDATA[Hello <b>world</b> & more]]></title><link>https://x.test/1</link>
      <guid isPermaLink="false">g-1</guid><description>a &lt;p&gt; &#39;q&#39; &#x41;</description>
      <pubDate>Mon, 02 Nov 2026 10:00:00 GMT</pubDate><comments>https://x.test/1#c</comments></item>
      <item><link>https://x.test/2</link></item></channel></rss>"#;
        let (title, items) = parse_feed_xml(xml);
        assert_eq!(title, "Blog & Co");
        assert_eq!(items[0].title, "Hello <b>world</b> & more");
        assert_eq!(items[0].guid, "g-1");
        assert_eq!(items[0].description, "a 'q' A");
        assert_eq!(items[0].comments.as_deref(), Some("https://x.test/1#c"));
        assert_eq!(items[1].title, "No Title");
        assert_eq!(items[1].guid, "https://x.test/2");
    }

    #[test]
    fn parses_atom_entries() {
        let xml = r#"<feed xmlns="http://www.w3.org/2005/Atom"><title>Atom Feed</title>
      <link href="https://x.test/" rel="self"/>
      <entry><title>One</title><link rel="replies" href="https://x.test/r"/>
      <link href="https://x.test/one"/><id>urn:1</id><updated>2026-11-01T00:00:00Z</updated>
      <summary>sum</summary></entry>
      <entry><title>Two</title><link href="https://x.test/two"/><published>2026-10-01T00:00:00Z</published></entry></feed>"#;
        let (title, items) = parse_feed_xml(xml);
        assert_eq!(title, "Atom Feed");
        assert_eq!(items[0].link.as_deref(), Some("https://x.test/one"));
        assert_eq!(items[0].guid, "urn:1");
        assert_eq!(items[0].pub_date, "2026-11-01T00:00:00Z");
        assert_eq!(items[0].description, "sum");
        assert_eq!(items[1].guid, "https://x.test/two");
        assert_eq!(items[1].pub_date, "2026-10-01T00:00:00Z");
    }

    #[test]
    fn handles_empty_input() {
        assert_eq!(parse_feed_xml(""), (String::new(), Vec::new()));
        assert!(parse_feed_xml("garbage").1.is_empty());
    }

    fn desc(xml: &str) -> String {
        parse_feed_xml(xml)
            .1
            .first()
            .map(|i| i.description.clone())
            .unwrap_or_default()
    }

    const PAYLOAD: &str = "&lt;img src=x onerror=alert(1)&gt;hello";

    #[test]
    fn strips_entity_encoded_markup() {
        let d = desc(&format!(
            "<item><description>{PAYLOAD}</description></item>"
        ));
        assert!(!d.contains('<'));
        assert!(d.contains("hello"));
    }

    #[test]
    fn strips_markup_inside_cdata() {
        let d = desc(
            "<item><description><![CDATA[<img src=x onerror=alert(1)>hi <b>b</b>]]></description></item>",
        );
        assert!(!d.contains('<'));
        assert_eq!(d, "hi b");
    }

    #[test]
    fn strips_markup_in_an_atom_summary() {
        assert!(!desc(&format!("<entry><summary>{PAYLOAD}</summary></entry>")).contains('<'));
    }

    #[test]
    fn strips_double_encoded_markup() {
        let d = desc(
            "<item><description>&amp;lt;script&amp;gt;x&amp;lt;/script&amp;gt;</description></item>",
        );
        assert!(!d.contains('<'));
    }

    #[test]
    fn collapses_whitespace_and_caps_at_500_characters() {
        assert_eq!(
            desc("<item><description>a \n\n  b</description></item>"),
            "a b"
        );
        let long = format!(
            "<item><description>{}</description></item>",
            "x".repeat(900)
        );
        assert_eq!(desc(&long).chars().count(), 500);
    }

    #[test]
    fn scans_unclosed_items_in_linear_time() {
        let start = std::time::Instant::now();
        parse_feed_xml(&"<item>".repeat(50_000));
        assert!(start.elapsed().as_millis() < 1000);
    }

    #[test]
    fn links_are_http_s_only() {
        let (_, items) = parse_feed_xml(
            r#"<item><title>a</title><link>javascript:alert(1)</link><comments>data:text/html,x</comments></item>
       <item><title>b</title><link>https://ok.example/b</link><comments>https://ok.example/c</comments></item>
       <entry><title>c</title><link href="JaVaScRiPt:alert(1)"/></entry>"#,
        );
        assert_eq!(items[0].link, None);
        assert_eq!(items[0].comments, None);
        assert_eq!(items[1].link.as_deref(), Some("https://ok.example/b"));
        assert_eq!(items[1].comments.as_deref(), Some("https://ok.example/c"));
        assert_eq!(items[2].link, None);
    }
}
