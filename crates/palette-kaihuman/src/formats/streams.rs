//! Port of REF formats `streams` (`.kh/browser.streams.json`, doc/work-streams.md): parse,
//! serialize, URL normalisation and the read helpers. The mutating `applyOp` family is not
//! ported (`kh streams` is list/show; write ops are deferred, kh plan section 8).
//!
//! No `url` crate is a dependency, so [`Url`] is a small `new URL()` for `http(s)`: scheme and
//! host lowercased, default port dropped, dot segments resolved, WHATWG percent-encode sets for
//! path/query/fragment. Hosts are not IDNA-processed (unverified for non-ASCII hosts).
//! Keys this version does not know are kept, but their order within one object is
//! alphabetical (no `preserve_order`), unlike the REF.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value};

use super::safe_url::to_safe_url;

pub const STREAMS_PATH: &str = ".kh/browser.streams.json";
pub const PRUNE_AFTER_DAYS: i64 = 14;

const GITHUB_HOSTS: [&str; 2] = ["github.com", "www.github.com"];
const TRACKING_PARAMS: [&str; 4] = ["fbclid", "gclid", "mc_cid", "mc_eid"];

// --- URL ---------------------------------------------------------------------------------

/// An `http`/`https` URL in WHATWG href form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Url {
    pub scheme: String,
    userinfo: Option<String>,
    pub host: String,
    port: Option<u16>,
    pub path: String,
    /// Without the `?`; `Some("")` is a bare `?`.
    pub query: Option<String>,
    /// Without the `#`; `Some("")` is a bare `#` (`hash()` reads it as empty).
    pub fragment: Option<String>,
}

fn encode(s: &str, set: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b < 0x21 && b != b' ' || b == b' ' || b > 0x7e || set.as_bytes().contains(&b) {
            out.push_str(&format!("%{b:02X}"));
        } else {
            out.push(b as char);
        }
    }
    out
}

fn dot_segments(path: &str) -> String {
    let mut stack: Vec<&str> = Vec::new();
    let segs: Vec<&str> = path.split('/').skip(1).collect();
    let mut trailing = false;
    for (i, s) in segs.iter().enumerate() {
        let last = i == segs.len() - 1;
        match s.to_ascii_lowercase().as_str() {
            "." | "%2e" => trailing = last,
            ".." | ".%2e" | "%2e." | "%2e%2e" => {
                stack.pop();
                trailing = last;
            }
            _ => {
                stack.push(s);
                trailing = false;
            }
        }
    }
    let mut out = String::new();
    for s in &stack {
        out.push('/');
        out.push_str(s);
    }
    if trailing || out.is_empty() {
        out.push('/');
    }
    out
}

