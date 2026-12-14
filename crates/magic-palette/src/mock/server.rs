//! In-process fake HTTP server for the palette mock mode (offline demo).
//!
//! Serves a fake GitHub repo (contents GET/PUT/DELETE with sha checks, directory listings,
//! `git/trees`, the git data endpoints `kh` writes use, ETag/304, `repos/{r}`), canned GET bodies,
//! a fake Claude usage endpoint (`claude:` canned keys, served under `/claude`) and a fake DeepL
//! (`POST /deepl/.../translate`, `.../usage`). One thread per connection, `Connection: close`;
//! the server stops when the [`Server`] is dropped. Adapted from palette-kaihuman's test fake.

use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

#[derive(Clone, Debug)]
struct Seen {
    method: String,
    /// Decoded path without the query.
    path: String,
    headers: HashMap<String, String>,
    body: String,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }
    fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.body).unwrap_or(serde_json::Value::Null)
    }
}

#[derive(Default)]
struct State {
    token: String,
    repo: String,
    files: BTreeMap<String, String>,
    canned: HashMap<String, String>,
    log: Vec<(String, String)>,
    head: String,
    head_tree: String,
    generation: u64,
    blobs: HashMap<String, String>,
    trees: HashMap<String, BTreeMap<String, String>>,
    /// commit sha -> (tree sha, parent sha)
    commits: HashMap<String, (String, String)>,
}

impl State {
    fn bump(&mut self) {
        self.generation += 1;
        self.head = format!("c{}", self.generation);
        self.head_tree = format!("t{}", self.generation);
    }

    fn tree_files(&self, sha: &str) -> Option<BTreeMap<String, String>> {
        if sha == self.head_tree || sha == "HEAD" {
            return Some(self.files.clone());
        }
        self.trees.get(sha).cloned()
    }
}

/// A fake 40-hex blob id (stable for equal content within one build).
fn blob_sha(content: &str) -> String {
    let mut out = String::new();
    for seed in 0u64..3 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        seed.hash(&mut h);
        content.hash(&mut h);
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out.truncate(40);
    out
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("");
            if let Ok(v) = u8::from_str_radix(hex, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The mock server handle; dropping it stops the accept loop.
pub struct Server {
    addr: SocketAddr,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    /// Milliseconds every answer waits (script `latency`, for a loading-state screenshot).
    latency: Arc<std::sync::atomic::AtomicU64>,
}

impl Server {
    /// Binds `127.0.0.1:0`. `files` seed the repo `repo`; `canned` maps GET paths (no query) to
    /// 200 bodies, a `claude:` prefix serves the path under `/claude`.
    pub fn start(
        token: &str,
        repo: &str,
        files: impl IntoIterator<Item = (String, String)>,
        canned: Vec<(String, String)>,
    ) -> std::io::Result<Server> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        let mut st = State {
            token: token.into(),
            repo: repo.into(),
            head: "c0".into(),
            head_tree: "t0".into(),
            files: files.into_iter().collect(),
            ..State::default()
        };
        if !st.files.is_empty() {
            st.bump();
        }
        for (k, v) in canned {
            let key = match k.strip_prefix("claude:") {
                Some(p) => format!("/claude{p}"),
                None => k,
            };
            st.canned.insert(key, v);
        }
        let state = Arc::new(Mutex::new(st));
        let stop = Arc::new(AtomicBool::new(false));
        let (s2, stop2) = (state.clone(), stop.clone());
        let latency = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let lat2 = latency.clone();
        thread::spawn(move || {
            for conn in listener.incoming() {
                if stop2.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(conn) = conn else { continue };
                let s = s2.clone();
                let ms = lat2.load(Ordering::SeqCst);
                thread::spawn(move || {
                    if ms > 0 {
                        thread::sleep(std::time::Duration::from_millis(ms));
                    }
                    serve(conn, &s)
                });
            }
        });
        Ok(Server {
            addr,
            state,
            stop,
            latency,
        })
    }

    /// Delay every later answer by `ms` (0 = off).
    pub fn set_latency(&self, ms: u64) {
        self.latency.store(ms, Ordering::SeqCst);
    }

    /// `http://127.0.0.1:PORT`.
    pub fn base(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Current content of a repo file.
    pub fn file(&self, path: &str) -> Option<String> {
        self.state.lock().ok()?.files.get(path).cloned()
    }

    /// Every request seen so far: (method, decoded path).
    pub fn log(&self) -> Vec<(String, String)> {
        self.state.lock().map(|s| s.log.clone()).unwrap_or_default()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.addr);
    }
}

fn read_request(s: &mut TcpStream) -> Option<Seen> {
    let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(10)));
    let mut buf = vec![];
    let mut b = [0u8; 8192];
    let (head_end, len) = loop {
        let n = s.read(&mut b).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&b[..n]);
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..p]).to_lowercase();
            let len = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(0usize);
            break (p + 4, len);
        }
    };
    // Bodies here are small JSON/forms; a huge Content-Length is refused, never buffered.
    if len > 16 << 20 {
        return None;
    }
    while buf.len() < head_end.saturating_add(len) {
        let n = s.read(&mut b).ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&b[..n]);
    }
    let head = String::from_utf8_lossy(&buf[..head_end - 4]).into_owned();
    let mut lines = head.lines();
    let mut first = lines.next()?.split_whitespace();
    let method = first.next()?.to_string();
    let target = first.next()?.to_string();
    let raw_path = target.split_once('?').map_or(target.as_str(), |(p, _)| p);
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_lowercase(), v.trim().to_string()))
        .collect();
    Some(Seen {
        method,
        path: decode(raw_path),
        headers,
        body: String::from_utf8_lossy(&buf[head_end..]).into_owned(),
    })
}

