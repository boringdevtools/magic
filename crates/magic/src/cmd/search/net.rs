//! HTTP for the engines and the pages: short limits, and no page of this computer or its network.

use super::html;
use serde_json::{Value as Json, json};
use std::io::Read;
use std::net::{IpAddr, ToSocketAddrs};
use std::time::Duration;

/// A page that is larger is cut.
const MOST: u64 = 4 * 1024 * 1024;
const MOST_TEXT: usize = 300_000;
const HOPS: usize = 6;

pub struct Reply {
    pub status: u16,
    pub session: Option<String>,
    pub body: String,
}

fn agent(limit: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(limit))
        .max_redirects(0)
        .max_redirects_will_error(false)
        .user_agent(concat!("magic-search/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

/// What went wrong, without the address: it may be long, and the caller names the engine.
fn why(e: &ureq::Error) -> String {
    match e {
        ureq::Error::Timeout(_) => "no answer in time".into(),
        ureq::Error::HostNotFound => "no such host".into(),
        e => e.to_string(),
    }
}

/// An error never holds a header, so no key gets out.
pub fn post(
    url: &str,
    headers: &[(&str, &str)],
    body: &Json,
    limit: Duration,
) -> Result<Reply, String> {
    let mut req = agent(limit)
        .post(url)
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream");
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let mut res = req.send(body.to_string()).map_err(|e| why(&e))?;
    let session = res
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(Into::into);
    Ok(Reply {
        status: res.status().as_u16(),
        session,
        body: res.body_mut().read_to_string().map_err(|e| why(&e))?,
    })
}

pub fn get(url: &str, limit: Duration) -> Result<String, String> {
    let mut res = agent(limit)
        .get(url)
        .header("accept", "application/json, application/atom+xml")
        .call()
        .map_err(|e| why(&e))?;
    let status = res.status().as_u16();
    let body = res.body_mut().read_to_string().map_err(|e| why(&e))?;
    match status {
        200..=299 => Ok(body),
        n => Err(refused(n)),
    }
}

/// In words that help.
pub fn refused(status: u16) -> String {
    match status {
        401 => "the key is not accepted".into(),
        402 | 432 | 433 => "the credits are used up".into(),
        403 => "refused".into(),
        404 | 410 => "there is no such page".into(),
        429 => "its limit is reached".into(),
        n => format!("answered with {n}"),
    }
}

/// The JSON of a plain answer, or of the last `data:` of a stream.
pub fn message(body: &str) -> Option<Json> {
    if let Ok(v) = serde_json::from_str(body) {
        return Some(v);
    }
    body.lines()
        .filter_map(|l| serde_json::from_str::<Json>(l.strip_prefix("data:")?.trim()).ok())
        .rfind(|v| v["id"].is_number())
}

/// Calls one tool of an MCP server; its text.
pub fn tool(
    url: &str,
    headers: &[(&str, &str)],
    name: &str,
    args: Json,
    limit: Duration,
) -> Result<String, String> {
    let ok = |r: Reply| match r.status {
        200..=299 => Ok(r),
        n => Err(refused(n)),
    };
    let hello = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "capabilities": {},
        "clientInfo": {"name": "magic-search", "version": env!("CARGO_PKG_VERSION")}}});
    let session = ok(post(url, headers, &hello, limit)?)?.session;
    let mut headers = headers.to_vec();
    headers.push(("mcp-protocol-version", "2025-06-18"));
    if let Some(s) = &session {
        headers.push(("mcp-session-id", s));
    }
    let there = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    _ = post(url, &headers, &there, limit)?;
    let call = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": name, "arguments": args}});
    let reply = ok(post(url, &headers, &call, limit)?)?;
    let v = message(&reply.body).ok_or("answered with something else")?;
    if let Some(e) = v["error"]["message"].as_str() {
        return Err(short(e));
    }
    let text: Vec<&str> = v["result"]["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c["text"].as_str())
        .collect();
    let text = text.join("\n");
    if v["result"]["isError"] == true {
        return Err(short(&text));
    }
    Ok(text)
}

