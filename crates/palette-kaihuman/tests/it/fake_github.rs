//! Fake GitHub server for the integration tests (`KAIHUMAN_GITHUB_API` / `Env::api`).
//!
//! In-memory repository with contents GET/PUT/DELETE (sha checks like GitHub: 409 stale sha,
//! 422 missing sha on an existing file), directory listings, `git/trees/HEAD`, `/repos/{r}`,
//! ETag + `If-None-Match` (304) on contents, canned bodies for any other GET (`/search/code`,
//! `/search/issues`, `/user/repos`, …), one-shot failures, a request log and a bearer token
//! check (401). One thread per connection, `Connection: close`.
//! Git data (kh T0): `git/ref/heads/main`, `git/commits/{sha}`, `git/trees/{sha}` (with sizes),
//! `git/blobs` GET/POST, `git/trees` POST (`base_tree`, `sha: null` deletes), `git/commits` POST,
//! `git/refs/heads/main` PATCH (422 unless a fast forward). Every write moves the head.

#![allow(dead_code)]

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use sha2::{Digest, Sha256};

/// One request the server saw.
#[derive(Clone, Debug)]
pub struct Seen {
    pub method: String,
    /// Decoded path without the query.
    pub path: String,
    /// Raw query (after `?`), still encoded.
    pub query: String,
    /// Lower-case header names.
    pub headers: HashMap<String, String>,
    pub body: String,
}

impl Seen {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.body).unwrap_or(serde_json::Value::Null)
    }
}

#[derive(Default)]
struct State {
    token: String,
    repo: String,
    files: BTreeMap<String, String>,
    canned: HashMap<String, (u16, String)>,
    fail: Vec<(String, String, u16)>,
    log: Vec<Seen>,
    /// Head commit; `c<n>` after contents writes, the posted sha after a ref PATCH.
    head: String,
    head_tree: String,
    generation: u64,
    blobs: HashMap<String, String>,
    trees: HashMap<String, BTreeMap<String, String>>,
    /// commit sha -> (tree sha, parent sha)
    commits: HashMap<String, (String, String)>,
}

impl State {
    /// A contents write (or a test's `put_file`) made a new head.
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

#[derive(Clone)]
pub struct FakeGithub {
    url: String,
    state: Arc<Mutex<State>>,
}

pub fn blob_sha(content: &str) -> String {
    let d = Sha256::digest(content.as_bytes());
    d.iter().take(20).map(|b| format!("{b:02x}")).collect()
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

/// Query parameter `k`, decoded.
pub fn query_param(query: &str, k: &str) -> Option<String> {
    query.split('&').find_map(|kv| {
        let (a, b) = kv.split_once('=')?;
        (a == k).then(|| decode(b))
    })
}

impl FakeGithub {
    pub fn start(repo: &str, token: &str) -> Self {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let state = Arc::new(Mutex::new(State {
            token: token.into(),
            repo: repo.into(),
            head: "c0".into(),
            head_tree: "t0".into(),
            ..State::default()
        }));
        let s2 = state.clone();
        thread::spawn(move || {
            for conn in l.incoming() {
                let Ok(conn) = conn else { return };
                let s = s2.clone();
                thread::spawn(move || serve(conn, &s));
            }
        });
        FakeGithub { url, state }
    }

    /// Base URL (no trailing `/`).
    pub fn api(&self) -> String {
        self.url.clone()
    }

    pub fn put_file(&self, path: &str, content: &str) -> String {
        let mut st = self.state.lock().unwrap();
        st.files.insert(path.into(), content.into());
        st.bump();
        blob_sha(content)
    }

    /// The head commit sha.
    pub fn head(&self) -> String {
        self.state.lock().unwrap().head.clone()
    }

    pub fn file(&self, path: &str) -> Option<String> {
        self.state.lock().unwrap().files.get(path).cloned()
    }

    pub fn remove_file(&self, path: &str) {
        let mut st = self.state.lock().unwrap();
        st.files.remove(path);
        st.bump();
    }

    pub fn files(&self) -> BTreeMap<String, String> {
        self.state.lock().unwrap().files.clone()
    }

    /// Answer `GET <path>` (decoded, no query) with `status` and `body`.
    pub fn canned(&self, path: &str, status: u16, body: &str) {
        self.state
            .lock()
            .unwrap()
            .canned
            .insert(path.into(), (status, body.into()));
    }

    /// The next `method` request whose path starts with `prefix` gets `status` (empty JSON).
    pub fn fail_once(&self, method: &str, prefix: &str, status: u16) {
        self.state
            .lock()
            .unwrap()
            .fail
            .push((method.into(), prefix.into(), status));
    }

    pub fn requests(&self) -> Vec<Seen> {
        self.state.lock().unwrap().log.clone()
    }

    pub fn count(&self, method: &str, prefix: &str) -> usize {
        self.requests()
            .iter()
            .filter(|r| r.method == method && r.path.starts_with(prefix))
            .count()
    }

    pub fn clear_log(&self) {
        self.state.lock().unwrap().log.clear();
    }
}

fn read_request(s: &mut TcpStream) -> Option<Seen> {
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
    while buf.len() < head_end + len {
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
    let (raw_path, query) = target.split_once('?').unwrap_or((&target, ""));
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_lowercase(), v.trim().to_string()))
        .collect();
    Some(Seen {
        method,
        path: decode(raw_path),
        query: query.into(),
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
    let (status, extra, body) = answer(state, &req);
    state.lock().unwrap().log.push(req);
    respond(&mut s, status, &extra, &body);
}

fn answer(state: &Arc<Mutex<State>>, req: &Seen) -> (u16, String, String) {
    let mut st = state.lock().unwrap();
    if req.header("authorization") != Some(&format!("Bearer {}", st.token)) {
        return (
            401,
            String::new(),
            r#"{"message":"Bad credentials"}"#.into(),
        );
    }
    if let Some(i) = st
        .fail
        .iter()
        .position(|(m, p, _)| *m == req.method && req.path.starts_with(p.as_str()))
    {
        let (_, _, code) = st.fail.remove(i);
        return (code, String::new(), "{}".into());
    }
    let repo_root = format!("/repos/{}", st.repo);
    let contents = format!("{repo_root}/contents/");
    if let Some(path) = req.path.strip_prefix(&contents) {
        let path = path.trim_end_matches('/').to_string();
        return contents_answer(&mut st, req, &path);
    }
    if req.method == "GET" && req.path == format!("{repo_root}/contents") {
        return contents_answer(&mut st, req, "");
    }
    if let Some(rest) = req.path.strip_prefix(&format!("{repo_root}/git/"))
        && let Some(a) = git_answer(&mut st, req, rest)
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
        if let Some((code, body)) = st.canned.get(&req.path) {
            return (*code, String::new(), body.clone());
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
    (404, String::new(), r#"{"message":"Not Found"}"#.into())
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
