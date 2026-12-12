//! The GitHub REST calls the plugin needs. Port of REF `github.rs` (reqwest async → blocking ureq).
//!
//! Every call is blocking; callers run on request threads (`plugin.rs`). Paths in contents URLs
//! are percent-encoded per segment (REF passed them raw to reqwest).

use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::error::KhError;

use super::paths::{console_file_url, encode_path, with_lines};

/// A file read with `If-None-Match`.
#[derive(Debug, PartialEq)]
pub enum Read {
    NotModified,
    Missing,
    Found {
        content: String,
        sha: String,
        etag: Option<String>,
    },
}

/// A write that names a version: GitHub refuses a stale `sha` (409) or none while the file
/// exists (422).
#[derive(Debug, PartialEq)]
pub enum Put {
    Written { sha: String },
    Rejected,
}

#[derive(Debug, PartialEq)]
pub enum Delete {
    Deleted,
    Missing,
    Rejected,
}

/// A generic GET with `If-None-Match`.
#[derive(Debug, PartialEq)]
pub enum Got {
    NotModified,
    Missing,
    Found { body: String, etag: Option<String> },
}

#[derive(Deserialize)]
struct ContentsResponse {
    #[serde(default)]
    content: String,
    sha: String,
    #[serde(default)]
    encoding: String,
}

#[derive(Deserialize)]
struct PutResponse {
    content: PutContent,
}

#[derive(Deserialize)]
struct PutContent {
    sha: String,
}

/// One entry of a directory listing.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct FolderEntry {
    pub name: String,
    pub sha: String,
    #[serde(rename = "type")]
    pub kind: String,
}

#[derive(Deserialize)]
struct SearchResponse {
    #[serde(default)]
    items: Vec<SearchItem>,
}

#[derive(Deserialize)]
struct SearchItem {
    path: String,
    name: String,
}

#[derive(Deserialize)]
struct TreeResponse {
    #[serde(default)]
    tree: Vec<TreeEntry>,
}

/// One path in a recursive tree listing; `kind` is `blob` for a file.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct TreeEntry {
    pub path: String,
    #[serde(rename = "type")]
    pub kind: String,
    /// Blob sha (absent in some fixtures).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
}

#[derive(Deserialize)]
struct GitTreeResponse {
    #[serde(default)]
    tree: Vec<GitTreeEntry>,
    #[serde(default)]
    truncated: bool,
}

/// One entry of [`Client::tree_at`]: `kind` `blob` or `tree`; blobs carry `size`.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct GitTreeEntry {
    pub path: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub sha: String,
    #[serde(default)]
    pub size: Option<u64>,
}

/// A repository from `/user/repos`.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct UserRepo {
    pub full_name: String,
    #[serde(default)]
    pub description: Option<String>,
}

/// What `gw` searches; mirrors `GITHUB_WORK_QUERIES` in REF `palette/protocol.ts`.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum WorkFilter {
    ReviewRequested,
    Assigned,
    Failing,
}

impl WorkFilter {
    pub fn query(self) -> &'static str {
        match self {
            Self::ReviewRequested => "is:open is:pr archived:false review-requested:@me",
            Self::Assigned => "is:open archived:false assignee:@me",
            Self::Failing => "is:open is:pr archived:false author:@me status:failure",
        }
    }
}

#[derive(Deserialize)]
struct IssueSearchResponse {
    #[serde(default)]
    items: Vec<IssueSearchItem>,
}

#[derive(Deserialize)]
struct IssueSearchItem {
    number: u64,
    title: String,
    html_url: String,
    repository_url: String,
    updated_at: String,
    #[serde(default)]
    pull_request: Option<serde_json::Value>,
}

/// One issue or pull request (`GithubWorkItem`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkItem {
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub url: String,
    pub pull_request: bool,
    pub updated_at: String,
}