/// The first line, or what it is about.
pub fn short(text: &str) -> String {
    let small = text.to_lowercase();
    if [
        "rate limit",
        "rate_limit",
        "daily limit",
        "too many requests",
    ]
    .iter()
    .any(|w| small.contains(w))
    {
        return "its limit without an account is reached".into();
    }
    let line = text.lines().map(str::trim).find(|l| !l.is_empty());
    line.unwrap_or("failed").chars().take(120).collect()
}

fn private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => {
            let [x, y, ..] = a.octets();
            a.is_private()
                || a.is_loopback()
                || a.is_link_local()
                || a.is_unspecified()
                || a.is_broadcast()
                || a.is_multicast()
                || (x == 100 && (64..128).contains(&y))
                || x == 0
        }
        IpAddr::V6(a) => {
            if let Some(v4) = a.to_ipv4_mapped() {
                return private(v4.into());
            }
            let first = a.segments()[0];
            a.is_loopback()
                || a.is_unspecified()
                || a.is_multicast()
                || first & 0xfe00 == 0xfc00
                || first & 0xffc0 == 0xfe80
        }
    }
}

/// A page on the internet. What an engine or a page names must not reach the router, a printer or
/// a server on this computer.
fn public(url: &str) -> Result<(), String> {
    let uri: ureq::http::Uri = url.parse().map_err(|_| "no address of a page")?;
    if !matches!(uri.scheme_str(), Some("http" | "https")) {
        return Err("no address of a page".into());
    }
    if std::env::var_os("MAGIC_SEARCH_ALLOW_LOCAL").is_some() {
        return Ok(());
    }
    let host = uri.host().unwrap_or_default();
    let bare = host.trim_matches(['[', ']']);
    let away = Err("not on the internet".to_owned());
    if let Ok(ip) = bare.parse::<IpAddr>() {
        return if private(ip) { away } else { Ok(()) };
    }
    if !host.contains('.') || host.ends_with(".local") || host.ends_with(".internal") {
        return away;
    }
    // With a proxy the names are looked up there.
    let proxy = ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"];
    if proxy.iter().any(|p| std::env::var_os(p).is_some()) {
        return Ok(());
    }
    let port = uri.port_u16().unwrap_or(443);
    match (host, port).to_socket_addrs() {
        Ok(mut all) => {
            if all.any(|a| private(a.ip())) {
                away
            } else {
                Ok(())
            }
        }
        Err(_) => Err("no such host".into()),
    }
}

#[derive(Debug)]
pub struct Page {
    pub title: String,
    pub text: String,
}

/// `next` as seen from `url`.
fn join(url: &str, next: &str) -> String {
    if next.contains("://") {
        return next.to_owned();
    }
    let (scheme, rest) = url.split_once("://").unwrap_or(("https", url));
    if let Some(r) = next.strip_prefix("//") {
        return format!("{scheme}://{r}");
    }
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if next.starts_with('/') {
        return format!("{scheme}://{host}{next}");
    }
    let path = rest.split(['?', '#']).next().unwrap_or_default();
    let dir = path.rsplit_once('/').map_or(host, |(d, _)| d);
    format!("{scheme}://{dir}/{next}")
}