impl Url {
    pub fn parse(input: &str) -> Option<Url> {
        let cleaned: String = input
            .trim_matches(|c: char| c <= ' ')
            .chars()
            .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
            .collect();
        let (scheme, rest) = cleaned.split_once(':')?;
        let scheme = scheme.to_ascii_lowercase();
        let default_port = match scheme.as_str() {
            "http" => 80,
            "https" => 443,
            _ => return None,
        };
        let rest = rest.trim_start_matches(['/', '\\']);
        let auth_end = rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len());
        let (authority, tail) = rest.split_at(auth_end);
        let (userinfo, hostport) = match authority.rfind('@') {
            Some(i) => (Some(authority[..i].to_string()), &authority[i + 1..]),
            None => (None, authority),
        };
        let (host, port) = if hostport.starts_with('[') {
            let end = hostport.find(']')?;
            let after = &hostport[end + 1..];
            (hostport[..=end].to_string(), after.strip_prefix(':'))
        } else {
            match hostport.split_once(':') {
                Some((h, p)) => (h.to_string(), Some(p)),
                None => (hostport.to_string(), None),
            }
        };
        let host = host.to_lowercase();
        if host.is_empty()
            || host.chars().any(|c| {
                c <= ' ' || matches!(c, '<' | '>' | '^' | '|' | '%' | '"' | '`' | '{' | '}')
            })
        {
            return None;
        }
        let port = match port {
            None | Some("") => None,
            Some(p) => {
                let n: u16 = p.parse().ok()?;
                (n != default_port).then_some(n)
            }
        };
        let (before_frag, fragment) = match tail.split_once('#') {
            Some((a, f)) => (a, Some(encode(f, "\"<>`"))),
            None => (tail, None),
        };
        let (path_raw, query) = match before_frag.split_once('?') {
            Some((p, q)) => (p, Some(encode(q, "\"<>'"))),
            None => (before_frag, None),
        };
        let path_raw = path_raw.replace('\\', "/");
        let path = if path_raw.is_empty() {
            "/".to_string()
        } else {
            dot_segments(&encode(&path_raw, "\"<>`{}"))
        };
        Some(Url {
            scheme,
            userinfo,
            host,
            port,
            path,
            query,
            fragment,
        })
    }

    pub fn href(&self) -> String {
        let mut s = format!("{}://", self.scheme);
        if let Some(u) = &self.userinfo {
            s.push_str(u);
            s.push('@');
        }
        s.push_str(&self.host);
        if let Some(p) = self.port {
            s.push_str(&format!(":{p}"));
        }
        s.push_str(&self.path);
        if let Some(q) = &self.query {
            s.push('?');
            s.push_str(q);
        }
        if let Some(f) = &self.fragment {
            s.push('#');
            s.push_str(f);
        }
        s
    }

    /// `location.hash`: `#frag`, or empty.
    pub fn hash(&self) -> String {
        match self.fragment.as_deref() {
            Some(f) if !f.is_empty() => format!("#{f}"),
            _ => String::new(),
        }
    }

    /// Drops the query parameters `drop` says yes to; the rest is re-serialised as
    /// `application/x-www-form-urlencoded` (as `URLSearchParams` does), nothing when none match.
    pub fn delete_params(&mut self, drop: impl Fn(&str) -> bool) {
        let Some(q) = &self.query else { return };
        let pairs: Vec<(String, String)> = q
            .split('&')
            .filter(|p| !p.is_empty())
            .map(|p| {
                let (k, v) = p.split_once('=').unwrap_or((p, ""));
                (form_decode(k), form_decode(v))
            })
            .collect();
        if !pairs.iter().any(|(k, _)| drop(k)) {
            return;
        }
        let kept: Vec<String> = pairs
            .iter()
            .filter(|(k, _)| !drop(k))
            .map(|(k, v)| format!("{}={}", form_encode(k), form_encode(v)))
            .collect();
        self.query = (!kept.is_empty()).then(|| kept.join("&"));
    }
}