impl From<IssueSearchItem> for WorkItem {
    fn from(item: IssueSearchItem) -> Self {
        let parts: Vec<&str> = item.repository_url.rsplitn(3, '/').collect();
        let repo = match parts.as_slice() {
            [name, owner, _] => format!("{owner}/{name}"),
            _ => item.repository_url.clone(),
        };
        Self {
            repo,
            number: item.number,
            title: item.title,
            url: item.html_url,
            pull_request: item.pull_request.is_some(),
            updated_at: item.updated_at,
        }
    }
}

/// One code search hit, linked to the console.
#[derive(Clone, Debug, PartialEq)]
pub struct SearchHit {
    pub path: String,
    pub name: String,
    pub url: String,
}

/// The raw answer of one request.
struct Resp {
    status: u16,
    etag: Option<String>,
    body: String,
}

/// GitHub REST client for one repository.
pub struct Client {
    agent: ureq::Agent,
    api: String,
    token: String,
    repo: String,
    /// Default branch, asked once (`/repos/{r}`).
    branch: std::sync::OnceLock<String>,
}

/// One path of a [`Client::commit_files`] batch: `None` deletes it.
#[derive(Clone, Debug, PartialEq)]
pub struct FileChange {
    pub path: String,
    pub bytes: Option<Vec<u8>>,
}

/// The head of the default branch.
#[derive(Clone, Debug, PartialEq)]
pub struct Head {
    pub commit: String,
    pub tree: String,
}

#[derive(Deserialize)]
struct ShaOnly {
    sha: String,
}

#[derive(Deserialize)]
struct WriteResponse {
    commit: ShaOnly,
}

#[derive(Deserialize)]
struct RefResponse {
    object: ShaOnly,
}

#[derive(Deserialize)]
struct CommitResponse {
    tree: ShaOnly,
}

#[derive(Deserialize)]
struct RepoResponse {
    #[serde(default)]
    default_branch: Option<String>,
}

#[derive(Deserialize)]
struct BlobResponse {
    #[serde(default)]
    content: String,
}

/// Max body read (contents ≤ 1 MB arrive base64; trees of large repos are bigger).
const BODY_LIMIT: u64 = 64 << 20;
pub const ACCEPT: &str = "application/vnd.github+json";
pub const USER_AGENT: &str = "kaihuman-palette";

fn net(e: impl std::fmt::Display) -> String {
    format!("Could not reach GitHub: {e}")
}