/// Reads a page: HTML, plain text or PDF.
pub fn page(url: &str, limit: Duration) -> Result<Page, String> {
    let agent = agent(limit);
    let mut url = url.split('#').next().unwrap_or_default().to_owned();
    for _ in 0..HOPS {
        public(&url)?;
        let mut res = agent
            .get(&url)
            .header(
                "accept",
                "text/html, text/plain, application/pdf, */*;q=0.5",
            )
            .header("accept-language", "en, de;q=0.8, *;q=0.5")
            .call()
            .map_err(|e| why(&e))?;
        let header = |name: &str| {
            let v = res.headers().get(name)?;
            v.to_str().ok().map(str::to_owned)
        };
        let status = res.status().as_u16();
        if let (300..=399, Some(next)) = (status, header("location")) {
            url = join(&url, &next);
            continue;
        }
        if !(200..=299).contains(&status) {
            return Err(refused(status));
        }
        let kind = header("content-type").unwrap_or_default().to_lowercase();
        let mut bytes = Vec::new();
        res.body_mut()
            .as_reader()
            .take(MOST)
            .read_to_end(&mut bytes)
            .map_err(|_| "it broke off")?;
        return read(&bytes, &kind);
    }
    Err("it leads in circles".into())
}

fn read(bytes: &[u8], kind: &str) -> Result<Page, String> {
    let (title, text) = if bytes.starts_with(b"%PDF") {
        (String::new(), pdf(bytes)?)
    } else if kind.contains("html") || kind.contains("xml") || kind.is_empty() {
        html::page(&html::decode(bytes, kind))
    } else if kind.starts_with("text/") || kind.contains("json") {
        (String::new(), html::decode(bytes, kind))
    } else {
        return Err("neither a page nor a PDF".into());
    };
    if text.trim().chars().count() < 40 {
        return Err("it has no text without a browser".into());
    }
    Ok(Page {
        title,
        text: text.chars().take(MOST_TEXT).collect(),
    })
}

fn pdf(bytes: &[u8]) -> Result<String, String> {
    if !crate::cmd::common::have("pdftotext") {
        return Err("a PDF, and pdftotext is not installed (poppler-utils)".into());
    }
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let file = dir.path().join("a.pdf");
    std::fs::write(&file, bytes).map_err(|e| e.to_string())?;
    let out = std::process::Command::new("pdftotext")
        .args(["-q", "-l", "200", "-nopgbrk"])
        .args([&file, std::path::Path::new("-")])
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err("a PDF that cannot be read".into());
    }
    Ok(html::tidy(&String::from_utf8_lossy(&out.stdout)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_of_the_own_network() {
        for url in [
            "http://127.0.0.1/x",
            "http://192.168.1.1",
            "http://[::1]:80/",
            "http://[::ffff:10.0.0.1]/",
            "http://169.254.169.254/latest",
            "http://100.100.1.1",
            "http://localhost:8080",
            "http://router.local/",
            "file:///etc/passwd",
            "ftp://a.com",
            "x",
        ] {
            assert!(public(url).is_err(), "{url}");
        }
        assert!(public("https://1.1.1.1/").is_ok());
    }

    #[test]
    fn where_a_page_leads() {
        let at = "https://a.com/x/y?z=1/2";
        assert_eq!(join(at, "/b"), "https://a.com/b");
        assert_eq!(join(at, "b"), "https://a.com/x/b");
        assert_eq!(join(at, "//c.com/b"), "https://c.com/b");
        assert_eq!(join(at, "http://c.com"), "http://c.com");
        assert_eq!(join("https://a.com", "b"), "https://a.com/b");
    }

    #[test]
    fn answers_of_a_tool() {
        let stream =
            "event: message\ndata: {\"method\":\"x\"}\n\ndata: {\"id\":2,\"result\":{}}\n\n";
        assert_eq!(message(stream).unwrap()["id"], 2);
        assert!(message("<html>").is_none());
        assert_eq!(
            short("You've hit Exa's free MCP rate limit."),
            "its limit without an account is reached"
        );
        assert_eq!(short("\n bad\nx"), "bad");
    }

    #[test]
    fn what_can_be_read() {
        assert!(read(b"\x89PNG", "image/png").is_err());
        assert!(read(b"<p>short", "text/html").is_err());
        let long = "Some plain text that is long enough to be read.";
        assert_eq!(read(long.as_bytes(), "text/plain").unwrap().text, long);
    }
}