fn form_decode(s: &str) -> String {
    let b = s.replace('+', " ");
    let bytes = b.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(v) = u8::from_str_radix(hex, 16)
        {
            out.push(v);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn form_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'*' | b'-' | b'.' | b'_' => out.push(b as char),
            b' ' => out.push('+'),
            b if b.is_ascii_alphanumeric() => out.push(b as char),
            b => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// `owner/repo#number`, owner and repo lowercased — GitHub treats them case-insensitively.
pub fn github_key(owner: &str, repo: &str, number: u64) -> String {
    format!("{}/{}#{number}", owner.to_lowercase(), repo.to_lowercase())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GithubRef {
    /// `github-pr` or `github-issue`.
    pub kind: &'static str,
    pub owner: String,
    pub repo: String,
    pub number: u64,
    pub key: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ItemRef {
    Github(GithubRef),
    Link { host: String },
}

impl ItemRef {
    pub fn kind(&self) -> &'static str {
        match self {
            ItemRef::Github(g) => g.kind,
            ItemRef::Link { .. } => "link",
        }
    }
}

fn parse_safe(url: &str) -> Option<Url> {
    to_safe_url(url)?;
    Url::parse(url)
}

pub fn is_safe_url(url: &str) -> bool {
    parse_safe(url).is_some()
}

fn github_ref_of(url: &Url) -> Option<GithubRef> {
    static PATH: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^/([^/]+)/([^/]+)/(pull|issues)/([0-9]+)(/|$)").expect("re"));
    if !GITHUB_HOSTS.contains(&url.host.as_str()) {
        return None;
    }
    let m = PATH.captures(&url.path)?;
    let number: u64 = m[4].parse().ok()?;
    Some(GithubRef {
        kind: if &m[3] == "pull" {
            "github-pr"
        } else {
            "github-issue"
        },
        owner: m[1].to_lowercase(),
        repo: m[2].to_lowercase(),
        number,
        key: github_key(&m[1], &m[2], number),
    })
}

/// What a URL points at, or `None` when it is unsafe or not a URL.
pub fn item_ref_of(url: &str) -> Option<ItemRef> {
    let parsed = parse_safe(url)?;
    Some(match github_ref_of(&parsed) {
        Some(g) => ItemRef::Github(g),
        None => ItemRef::Link { host: parsed.host },
    })
}

/// Hash-routed apps keep the page identity in the fragment; plain anchors are scroll positions.
fn is_route_fragment(hash: &str) -> bool {
    hash.starts_with("#!") || hash.contains('/')
}

fn is_tracking(name: &str) -> bool {
    name.starts_with("utm_") || TRACKING_PARAMS.contains(&name)
}

/// The canonical spelling of an item's URL; unsafe URLs come back unchanged.
pub fn normalize_item_url(url: &str) -> String {
    let Some(mut parsed) = parse_safe(url) else {
        return url.to_string();
    };
    if let Some(g) = github_ref_of(&parsed) {
        let kind = if g.kind == "github-pr" {
            "pull"
        } else {
            "issues"
        };
        return format!(
            "https://github.com/{}/{}/{kind}/{}",
            g.owner, g.repo, g.number
        );
    }
    let route = is_route_fragment(&parsed.hash());
    if !route {
        parsed.fragment = None;
    }
    parsed.delete_params(is_tracking);
    // A hash-routed app is mounted at its exact path, so it is left as the app serves it.
    if !route && parsed.path.len() > 1 && parsed.path.ends_with('/') {
        parsed.path.pop();
    }
    parsed.href()
}

// --- File --------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct StreamItem {
    pub id: String,
    pub url: String,
    pub title: String,
    pub added_at: String,
    pub labels: Vec<String>,
    pub done_at: Option<String>,
    /// Keys this version does not know; written back unchanged.
    pub extra: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Stream {
    pub id: String,
    pub name: String,
    pub created_at: String,
    pub items: Vec<StreamItem>,
    /// Entries that failed validation; kept so a newer writer's data is never dropped.
    pub invalid_items: Vec<Value>,
    pub extra: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StreamsFile {
    pub version: u8,
    pub updated_at: String,
    pub streams: Vec<Stream>,
    pub invalid_streams: Vec<Value>,
    pub extra: Map<String, Value>,
}

const ITEM_KEYS: [&str; 6] = ["id", "url", "title", "addedAt", "labels", "doneAt"];
const STREAM_KEYS: [&str; 4] = ["id", "name", "createdAt", "items"];
const FILE_KEYS: [&str; 3] = ["version", "updatedAt", "streams"];

fn without(rec: &Map<String, Value>, known: &[&str]) -> Map<String, Value> {
    rec.iter()
        .filter(|(k, _)| !known.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

fn string(rec: &Map<String, Value>, key: &str) -> Option<String> {
    rec.get(key).and_then(Value::as_str).map(str::to_string)
}

fn to_item(raw: &Value) -> Option<StreamItem> {
    let rec = raw.as_object()?;
    let id = string(rec, "id")?;
    let url = string(rec, "url").filter(|u| is_safe_url(u))?;
    let title = string(rec, "title")?;
    let added_at = string(rec, "addedAt")?;
    let labels = rec
        .get("labels")?
        .as_array()?
        .iter()
        .map(|l| l.as_str().map(str::to_string))
        .collect::<Option<Vec<_>>>()?;
    let done_at = match rec.get("doneAt") {
        None => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => return None,
    };
    Some(StreamItem {
        id,
        url,
        title,
        added_at,
        labels,
        done_at,
        extra: without(rec, &ITEM_KEYS),
    })
}

fn to_stream(raw: &Value) -> Option<Stream> {
    let rec = raw.as_object()?;
    let id = string(rec, "id")?;
    let name = string(rec, "name")?;
    let created_at = string(rec, "createdAt")?;
    let raw_items = rec.get("items")?.as_array()?;
    let mut items = Vec::new();
    let mut invalid_items = Vec::new();
    for entry in raw_items {
        match to_item(entry) {
            Some(i) => items.push(i),
            None => invalid_items.push(entry.clone()),
        }
    }
    Some(Stream {
        id,
        name,
        created_at,
        items,
        invalid_items,
        extra: without(rec, &STREAM_KEYS),
    })
}

/// JS `String(value)` for the version message.
fn js_string(v: Option<&Value>) -> String {
    match v {
        None => "undefined".into(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Object(_)) => "[object Object]".into(),
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| js_string(Some(x)))
            .collect::<Vec<_>>()
            .join(","),
        Some(other) => other.to_string(),
    }
}

/// A different version, or missing/mistyped known fields, is reported (`Err(message)`), never
/// "repaired": a write would replace what a newer writer put there.
pub fn parse_streams(content: &str) -> Result<StreamsFile, String> {
    let Ok(raw) = serde_json::from_str::<Value>(content) else {
        return Err(format!("{STREAMS_PATH} is not valid JSON"));
    };
    let Some(rec) = raw.as_object() else {
        return Err(format!("{STREAMS_PATH} is not a JSON object"));
    };
    if rec.get("version").and_then(Value::as_f64) != Some(1.0) {
        return Err(format!(
            "{STREAMS_PATH} has version {}; this extension reads version 1",
            js_string(rec.get("version"))
        ));
    }
    let Some(raw_streams) = rec.get("streams").and_then(Value::as_array) else {
        return Err(format!("{STREAMS_PATH} is missing a \"streams\" array"));
    };
    let Some(updated_at) = string(rec, "updatedAt") else {
        return Err(format!("{STREAMS_PATH} is missing \"updatedAt\""));
    };
    let mut streams = Vec::new();
    let mut invalid_streams = Vec::new();
    for entry in raw_streams {
        match to_stream(entry) {
            Some(s) => streams.push(s),
            None => invalid_streams.push(entry.clone()),
        }
    }
    Ok(StreamsFile {
        version: 1,
        updated_at,
        streams,
        invalid_streams,
        extra: without(rec, &FILE_KEYS),
    })
}

/// A JSON value whose object keys keep the order they are pushed in.
enum Ov {
    Obj(Vec<(String, Ov)>),
    Arr(Vec<Ov>),
    Val(Value),
}

impl Ov {
    fn write(&self, out: &mut String, depth: usize) {
        let pad = "  ".repeat(depth + 1);
        match self {
            Ov::Val(v) => {
                let s = serde_json::to_string_pretty(v).unwrap_or_default();
                out.push_str(&s.replace('\n', &format!("\n{}", "  ".repeat(depth))));
            }
            Ov::Obj(f) if f.is_empty() => out.push_str("{}"),
            Ov::Arr(a) if a.is_empty() => out.push_str("[]"),
            Ov::Obj(fields) => {
                out.push_str("{\n");
                for (i, (k, v)) in fields.iter().enumerate() {
                    out.push_str(&pad);
                    out.push_str(&serde_json::to_string(k).unwrap_or_default());
                    out.push_str(": ");
                    v.write(out, depth + 1);
                    out.push_str(if i + 1 < fields.len() { ",\n" } else { "\n" });
                }
                out.push_str(&"  ".repeat(depth));
                out.push('}');
            }
            Ov::Arr(items) => {
                out.push_str("[\n");
                for (i, v) in items.iter().enumerate() {
                    out.push_str(&pad);
                    v.write(out, depth + 1);
                    out.push_str(if i + 1 < items.len() { ",\n" } else { "\n" });
                }
                out.push_str(&"  ".repeat(depth));
                out.push(']');
            }
        }
    }
}

fn s(v: &str) -> Ov {
    Ov::Val(Value::String(v.to_string()))
}

fn extra_fields(extra: &Map<String, Value>, known: &[&str]) -> Vec<(String, Ov)> {
    extra
        .iter()
        .filter(|(k, _)| !known.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), Ov::Val(v.clone())))
        .collect()
}

fn item_out(i: &StreamItem) -> Ov {
    let mut f = vec![
        ("id".to_string(), s(&i.id)),
        ("url".into(), s(&i.url)),
        ("title".into(), s(&i.title)),
        ("addedAt".into(), s(&i.added_at)),
        ("labels".into(), Ov::Val(Value::from(i.labels.clone()))),
    ];
    if let Some(d) = &i.done_at {
        f.push(("doneAt".into(), s(d)));
    }
    f.extend(extra_fields(&i.extra, &ITEM_KEYS));
    Ov::Obj(f)
}

fn stream_out(st: &Stream) -> Ov {
    let mut items: Vec<Ov> = st.items.iter().map(item_out).collect();
    items.extend(st.invalid_items.iter().map(|v| Ov::Val(v.clone())));
    let mut f = vec![
        ("id".to_string(), s(&st.id)),
        ("name".into(), s(&st.name)),
        ("createdAt".into(), s(&st.created_at)),
        ("items".into(), Ov::Arr(items)),
    ];
    f.extend(extra_fields(&st.extra, &STREAM_KEYS));
    Ov::Obj(f)
}

/// `JSON.stringify(…, null, 2)` plus a newline.
pub fn serialize_streams(file: &StreamsFile) -> String {
    let mut streams: Vec<Ov> = file.streams.iter().map(stream_out).collect();
    streams.extend(file.invalid_streams.iter().map(|v| Ov::Val(v.clone())));
    let mut f = vec![
        ("version".to_string(), Ov::Val(Value::from(file.version))),
        ("updatedAt".into(), s(&file.updated_at)),
        ("streams".into(), Ov::Arr(streams)),
    ];
    f.extend(extra_fields(&file.extra, &FILE_KEYS));
    let mut out = String::new();
    Ov::Obj(f).write(&mut out, 0);
    out.push('\n');
    out
}

pub fn empty_streams(now: &str) -> StreamsFile {
    StreamsFile {
        version: 1,
        updated_at: now.to_string(),
        streams: Vec::new(),
        invalid_streams: Vec::new(),
        extra: Map::new(),
    }
}

fn random_suffix() -> String {
    let mut b = [0u8; 8];
    let _ = getrandom::fill(&mut b);
    b.iter()
        .map(|x| char::from_digit(u32::from(x % 36), 36).unwrap_or('0'))
        .collect()
}

pub fn new_stream_id() -> String {
    format!("st_{}", random_suffix())
}

pub fn new_item_id() -> String {
    format!("it_{}", random_suffix())
}

/// Every label across streams, unique and sorted.
pub fn stream_labels(file: &StreamsFile) -> Vec<String> {
    let mut v: Vec<String> = file
        .streams
        .iter()
        .flat_map(|st| st.items.iter().flat_map(|i| i.labels.iter().cloned()))
        .collect();
    v.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()).then(a.cmp(b)));
    v.dedup();
    v
}

/// The item whose url is `url` in any spelling.
pub fn find_item_by_url<'a>(
    file: &'a StreamsFile,
    url: &str,
) -> Option<(&'a Stream, &'a StreamItem)> {
    let wanted = normalize_item_url(url);
    file.streams.iter().find_map(|st| {
        st.items
            .iter()
            .find(|i| normalize_item_url(&i.url) == wanted)
            .map(|i| (st, i))
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn gh(url: &str) -> GithubRef {
        match item_ref_of(url) {
            Some(ItemRef::Github(g)) => g,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn item_ref_reads_prs_and_issues_with_any_suffix() {
        assert_eq!(
            gh("https://github.com/acme/api/pull/412/files"),
            GithubRef {
                kind: "github-pr",
                owner: "acme".into(),
                repo: "api".into(),
                number: 412,
                key: "acme/api#412".into(),
            }
        );
        assert_eq!(
            gh("https://github.com/acme/api/issues/7#issuecomment-1").kind,
            "github-issue"
        );
    }

    #[test]
    fn item_ref_treats_other_pages_as_links() {
        for (url, host) in [
            (
                "https://acme.slack.com/archives/C04/p1728896",
                "acme.slack.com",
            ),
            ("https://claude.ai/code/session_01", "claude.ai"),
            ("https://github.com/acme/api", "github.com"),
        ] {
            assert_eq!(item_ref_of(url), Some(ItemRef::Link { host: host.into() }));
        }
    }

    #[test]
    fn item_ref_refuses_javascript_file_and_garbage() {
        for url in ["javascript:alert(1)", "file:///etc/passwd", "not a url"] {
            assert_eq!(item_ref_of(url), None, "{url}");
        }
    }

    #[test]
    fn is_safe_url_accepts_only_http_and_https() {
        assert!(is_safe_url("https://example.com"));
        assert!(is_safe_url("http://example.com"));
        assert!(!is_safe_url("javascript:alert(1)"));
    }

    #[test]
    fn normalizes_every_spelling_of_one_pr_to_the_same_key() {
        for u in [
            "https://github.com/acme/api/pull/12",
            "https://github.com/acme/api/pull/12/",
            "https://github.com/acme/api/pull/12/files",
            "https://github.com/acme/api/pull/12#discussion_r1",
            "https://github.com/acme/api/pull/12?w=1",
            "https://www.github.com/Acme/API/pull/12",
        ] {
            assert_eq!(
                normalize_item_url(u),
                "https://github.com/acme/api/pull/12",
                "{u}"
            );
        }
    }

    #[test]
    fn drops_fragment_tracking_parameters_and_a_trailing_slash() {
        assert_eq!(
            normalize_item_url("https://example.com/a/?utm_source=x&id=3&fbclid=y#top"),
            "https://example.com/a?id=3"
        );
        assert_eq!(
            normalize_item_url("https://example.com/?utm_source=x"),
            "https://example.com/"
        );
    }

    #[test]
    fn keeps_route_like_fragments_so_hash_routed_pages_stay_distinct() {
        for u in [
            "https://mail.google.com/mail/u/0/#inbox/FMfcgzQ1",
            "https://mail.google.com/mail/u/0/#inbox/FMfcgzQ2",
            "https://app.example.com/#!/board/7",
        ] {
            assert_eq!(normalize_item_url(u), u);
        }
    }

    #[test]
    fn still_drops_plain_anchors() {
        assert_eq!(
            normalize_item_url("https://example.com/docs#section-2"),
            "https://example.com/docs"
        );
    }

    #[test]
    fn keeps_slack_thread_parameters() {
        let u = "https://acme.slack.com/archives/C04/p1728896?thread_ts=1728896.1&cid=C04";
        assert_eq!(normalize_item_url(u), u);
    }

    #[test]
    fn returns_unsafe_urls_unchanged() {
        assert_eq!(
            normalize_item_url("javascript:alert(1)"),
            "javascript:alert(1)"
        );
    }

    #[test]
    fn url_href_follows_new_url() {
        let h = |u: &str| Url::parse(u).unwrap().href();
        assert_eq!(h("HTTPS://Example.COM:443"), "https://example.com/");
        assert_eq!(
            h("http://example.com:8080/a/./b/../c"),
            "http://example.com:8080/a/c"
        );
        assert_eq!(
            h("https://e.com/a b?q=a b#f g"),
            "https://e.com/a%20b?q=a%20b#f%20g"
        );
        assert_eq!(h("https://e.com/ü"), "https://e.com/%C3%BC");
        assert_eq!(h("https://u:p@e.com/x"), "https://u:p@e.com/x");
        assert_eq!(h("https://e.com?a=1"), "https://e.com/?a=1");
        assert!(Url::parse("ftp://e.com").is_none());
        assert!(Url::parse("https://").is_none());
    }

    fn file_text() -> String {
        json!({
            "version": 1,
            "updatedAt": "T",
            "future": 1,
            "streams": [
                {"id":"st_a","name":"A","createdAt":"T","color":"red","items":[
                    {"id":"it_1","url":"javascript:alert(1)","title":"x","addedAt":"T","labels":[]},
                    {"id":"it_2","url":"https://x.dev","title":"y","addedAt":"T","labels":[],"pinnedBy":"me"}
                ]},
                {"name":"no id"}
            ]
        })
        .to_string()
    }

    #[test]
    fn round_trips_the_canonical_layout() {
        let text = "{\n  \"version\": 1,\n  \"updatedAt\": \"2026-11-02T10:00:00.000Z\",\n  \"streams\": [\n    {\n      \"id\": \"st_abc12345\",\n      \"name\": \"Review\",\n      \"createdAt\": \"2026-11-01T08:00:00.000Z\",\n      \"items\": [\n        {\n          \"id\": \"it_1\",\n          \"url\": \"https://github.com/acme/api/pull/412\",\n          \"title\": \"Fix \\\"x\\\"\",\n          \"addedAt\": \"2026-11-01T08:00:00.000Z\",\n          \"labels\": [\n            \"review\",\n            \"api\"\n          ],\n          \"doneAt\": \"2026-11-02T09:00:00.000Z\"\n        }\n      ]\n    },\n    {\n      \"id\": \"st_empty000\",\n      \"name\": \"Empty\",\n      \"createdAt\": \"T\",\n      \"items\": []\n    }\n  ]\n}\n";
        let f = parse_streams(text).unwrap();
        assert_eq!(f.streams[0].items[0].labels, ["review", "api"]);
        assert_eq!(serialize_streams(&f), text);
    }

    #[test]
    fn keeps_unknown_fields_and_invalid_entries() {
        let f = parse_streams(&file_text()).unwrap();
        let ids: Vec<_> = f.streams[0].items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["it_2"]);
        let again: Value = serde_json::from_str(&serialize_streams(&f)).unwrap();
        assert_eq!(again["future"], 1);
        assert_eq!(again["streams"][0]["color"], "red");
        assert_eq!(again["streams"][0]["items"].as_array().unwrap().len(), 2);
        assert_eq!(again["streams"][0]["items"][0]["pinnedBy"], "me");
        assert_eq!(again["streams"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn reports_invalid_json_and_a_wrong_version_instead_of_repairing_them() {
        assert_eq!(
            parse_streams("{ nope"),
            Err(".kh/browser.streams.json is not valid JSON".into())
        );
        assert_eq!(
            parse_streams(r#"{"version":2,"streams":[]}"#),
            Err(".kh/browser.streams.json has version 2; this extension reads version 1".into())
        );
        assert!(
            parse_streams("[]")
                .unwrap_err()
                .contains("not a JSON object")
        );
    }

    #[test]
    fn makes_ids_with_the_right_prefixes() {
        let ok = |id: &str, p: &str| {
            id.strip_prefix(p).is_some_and(|r| {
                r.len() == 8
                    && r.chars()
                        .all(|c| c.is_ascii_digit() || c.is_ascii_lowercase())
            })
        };
        assert!(ok(&new_stream_id(), "st_"));
        assert!(ok(&new_item_id(), "it_"));
    }

    #[test]
    fn keeps_the_rejected_entries_verbatim_after_the_valid_ones() {
        let bad = vec![
            json!({"id":"it_bad1","url":"javascript:alert(1)","title":"x","addedAt":"T","labels":[]}),
            json!({"id":"it_bad2","url":"https://x.dev","title":"x","addedAt":"T","labels":[1]}),
            json!({"id":"it_bad3","url":"https://x.dev","title":"x","addedAt":"T","labels":[],"doneAt":5}),
            json!({"id":"it_bad4","url":"https://x.dev","title":7,"addedAt":"T","labels":[]}),
        ];
        let good =
            json!({"id":"it_ok","url":"https://x.dev","title":"y","addedAt":"T","labels":[]});
        let bad_streams = vec![
            json!({"id":"st_noitems","name":"N","createdAt":"T"}),
            json!({"id":"st_name","name":5,"createdAt":"T","items":[]}),
            json!({"id":"st_created","name":"N","createdAt":{"a":1},"items":[]}),
            json!({"name":"no id","createdAt":"T","items":[]}),
            json!("junk"),
        ];
        let mut streams = vec![json!({"id":"st_a","name":"A","createdAt":"T",
            "items":[bad[0], good, bad[1], bad[2], bad[3]]})];
        streams.extend(bad_streams.clone());
        let text = json!({"version":1,"updatedAt":"T","streams":streams}).to_string();
        let f = parse_streams(&text).unwrap();
        assert_eq!(f.streams.len(), 1);
        assert_eq!(f.streams[0].id, "st_a");
        assert_eq!(f.invalid_streams, bad_streams);
        assert_eq!(f.streams[0].invalid_items, bad);
        let again: Value = serde_json::from_str(&serialize_streams(&f)).unwrap();
        let mut want = vec![good];
        want.extend(bad);
        assert_eq!(again["streams"][0]["items"], Value::Array(want));
        assert_eq!(again["streams"].as_array().unwrap()[1..], bad_streams[..]);
    }

    #[test]
    fn refuses_a_file_without_a_streams_array_or_an_updated_at() {
        assert_eq!(
            parse_streams(r#"{"version":1,"updatedAt":"T"}"#),
            Err(".kh/browser.streams.json is missing a \"streams\" array".into())
        );
        assert!(parse_streams(r#"{"version":1,"updatedAt":"T","streams":{"a":1}}"#).is_err());
        assert_eq!(
            parse_streams(r#"{"version":1,"updatedAt":3,"streams":[]}"#),
            Err(".kh/browser.streams.json is missing \"updatedAt\"".into())
        );
    }

    #[test]
    fn builds_an_empty_file() {
        let f = empty_streams("T");
        assert_eq!(f.version, 1);
        assert_eq!(f.updated_at, "T");
        assert!(f.streams.is_empty() && f.invalid_streams.is_empty() && f.extra.is_empty());
        assert_eq!(
            serialize_streams(&f),
            "{\n  \"version\": 1,\n  \"updatedAt\": \"T\",\n  \"streams\": []\n}\n"
        );
    }

    fn base() -> StreamsFile {
        let text = json!({"version":1,"updatedAt":"T","streams":[
            {"id":"st_a","name":"A","createdAt":"T","items":[
                {"id":"it_1","url":"https://github.com/acme/api/pull/1","title":"t","addedAt":"T","labels":["b","x"]}]},
            {"id":"st_b","name":"B","createdAt":"T","items":[
                {"id":"it_2","url":"https://x.dev/2","title":"t","addedAt":"T","labels":[" a ","b"]}]}
        ]})
        .to_string();
        parse_streams(&text).unwrap()
    }

    #[test]
    fn lists_labels_across_streams_sorted_and_unique() {
        let mut f = base();
        f.streams[1].items[0].labels = vec!["a".into(), "b".into(), "x".into()];
        assert_eq!(stream_labels(&f), ["a", "b", "x"]);
    }

    #[test]
    fn finds_an_item_by_any_spelling_of_its_url() {
        let f = base();
        let (st, _) = find_item_by_url(&f, "https://github.com/acme/api/pull/1/files").unwrap();
        assert_eq!(st.id, "st_a");
        assert!(find_item_by_url(&f, "https://x.dev/none").is_none());
    }
}