impl Client {
    /// `api` without a trailing `/` (e.g. `Env::api`).
    pub fn new(api: &str, token: &str, repo: &str) -> Self {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(20)))
            .user_agent(USER_AGENT)
            .build()
            .into();
        Client {
            agent,
            api: api.trim_end_matches('/').to_string(),
            token: token.to_string(),
            repo: repo.to_string(),
            branch: std::sync::OnceLock::new(),
        }
    }

    pub fn repo(&self) -> &str {
        &self.repo
    }

    pub fn api(&self) -> &str {
        &self.api
    }

    fn send(
        &self,
        method: &str,
        url: &str,
        etag: Option<&str>,
        body: Option<&serde_json::Value>,
    ) -> Result<Resp, String> {
        let auth = format!("Bearer {}", self.token);
        let result = match (method, body) {
            ("GET", _) => {
                let mut r = self
                    .agent
                    .get(url)
                    .header("Authorization", &auth)
                    .header("Accept", ACCEPT);
                if let Some(e) = etag {
                    r = r.header("If-None-Match", e);
                }
                r.call()
            }
            (m, b) => {
                let text = b.map(|b| b.to_string()).unwrap_or_default();
                let r = match m {
                    "PUT" => self.agent.put(url),
                    "POST" => self.agent.post(url),
                    "PATCH" => self.agent.patch(url),
                    _ => self.agent.delete(url).force_send_body(),
                };
                r.header("Authorization", &auth)
                    .header("Accept", ACCEPT)
                    .header("Content-Type", "application/json")
                    .send(text.as_bytes())
            }
        };
        let mut resp = result.map_err(net)?;
        let status = resp.status().as_u16();
        let etag = resp
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let body = resp
            .body_mut()
            .with_config()
            .limit(BODY_LIMIT)
            .read_to_string()
            .map_err(net)?;
        Ok(Resp { status, etag, body })
    }

    fn json<T: DeserializeOwned>(r: &Resp) -> Result<T, String> {
        serde_json::from_str(&r.body).map_err(|e| format!("GitHub sent unreadable JSON: {e}"))
    }

    fn contents_url(&self, path: &str) -> String {
        format!(
            "{}/repos/{}/contents/{}",
            self.api,
            self.repo,
            encode_path(path)
        )
    }

    /// GET `{api}{path_and_query}` (e.g. `/user`), with `If-None-Match` when `etag` is set.
    pub fn get(&self, path_and_query: &str, etag: Option<&str>) -> Result<Got, String> {
        let r = self.send("GET", &format!("{}{path_and_query}", self.api), etag, None)?;
        match r.status {
            304 => Ok(Got::NotModified),
            404 => Ok(Got::Missing),
            s if !(200..300).contains(&s) => Err(format!("GitHub answered {s}")),
            _ => Ok(Got::Found {
                body: r.body,
                etag: r.etag,
            }),
        }
    }

    /// Reads a file; `etag` sends `If-None-Match`.
    pub fn read(&self, path: &str, etag: Option<&str>) -> Result<Read, String> {
        let r = self.send("GET", &self.contents_url(path), etag, None)?;
        match r.status {
            304 => Ok(Read::NotModified),
            404 => Ok(Read::Missing),
            s if !(200..300).contains(&s) => Err(format!("Failed to read {path}: {s}")),
            _ => {
                let body: ContentsResponse = Self::json(&r)?;
                // Over 1 MB GitHub sends no content; reading it as empty would let a write wipe it.
                if body.encoding == "none" {
                    return Err(format!("{path} is too large to read here (over 1 MB)"));
                }
                Ok(Read::Found {
                    content: decode_base64(&body.content)?,
                    sha: body.sha,
                    etag: r.etag,
                })
            }
        }
    }

    /// Adds `lines` at the top or bottom of `path`, creating the file if needed.
    pub fn add_lines(&self, path: &str, lines: &str, at_top: bool) -> Result<(), String> {
        let (current, sha) = match self.read(path, None)? {
            Read::Found { content, sha, .. } => (content, Some(sha)),
            Read::Missing | Read::NotModified => (String::new(), None),
        };
        self.write(
            path,
            &with_lines(&current, lines, at_top),
            sha.as_deref(),
            &format!("Append to {path} via the desktop palette"),
        )
    }

    fn put_body(content: &str, sha: Option<&str>, message: &str) -> serde_json::Value {
        let mut body = serde_json::json!({
            "message": message,
            "content": STANDARD.encode(content),
        });
        if let Some(sha) = sha {
            body["sha"] = sha.into();
        }
        body
    }

    /// Replaces `path` over the version `sha` names, or creates it when `sha` is none.
    pub fn write(
        &self,
        path: &str,
        content: &str,
        sha: Option<&str>,
        message: &str,
    ) -> Result<(), String> {
        let body = Self::put_body(content, sha, message);
        let r = self.send("PUT", &self.contents_url(path), None, Some(&body))?;
        match r.status {
            409 => Err(format!("{path} changed since it was read: try again")),
            422 if sha.is_none() => Err(format!("{path} already exists")),
            s if !(200..300).contains(&s) => Err(format!("Failed to update {path}: {s}")),
            _ => Ok(()),
        }
    }

    /// Like [`write`](Self::write), answering the new version or `Rejected` (409 / 422).
    pub fn put(
        &self,
        path: &str,
        content: &str,
        sha: Option<&str>,
        message: &str,
    ) -> Result<Put, String> {
        let body = Self::put_body(content, sha, message);
        let r = self.send("PUT", &self.contents_url(path), None, Some(&body))?;
        match r.status {
            409 | 422 => Ok(Put::Rejected),
            s if !(200..300).contains(&s) => Err(format!("Failed to update {path}: {s}")),
            _ => Ok(Put::Written {
                sha: Self::json::<PutResponse>(&r)?.content.sha,
            }),
        }
    }

    /// Deletes the version `sha` names.
    pub fn delete(&self, path: &str, sha: &str, message: &str) -> Result<Delete, String> {
        let body = serde_json::json!({ "message": message, "sha": sha });
        let r = self.send("DELETE", &self.contents_url(path), None, Some(&body))?;
        match r.status {
            404 => Ok(Delete::Missing),
            409 | 422 => Ok(Delete::Rejected),
            s if !(200..300).contains(&s) => Err(format!("Failed to delete {path}: {s}")),
            _ => Ok(Delete::Deleted),
        }
    }

    /// The files and folders directly in `path`; a missing folder is empty.
    pub fn folder(&self, path: &str) -> Result<Vec<FolderEntry>, String> {
        let r = self.send("GET", &self.contents_url(path), None, None)?;
        match r.status {
            404 => Ok(Vec::new()),
            s if !(200..300).contains(&s) => Err(format!("Could not list {path}: {s}")),
            _ => Self::json(&r),
        }
    }

    fn query_url(&self, endpoint: &str, params: &[(&str, &str)]) -> String {
        let q: Vec<String> = params
            .iter()
            .map(|(k, v)| format!("{k}={}", super::paths::form_encode(v)))
            .collect();
        format!("{}{endpoint}?{}", self.api, q.join("&"))
    }

    /// One code search in this repo (own small budget: only on Tab).
    pub fn search(&self, query: &str) -> Result<Vec<SearchHit>, String> {
        let q = format!("{query} repo:{}", self.repo);
        let url = self.query_url("/search/code", &[("q", &q), ("per_page", "10")]);
        let r = self.send("GET", &url, None, None)?;
        match r.status {
            403 | 429 => Err("GitHub search is rate limited: try again in a minute".into()),
            s if !(200..300).contains(&s) => Err(format!("GitHub search failed: {s}")),
            _ => Ok(Self::json::<SearchResponse>(&r)?
                .items
                .into_iter()
                .map(|i| SearchHit {
                    url: console_file_url(&i.path, &self.repo),
                    path: i.path,
                    name: i.name,
                })
                .collect()),
        }
    }

    /// One issue search for `gw`, most recently updated first.
    pub fn work(&self, filter: WorkFilter) -> Result<Vec<WorkItem>, String> {
        self.search_issues(filter.query(), 30)
    }

    /// `/search/issues` with `q`, newest update first.
    pub fn search_issues(&self, q: &str, per_page: u32) -> Result<Vec<WorkItem>, String> {
        let per_page = per_page.to_string();
        let url = self.query_url(
            "/search/issues",
            &[
                ("q", q),
                ("sort", "updated"),
                ("order", "desc"),
                ("per_page", &per_page),
            ],
        );
        let r = self.send("GET", &url, None, None)?;
        match r.status {
            403 | 429 => Err("GitHub search is rate limited: try again in a minute".into()),
            s if !(200..300).contains(&s) => Err(format!("GitHub search failed: {s}")),
            _ => Ok(Self::json::<IssueSearchResponse>(&r)?
                .items
                .into_iter()
                .map(WorkItem::from)
                .collect()),
        }
    }

    /// Every path on the default branch, one recursive listing; an empty repo has none.
    pub fn tree(&self) -> Result<Vec<TreeEntry>, String> {
        let url = format!(
            "{}/repos/{}/git/trees/HEAD?recursive=1",
            self.api, self.repo
        );
        let r = self.send("GET", &url, None, None)?;
        match r.status {
            404 | 409 => Ok(Vec::new()),
            s if !(200..300).contains(&s) => Err(format!("Could not list {}: {s}", self.repo)),
            _ => Ok(Self::json::<TreeResponse>(&r)?.tree),
        }
    }

    fn repo_url(&self, rest: &str) -> String {
        format!("{}/repos/{}{rest}", self.api, self.repo)
    }

    fn call(
        &self,
        method: &str,
        url: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<Resp, KhError> {
        self.send(method, url, None, body).map_err(KhError::Net)
    }

    fn ok_json<T: DeserializeOwned>(r: &Resp, what: &str) -> Result<T, KhError> {
        if !(200..300).contains(&r.status) {
            return Err(KhError::from_status(r.status, what));
        }
        Self::json(r).map_err(KhError::Other)
    }

    /// The default branch (asked once per client).
    pub fn default_branch(&self) -> Result<String, KhError> {
        if let Some(b) = self.branch.get() {
            return Ok(b.clone());
        }
        let r = self.call("GET", &self.repo_url(""), None)?;
        let repo: RepoResponse = Self::ok_json(&r, &self.repo)?;
        let b = repo.default_branch.unwrap_or_else(|| "main".into());
        Ok(self.branch.get_or_init(|| b).clone())
    }

    /// Head commit and its tree on the default branch (no cache: `getRef` is never stale).
    pub fn head(&self) -> Result<Head, KhError> {
        let commit = self.head_commit()?;
        let r = self.call(
            "GET",
            &self.repo_url(&format!("/git/commits/{commit}")),
            None,
        )?;
        let tree = Self::ok_json::<CommitResponse>(&r, "head commit")?.tree.sha;
        Ok(Head { commit, tree })
    }

    /// The head commit sha of the default branch; an empty repository is `Invalid` (the
    /// git data API needs a first commit; a single-file write makes it).
    pub fn head_commit(&self) -> Result<String, KhError> {
        let branch = self.default_branch()?;
        let r = self.call(
            "GET",
            &self.repo_url(&format!("/git/ref/heads/{}", encode_path(&branch))),
            None,
        )?;
        if matches!(r.status, 404 | 409) {
            return Err(KhError::Invalid(format!(
                "{} is empty (no {branch} branch): write one file first",
                self.repo
            )));
        }
        Ok(Self::ok_json::<RefResponse>(&r, "head ref")?.object.sha)
    }

    /// Every blob and folder of tree `sha`, recursive (paths, blob shas, sizes).
    /// A truncated listing (GitHub caps at 100k entries / 7 MB) is an error, not a partial tree.
    pub fn tree_at(&self, sha: &str) -> Result<Vec<GitTreeEntry>, KhError> {
        let r = self.call(
            "GET",
            &self.repo_url(&format!("/git/trees/{sha}?recursive=1")),
            None,
        )?;
        if r.status == 409 {
            return Ok(Vec::new()); // empty repository
        }
        let t: GitTreeResponse = Self::ok_json(&r, "tree")?;
        if t.truncated {
            return Err(KhError::Other(format!(
                "{}: the tree is too large for one listing (truncated)",
                self.repo
            )));
        }
        Ok(t.tree)
    }

    /// The bytes of blob `sha` (`/git/blobs`, any size up to 100 MB).
    pub fn blob(&self, sha: &str) -> Result<Vec<u8>, KhError> {
        let r = self.call("GET", &self.repo_url(&format!("/git/blobs/{sha}")), None)?;
        let b: BlobResponse = Self::ok_json(&r, "blob")?;
        decode_base64_bytes(&b.content).map_err(KhError::Other)
    }

    /// Reads `path` as bytes with its blob sha; files over 1 MB come through [`blob`](Self::blob).
    pub fn read_bytes(&self, path: &str) -> Result<Option<(Vec<u8>, String)>, KhError> {
        let r = self.call("GET", &self.contents_url(path), None)?;
        if r.status == 404 {
            return Ok(None);
        }
        let c: ContentsResponse = Self::ok_json(&r, path)?;
        let bytes = if c.encoding == "base64" {
            decode_base64_bytes(&c.content).map_err(KhError::Other)?
        } else {
            self.blob(&c.sha)?
        };
        Ok(Some((bytes, c.sha)))
    }

    /// Contents PUT of raw bytes over `sha` (none = create); answers the commit sha.
    /// 409 / 422 = `Conflict`.
    pub fn put_bytes(
        &self,
        path: &str,
        bytes: &[u8],
        sha: Option<&str>,
        message: &str,
    ) -> Result<String, KhError> {
        let mut body = serde_json::json!({"message": message, "content": STANDARD.encode(bytes)});
        if let Some(sha) = sha {
            body["sha"] = sha.into();
        }
        let r = self.call("PUT", &self.contents_url(path), Some(&body))?;
        Ok(Self::ok_json::<WriteResponse>(&r, path)?.commit.sha)
    }

    /// Contents DELETE of version `sha`; answers the commit sha. 409 / 422 = `Conflict`,
    /// 404 = `NotFound`.
    pub fn delete_file(&self, path: &str, sha: &str, message: &str) -> Result<String, KhError> {
        let body = serde_json::json!({"message": message, "sha": sha});
        let r = self.call("DELETE", &self.contents_url(path), Some(&body))?;
        Ok(Self::ok_json::<WriteResponse>(&r, path)?.commit.sha)
    }

    /// One commit for many files on top of `expected` (REF `githubService.commitFiles`):
    /// get ref (moved = `Conflict` before any write), blobs, tree on the head tree, commit,
    /// ref PATCH without force (409 / 422 = `Conflict`). Answers the new commit sha. No retry
    /// here: the store decides. Workflow paths are refused by the caller, not skipped.
    pub fn commit_files(
        &self,
        changes: &[FileChange],
        message: &str,
        expected: &Head,
    ) -> Result<String, KhError> {
        let branch = self.default_branch()?;
        if self.head_commit()? != expected.commit {
            return Err(KhError::Conflict(format!(
                "{branch} moved while writing: try again"
            )));
        }
        let mut tree = Vec::with_capacity(changes.len());
        for c in changes {
            let sha = match &c.bytes {
                Some(bytes) => {
                    let body = serde_json::json!({"content": STANDARD.encode(bytes), "encoding": "base64"});
                    let r = self.call("POST", &self.repo_url("/git/blobs"), Some(&body))?;
                    serde_json::Value::from(Self::ok_json::<ShaOnly>(&r, &c.path)?.sha)
                }
                None => serde_json::Value::Null,
            };
            tree.push(
                serde_json::json!({"path": c.path, "mode": "100644", "type": "blob", "sha": sha}),
            );
        }
        let body = serde_json::json!({"base_tree": expected.tree, "tree": tree});
        let r = self.call("POST", &self.repo_url("/git/trees"), Some(&body))?;
        let tree = Self::ok_json::<ShaOnly>(&r, "tree")?.sha;
        let body =
            serde_json::json!({"message": message, "tree": tree, "parents": [expected.commit]});
        let r = self.call("POST", &self.repo_url("/git/commits"), Some(&body))?;
        let commit = Self::ok_json::<ShaOnly>(&r, "commit")?.sha;
        let body = serde_json::json!({"sha": commit, "force": false});
        let r = self.call(
            "PATCH",
            &self.repo_url(&format!("/git/refs/heads/{}", encode_path(&branch))),
            Some(&body),
        )?;
        Self::ok_json::<serde_json::Value>(&r, "ref update")?;
        Ok(commit)
    }

    /// The repositories the token can see, most recently pushed first.
    pub fn user_repos(&self) -> Result<Vec<UserRepo>, String> {
        let url = self.query_url("/user/repos", &[("per_page", "100"), ("sort", "pushed")]);
        let r = self.send("GET", &url, None, None)?;
        match r.status {
            s if !(200..300).contains(&s) => Err(format!("Could not list your repositories: {s}")),
            _ => Self::json(&r),
        }
    }

    /// Whether the token can read the repository (checked before `login` stores it).
    pub fn can_read_repo(&self) -> Result<(), String> {
        let url = format!("{}/repos/{}", self.api, self.repo);
        let r = self.send("GET", &url, None, None)?;
        match r.status {
            s if (200..300).contains(&s) => Ok(()),
            401 => Err("GitHub rejected the token".into()),
            404 => Err(format!(
                "{} does not exist or the token cannot see it",
                self.repo
            )),
            s => Err(format!("GitHub answered {s}")),
        }
    }
}