fn respond(s: &mut TcpStream, status: u16, extra: &str, body: &str) {
    let _ = write!(
        s,
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n{body}",
        body.len()
    );
}

fn serve(mut s: TcpStream, state: &Arc<Mutex<State>>) {
    let Some(req) = read_request(&mut s) else {
        return;
    };
    let (status, extra, body) = {
        let Ok(mut st) = state.lock() else { return };
        st.log.push((req.method.clone(), req.path.clone()));
        answer(&mut st, &req)
    };
    respond(&mut s, status, &extra, &body);
}

fn not_found() -> (u16, String, String) {
    (404, String::new(), r#"{"message":"Not Found"}"#.into())
}

/// Form (`text=a&text=b&target_lang=DE`) or JSON body of a DeepL call.
fn deepl_input(req: &Seen) -> (String, String) {
    let ct = req.header("content-type").unwrap_or("");
    if ct.contains("json") || req.body.trim_start().starts_with('{') {
        let v = req.json();
        let text = match &v["text"] {
            serde_json::Value::Array(a) => a
                .iter()
                .filter_map(|t| t.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
            serde_json::Value::String(s) => s.clone(),
            _ => String::new(),
        };
        return (text, v["target_lang"].as_str().unwrap_or("EN").to_string());
    }
    let mut texts = vec![];
    let mut target = "EN".to_string();
    for kv in req.body.split('&') {
        let Some((k, v)) = kv.split_once('=') else {
            continue;
        };
        match k {
            "text" => texts.push(decode(v)),
            "target_lang" => target = decode(v),
            _ => {}
        }
    }
    (texts.join("\n"), target)
}

fn deepl_answer(req: &Seen) -> (u16, String, String) {
    let path = req.path.trim_end_matches('/');
    if path.ends_with("/usage") {
        let body = r#"{"character_count":1234,"character_limit":500000}"#;
        return (200, String::new(), body.into());
    }
    if path.ends_with("/translate") && req.method == "POST" {
        let (text, target) = deepl_input(req);
        let target = target.to_uppercase();
        let body = serde_json::json!({"translations": [{
            "detected_source_language": "EN",
            "text": format!("[{target}] {text}"),
        }]});
        return (200, String::new(), body.to_string());
    }
    not_found()
}

/// Fake Frankfurter `latest?base=EUR` (calc currency); fixed date, so the demo shows a stale note.
pub const RATES: &str = r#"{"amount":1.0,"base":"EUR","date":"2026-12-11","rates":{"CHF":0.94,"CZK":25.12,"GBP":0.84,"JPY":162.4,"PLN":4.27,"USD":1.08}}"#;

fn answer(st: &mut State, req: &Seen) -> (u16, String, String) {
    if req.method == "GET" && req.path == "/rates/latest" {
        return (200, String::new(), RATES.into());
    }
    if req.path == "/deepl" || req.path.starts_with("/deepl/") {
        return deepl_answer(req);
    }
    if req.path.starts_with("/claude/") {
        if req.method == "GET"
            && let Some(body) = st.canned.get(&req.path)
        {
            return (200, String::new(), body.clone());
        }
        return not_found();
    }
    if req.header("authorization") != Some(&format!("Bearer {}", st.token)) {
        return (
            401,
            String::new(),
            r#"{"message":"Bad credentials"}"#.into(),
        );
    }
    let repo_root = format!("/repos/{}", st.repo);
    let contents = format!("{repo_root}/contents/");
    if let Some(path) = req.path.strip_prefix(&contents) {
        let path = path.trim_end_matches('/').to_string();
        return contents_answer(st, req, &path);
    }
    if req.method == "GET" && req.path == format!("{repo_root}/contents") {
        return contents_answer(st, req, "");
    }
    if let Some(rest) = req.path.strip_prefix(&format!("{repo_root}/git/"))
        && let Some(a) = git_answer(st, req, rest)
    {
        return a;
    }
    if req.method == "GET" && req.path == format!("{repo_root}/git/trees/HEAD") {
        if st.files.is_empty() {
            return (
                409,
                String::new(),
                r#"{"message":"Git Repository is empty."}"#.into(),
            );
        }
        let mut dirs = std::collections::BTreeSet::new();
        let mut tree = vec![];
        for (p, c) in &st.files {
            let mut acc = String::new();
            for part in p.split('/').collect::<Vec<_>>().iter().rev().skip(1).rev() {
                if !acc.is_empty() {
                    acc.push('/');
                }
                acc.push_str(part);
                dirs.insert(acc.clone());
            }
            tree.push(
                serde_json::json!({"path": p, "type": "blob", "sha": blob_sha(c), "size": c.len()}),
            );
        }
        for d in dirs {
            tree.push(serde_json::json!({"path": d, "type": "tree"}));
        }
        let body = serde_json::json!({"sha": "head", "tree": tree, "truncated": false});
        return (200, String::new(), body.to_string());
    }
    if req.method == "GET" {
        if let Some(body) = st.canned.get(&req.path) {
            return (200, String::new(), body.clone());
        }
        if req.path == repo_root {
            let body = serde_json::json!({"full_name": st.repo, "private": true, "default_branch": "main"});
            return (200, String::new(), body.to_string());
        }
        if req.path.starts_with("/search/") {
            return (200, String::new(), r#"{"total_count":0,"items":[]}"#.into());
        }
        if req.path == "/user/repos" {
            return (200, String::new(), "[]".into());
        }
    }
    not_found()
}

fn contents_answer(st: &mut State, req: &Seen, path: &str) -> (u16, String, String) {
    let not_found = (404, String::new(), r#"{"message":"Not Found"}"#.to_string());
    match req.method.as_str() {
        "GET" => {
            if let Some(content) = st.files.get(path) {
                let sha = blob_sha(content);
                let etag = format!("\"{sha}\"");
                if req.header("if-none-match") == Some(etag.as_str()) {
                    return (304, format!("ETag: {etag}\r\n"), String::new());
                }
                let enc = STANDARD.encode(content.as_bytes());
                // GitHub wraps at 60 columns.
                let wrapped: Vec<String> = enc
                    .as_bytes()
                    .chunks(60)
                    .map(|c| String::from_utf8_lossy(c).into_owned())
                    .collect();
                let body = serde_json::json!({
                    "type": "file", "encoding": "base64", "path": path,
                    "name": path.rsplit('/').next().unwrap_or(path),
                    "sha": sha, "content": wrapped.join("\n") + "\n",
                });
                return (200, format!("ETag: {etag}\r\n"), body.to_string());
            }
            let prefix = if path.is_empty() {
                String::new()
            } else {
                format!("{path}/")
            };
            let mut entries: BTreeMap<String, serde_json::Value> = BTreeMap::new();
            for (p, c) in &st.files {
                let Some(rest) = p.strip_prefix(&prefix) else {
                    continue;
                };
                let entry = match rest.split_once('/') {
                    None => {
                        serde_json::json!({"name": rest, "path": p, "sha": blob_sha(c), "type": "file"})
                    }
                    Some((dir, _)) => serde_json::json!({
                        "name": dir, "path": format!("{prefix}{dir}"), "sha": "tree", "type": "dir"
                    }),
                };
                let name = entry["name"].as_str().unwrap_or_default().to_string();
                entries.entry(name).or_insert(entry);
            }
            if entries.is_empty() {
                return not_found;
            }
            let list: Vec<_> = entries.into_values().collect();
            (
                200,
                String::new(),
                serde_json::Value::from(list).to_string(),
            )
        }
        "PUT" => {
            let body = req.json();
            let sha = body["sha"].as_str();
            let current = st.files.get(path).map(|c| blob_sha(c));
            match (current, sha) {
                (Some(_), None) => {
                    return (
                        422,
                        String::new(),
                        r#"{"message":"sha wasn't supplied"}"#.into(),
                    );
                }
                (Some(cur), Some(s)) if cur != s => {
                    return (409, String::new(), r#"{"message":"conflict"}"#.into());
                }
                (None, Some(_)) => {
                    return (409, String::new(), r#"{"message":"conflict"}"#.into());
                }
                _ => {}
            }
            let raw = body["content"].as_str().unwrap_or_default();
            let Ok(bytes) = STANDARD.decode(raw) else {
                return (400, String::new(), r#"{"message":"bad base64"}"#.into());
            };
            let content = String::from_utf8_lossy(&bytes).into_owned();
            let new_sha = blob_sha(&content);
            let created = !st.files.contains_key(path);
            st.files.insert(path.into(), content);
            st.bump();
            let body = serde_json::json!({
                "content": {"path": path, "sha": new_sha},
                "commit": {"sha": st.head}
            });
            (
                if created { 201 } else { 200 },
                String::new(),
                body.to_string(),
            )
        }
        "DELETE" => {
            let body = req.json();
            let Some(cur) = st.files.get(path).map(|c| blob_sha(c)) else {
                return not_found;
            };
            if body["sha"].as_str() != Some(cur.as_str()) {
                return (409, String::new(), r#"{"message":"conflict"}"#.into());
            }
            st.files.remove(path);
            st.bump();
            let body = serde_json::json!({"commit": {"sha": st.head}});
            (200, String::new(), body.to_string())
        }
        _ => (405, String::new(), "{}".into()),
    }
}

/// `/repos/{r}/git/<rest>`; `None` = not handled here (`trees/HEAD` keeps its own answer).
fn git_answer(st: &mut State, req: &Seen, rest: &str) -> Option<(u16, String, String)> {
    let ok = |v: serde_json::Value| Some((200, String::new(), v.to_string()));
    let created = |v: serde_json::Value| Some((201, String::new(), v.to_string()));
    let bad = |code: u16, m: &str| {
        Some((
            code,
            String::new(),
            serde_json::json!({"message": m}).to_string(),
        ))
    };
    match (req.method.as_str(), rest) {
        ("GET", "ref/heads/main") if st.files.is_empty() && st.generation == 0 => {
            bad(409, "Git Repository is empty.")
        }
        ("GET", "ref/heads/main") => ok(serde_json::json!({"object": {"sha": st.head}})),
        ("GET", r) if r.starts_with("commits/") => {
            let sha = &r["commits/".len()..];
            if sha == st.head {
                return ok(serde_json::json!({"sha": sha, "tree": {"sha": st.head_tree}}));
            }
            match st.commits.get(sha) {
                Some((t, _)) => ok(serde_json::json!({"sha": sha, "tree": {"sha": t}})),
                None => bad(404, "Not Found"),
            }
        }
        ("GET", r) if r.starts_with("trees/") && r != "trees/HEAD" => {
            let sha = &r["trees/".len()..];
            let files = st.tree_files(sha)?;
            let tree: Vec<_> = files
                .iter()
                .map(|(p, c)| serde_json::json!({"path": p, "type": "blob", "sha": blob_sha(c), "size": c.len()}))
                .collect();
            ok(serde_json::json!({"sha": sha, "tree": tree, "truncated": false}))
        }
        ("GET", r) if r.starts_with("blobs/") => {
            let sha = &r["blobs/".len()..];
            let content = st
                .blobs
                .get(sha)
                .cloned()
                .or_else(|| st.files.values().find(|c| blob_sha(c) == sha).cloned());
            match content {
                Some(c) => ok(
                    serde_json::json!({"sha": sha, "encoding": "base64", "content": STANDARD.encode(c.as_bytes())}),
                ),
                None => bad(404, "Not Found"),
            }
        }
        ("POST", "blobs") => {
            let body = req.json();
            let bytes = STANDARD
                .decode(body["content"].as_str().unwrap_or_default())
                .ok()?;
            let content = String::from_utf8_lossy(&bytes).into_owned();
            let sha = blob_sha(&content);
            st.blobs.insert(sha.clone(), content);
            created(serde_json::json!({"sha": sha}))
        }
        ("POST", "trees") => {
            let body = req.json();
            let base = body["base_tree"].as_str().unwrap_or_default();
            let Some(mut files) = st.tree_files(base) else {
                return bad(404, "base tree not found");
            };
            for e in body["tree"].as_array().cloned().unwrap_or_default() {
                let path = e["path"].as_str().unwrap_or_default().to_string();
                match e["sha"].as_str() {
                    None => {
                        if files.remove(&path).is_none() {
                            return bad(422, "path does not exist");
                        }
                    }
                    Some(sha) => {
                        let Some(c) = st.blobs.get(sha).cloned() else {
                            return bad(422, "blob not found");
                        };
                        files.insert(path, c);
                    }
                }
            }
            let sha = format!("tree{}", st.trees.len() + 1);
            st.trees.insert(sha.clone(), files);
            created(serde_json::json!({"sha": sha}))
        }
        ("POST", "commits") => {
            let body = req.json();
            let tree = body["tree"].as_str().unwrap_or_default().to_string();
            let parent = body["parents"][0].as_str().unwrap_or_default().to_string();
            let sha = format!("commit{}", st.commits.len() + 1);
            st.commits.insert(sha.clone(), (tree, parent));
            created(serde_json::json!({"sha": sha}))
        }
        ("PATCH", "refs/heads/main") => {
            let body = req.json();
            let sha = body["sha"].as_str().unwrap_or_default();
            let Some((tree, parent)) = st.commits.get(sha).cloned() else {
                return bad(422, "Object does not exist");
            };
            if parent != st.head && body["force"] != serde_json::Value::Bool(true) {
                return bad(422, "Update is not a fast forward");
            }
            st.files = st.trees.get(&tree).cloned().unwrap_or_default();
            st.generation += 1;
            st.head = sha.to_string();
            st.head_tree = tree;
            ok(serde_json::json!({"object": {"sha": sha}}))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "tok";
    const REPO: &str = "me/kh";

    fn server() -> Server {
        Server::start(
            TOKEN,
            REPO,
            [
                ("todo.md".to_string(), "- [ ] a\n".to_string()),
                ("notes/x.md".to_string(), "hello\n".to_string()),
            ],
            vec![
                ("/user/repos".into(), "[{\"full_name\":\"me/kh\"}]".into()),
                (
                    "claude:/api/oauth/usage".into(),
                    r#"{"five_hour":1}"#.into(),
                ),
            ],
        )
        .unwrap()
    }

    /// Plain HTTP/1.1 request: (status, headers+body text after the status line).
    fn http(
        srv: &Server,
        method: &str,
        path: &str,
        auth: bool,
        extra: &str,
        body: &str,
    ) -> (u16, String) {
        let addr = srv.base().trim_start_matches("http://").to_string();
        let mut s = TcpStream::connect(&addr).unwrap();
        let a = if auth {
            format!("Authorization: Bearer {TOKEN}\r\n")
        } else {
            String::new()
        };
        write!(
            s,
            "{method} {path} HTTP/1.1\r\nHost: x\r\n{a}{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        let status = out.split_whitespace().nth(1).unwrap().parse().unwrap();
        let body = out
            .split_once("\r\n\r\n")
            .map_or("", |(_, b)| b)
            .to_string();
        (status, body)
    }

    fn contents(srv: &Server, path: &str) -> (u16, serde_json::Value) {
        let (s, b) = http(
            srv,
            "GET",
            &format!("/repos/{REPO}/contents/{path}"),
            true,
            "",
            "",
        );
        (s, serde_json::from_str(&b).unwrap_or_default())
    }

    #[test]
    fn get_contents_decodes() {
        let srv = server();
        let (s, v) = contents(&srv, "notes/x.md");
        assert_eq!(s, 200);
        let raw = v["content"].as_str().unwrap().replace('\n', "");
        assert_eq!(STANDARD.decode(raw).unwrap(), b"hello\n");
        let (s, v) = contents(&srv, "notes");
        assert_eq!((s, v[0]["name"].as_str()), (200, Some("x.md")));
        assert_eq!(contents(&srv, "nope.md").0, 404);
        assert_eq!(http(&srv, "GET", "/user/repos", false, "", "").0, 401);
        assert!(srv.log().contains(&("GET".into(), "/user/repos".into())));
    }

    #[test]
    fn put_new_then_get_and_stale_sha() {
        let srv = server();
        let body = serde_json::json!({"message": "m", "content": STANDARD.encode("new\n")});
        let path = format!("/repos/{REPO}/contents/a/new.md");
        let (s, _) = http(&srv, "PUT", &path, true, "", &body.to_string());
        assert_eq!(s, 201);
        assert_eq!(srv.file("a/new.md").as_deref(), Some("new\n"));
        assert_eq!(contents(&srv, "a/new.md").0, 200);
        let stale =
            serde_json::json!({"message": "m", "sha": "deadbeef", "content": STANDARD.encode("x")});
        let (s, _) = http(&srv, "PUT", &path, true, "", &stale.to_string());
        assert_eq!(s, 409);
        assert_eq!(srv.file("a/new.md").as_deref(), Some("new\n"));
    }

    #[test]
    fn canned_and_unknown() {
        let srv = server();
        let (s, b) = http(&srv, "GET", "/claude/api/oauth/usage", false, "", "");
        assert_eq!((s, b.as_str()), (200, r#"{"five_hour":1}"#));
        let (s, b) = http(&srv, "GET", "/nothing", true, "", "");
        assert_eq!((s, b.as_str()), (404, r#"{"message":"Not Found"}"#));
        assert_eq!(http(&srv, "GARBAGE", "/", true, "", "{").0, 404);
    }

    #[test]
    fn deepl_roundtrip() {
        let srv = server();
        let hdr = "Authorization: DeepL-Auth-Key k\r\nContent-Type: application/json\r\n";
        let (s, b) = http(
            &srv,
            "POST",
            "/deepl/v2/translate",
            false,
            hdr,
            r#"{"text":["hi there"],"target_lang":"de"}"#,
        );
        assert_eq!(s, 200);
        let v: serde_json::Value = serde_json::from_str(&b).unwrap();
        assert_eq!(v["translations"][0]["text"], "[DE] hi there");
        assert_eq!(v["translations"][0]["detected_source_language"], "EN");
        let form = "Content-Type: application/x-www-form-urlencoded\r\n";
        let (s, b) = http(
            &srv,
            "POST",
            "/deepl/translate",
            false,
            form,
            "text=hi+you&target_lang=FR",
        );
        assert_eq!(s, 200);
        assert!(b.contains("[FR] hi you"));
        let (s, b) = http(&srv, "GET", "/deepl/v2/usage", false, "", "");
        assert_eq!(s, 200);
        assert!(b.contains("500000"));
    }

    #[test]
    fn real_client_reads_and_writes() {
        use palette_kaihuman::gh::client::{Client, Put, Read};
        let srv = server();
        let c = Client::new(&srv.base(), TOKEN, REPO);
        let Ok(Read::Found { content, sha, .. }) = c.read("todo.md", None) else {
            panic!("todo.md not found");
        };
        assert_eq!(content, "- [ ] a\n");
        c.write("todo.md", "- [x] a\n", Some(&sha), "m").unwrap();
        assert_eq!(srv.file("todo.md").as_deref(), Some("- [x] a\n"));
        assert!(matches!(
            c.put("todo.md", "z", Some(&sha), "m"),
            Ok(Put::Rejected)
        ));
        c.add_lines("fresh.md", "one\n", false).unwrap();
        assert!(srv.file("fresh.md").is_some());
        assert!(!c.tree().unwrap().is_empty());
        assert!(!c.folder("notes").unwrap().is_empty());
    }
}