/// GitHub wraps base64 content at 60 columns; bytes as they are.
pub fn decode_base64_bytes(value: &str) -> Result<Vec<u8>, String> {
    let compact: String = value.chars().filter(|c| !c.is_whitespace()).collect();
    STANDARD
        .decode(compact)
        .map_err(|e| format!("GitHub sent bad base64: {e}"))
}

/// GitHub wraps base64 content at 60 columns.
pub fn decode_base64(value: &str) -> Result<String, String> {
    let compact: String = value.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = STANDARD
        .decode(compact)
        .map_err(|e| format!("GitHub sent unreadable content: {e}"))?;
    String::from_utf8(bytes).map_err(|_| "GitHub sent a file that is not UTF-8".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_an_issue_search_hit_as_the_palette_expects() {
        let body: IssueSearchResponse = serde_json::from_value(serde_json::json!({
            "items": [
                {
                    "number": 7, "title": "Fix the sync",
                    "html_url": "https://github.com/o/r/pull/7",
                    "repository_url": "https://api.github.com/repos/o/r",
                    "updated_at": "2026-09-24T08:00:00Z", "pull_request": {}
                },
                {
                    "number": 8, "title": "Crash",
                    "html_url": "https://github.com/o/r/issues/8",
                    "repository_url": "https://api.github.com/repos/o/r",
                    "updated_at": "2026-09-23T08:00:00Z"
                }
            ]
        }))
        .unwrap();
        let items: Vec<WorkItem> = body.items.into_iter().map(WorkItem::from).collect();
        assert_eq!(
            serde_json::to_value(&items).unwrap(),
            serde_json::json!([
                {"repo": "o/r", "number": 7, "title": "Fix the sync",
                 "url": "https://github.com/o/r/pull/7", "pullRequest": true,
                 "updatedAt": "2026-09-24T08:00:00Z"},
                {"repo": "o/r", "number": 8, "title": "Crash",
                 "url": "https://github.com/o/r/issues/8", "pullRequest": false,
                 "updatedAt": "2026-09-23T08:00:00Z"}
            ])
        );
    }

    #[test]
    fn reads_the_new_version_and_folder_entries_as_github_sends_them() {
        let put: PutResponse = serde_json::from_value(serde_json::json!({
            "content": { "name": "1.md", "path": ".kh/braindumps/1.md", "sha": "abc" },
            "commit": { "sha": "def" }
        }))
        .unwrap();
        assert_eq!(put.content.sha, "abc");
        let folder: Vec<FolderEntry> = serde_json::from_value(serde_json::json!([
            { "name": "1.md", "path": ".kh/braindumps/1.md", "sha": "a", "type": "file" },
            { "name": "old", "path": ".kh/braindumps/old", "sha": "b", "type": "dir" }
        ]))
        .unwrap();
        assert_eq!(
            folder
                .iter()
                .map(|e| (e.name.as_str(), e.sha.as_str(), e.kind.as_str()))
                .collect::<Vec<_>>(),
            [("1.md", "a", "file"), ("old", "b", "dir")]
        );
    }

    #[test]
    fn decodes_wrapped_utf8_content() {
        assert_eq!(decode_base64("w6Rw\ncGxl\n").unwrap(), "äpple");
        assert!(decode_base64("//8=").is_err());
    }

    #[test]
    fn work_filters_match_the_protocol() {
        let f: WorkFilter = serde_json::from_str("\"review-requested\"").unwrap();
        assert_eq!(f, WorkFilter::ReviewRequested);
        assert!(WorkFilter::Failing.query().contains("status:failure"));
        assert!(WorkFilter::Assigned.query().contains("assignee:@me"));
    }

    #[test]
    fn put_body_omits_a_missing_sha() {
        let b = Client::put_body("hi", None, "m");
        assert_eq!(b, serde_json::json!({"message": "m", "content": "aGk="}));
        let b = Client::put_body("hi", Some("s1"), "m");
        assert_eq!(b["sha"], "s1");
    }
}
