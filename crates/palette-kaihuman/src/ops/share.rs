//! Use cases `share`: one fn per UI action, `(&Ctx, input) -> Result<Outcome, KhError>`. Owner:
//! E2 (docs/plans/kh-cli-plan.md section 7). Port of the console's `lib/business/share.ts` and
//! `share-sync.ts`: encrypted PDF upload to the share worker, `links.jsonl`, revoke, download
//! events into `events.jsonl`.
//!
//! Order (REF Review Focus 4): an upload failure commits nothing; an upload whose commit fails
//! is revoked again. Only the GitHub token travels to the worker (`Authorization`); the key
//! exists only in the returned URL and the repo's links file. The jsonl append/replace helpers
//! here mirror REF `appendJsonl`/`replaceJsonlLines` (D1 ports the shared ones in
//! `formats/business/jsonl.rs`; lane F may switch over).

use std::cell::{Cell, RefCell};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Map, Value};

use super::{Ctx, Outcome};
use crate::error::KhError;
use crate::formats::business::jsonl::parse_jsonl;
use crate::formats::business::paths::{
    BUSINESS_ROOT, BusinessPath, PROFILE_PATH, classify_business_path,
};
use crate::formats::business::records::{DocEvent, LinkRecord, RecordKind, key_order};
use crate::formats::business::validate::{validate_event, validate_link, validate_profile};
use crate::formats::business::yaml::parse_yaml;
use crate::formats::share_crypto::{encrypt_share_blob, new_share_key, parse_share_url, share_url};

pub const DEFAULT_SHARE_URL: &str = "https://docs.kaihuman.com";
pub const LINKS_PATH: &str = ".kh/business/links.jsonl";
pub const EVENTS_PATH: &str = ".kh/business/events.jsonl";
pub const UNREACHABLE_MESSAGE: &str = "The share service is not reachable.";
pub const INVALID_ANSWER_MESSAGE: &str =
    "The share service sent an answer that could not be used. Nothing was saved.";
pub const LINK_GONE_MESSAGE: &str = "This link is no longer in the repository.";
pub const NOT_SAVED_MESSAGE: &str =
    "The link could not be saved in the repository and was removed again.";

/// Server stamps can trail later visible events; each poll starts this far back (ids dedupe).
const OVERLAP_MS: i64 = 10 * 60 * 1000;
const PAGE: usize = 500;
const MAX_PAGES: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, serde::Serialize)]
pub struct SharedFile {
    pub token: String,
    pub label: String,
    pub business: String,
    pub kind: String,
    pub size: u64,
    pub created: String,
    pub expires: Option<String>,
    pub revoked: Option<String>,
    pub downloads: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, serde::Serialize)]
pub struct SharedEvent {
    pub id: String,
    pub token: String,
    #[serde(default)]
    pub label: String,
    pub at: String,
    pub client: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, serde::Serialize)]
pub struct FileList {
    pub files: Vec<SharedFile>,
    pub used: u64,
    pub quota: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadMeta {
    pub label: String,
    pub business: String,
    pub expires: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Uploaded {
    pub token: String,
    pub created: String,
    pub expires: Option<String>,
}

/// The share worker. Errors: unreachable = `Net`, 401/403 = `Auth`, 404 = `NotFound`, other
/// statuses = `Other` (the worker's `{"error":…}` text when it sent one).
pub trait ShareApi {
    fn upload(&self, blob: &[u8], meta: &UploadMeta) -> Result<Uploaded, KhError>;
    fn list(&self) -> Result<FileList, KhError>;
    fn revoke(&self, token: &str) -> Result<(), KhError>;
    fn events(&self, since: Option<&str>) -> Result<Vec<SharedEvent>, KhError>;
}

/// `encodeURIComponent`.
pub fn encode_component(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The origin of an `https:` URL (scheme + authority), else `None`. `http:` is accepted only for
/// a loopback host (tests and local workers).
pub fn service_origin(value: &str) -> Option<String> {
    let (scheme, rest) = value.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = rest[..end].to_ascii_lowercase();
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    // A port follows the last `:` only outside an IPv6 literal (`[::1]:8080`).
    let host = match authority.rsplit_once(':') {
        Some((h, port)) if !port.contains(']') => h,
        _ => authority.as_str(),
    };
    let loopback = matches!(host, "127.0.0.1" | "localhost" | "[::1]");
    match scheme.as_str() {
        "https" => Some(format!(
            "https://{}",
            authority.strip_suffix(":443").unwrap_or(&authority)
        )),
        "http" if loopback => Some(format!(
            "http://{}",
            authority.strip_suffix(":80").unwrap_or(&authority)
        )),
        _ => None,
    }
}

/// The worker client over HTTP (ureq).
pub struct HttpShareApi {
    agent: ureq::Agent,
    base: String,
    token: String,
}

impl HttpShareApi {
    pub fn new(base: &str, github_token: &str) -> Self {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(60)))
            // Only the configured service is ever called (revoke, upload).
            .max_redirects(0)
            .user_agent(concat!("kh/", env!("CARGO_PKG_VERSION")))
            .build()
            .into();
        HttpShareApi {
            agent,
            base: base.trim_end_matches('/').to_string(),
            token: github_token.to_string(),
        }
    }

    fn call(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, String)],
        body: Option<&[u8]>,
    ) -> Result<String, KhError> {
        let url = format!("{}{path}", self.base);
        let auth = format!("Bearer {}", self.token);
        let result = match method {
            "GET" => self.agent.get(&url).header("Authorization", &auth).call(),
            "DELETE" => self
                .agent
                .delete(&url)
                .header("Authorization", &auth)
                .call(),
            _ => {
                let mut r = self.agent.post(&url).header("Authorization", &auth);
                for (k, v) in headers {
                    r = r.header(*k, v);
                }
                r.send(body.unwrap_or_default())
            }
        };
        let mut resp = result.map_err(|_| KhError::Net(UNREACHABLE_MESSAGE.into()))?;
        let status = resp.status().as_u16();
        let text = resp
            .body_mut()
            .with_config()
            .limit(8 << 20)
            .read_to_string()
            .map_err(|_| KhError::Net(UNREACHABLE_MESSAGE.into()))?;
        if (200..300).contains(&status) {
            return Ok(text);
        }
        let message = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_else(|| format!("The share service answered {status}."));
        Err(match status {
            401 | 403 => KhError::Auth(message),
            404 => KhError::NotFound(message),
            _ => KhError::Other(message),
        })
    }

    fn json<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, KhError> {
        serde_json::from_str(text).map_err(|_| {
            KhError::Other("The share service sent an answer that could not be read.".into())
        })
    }
}

impl ShareApi for HttpShareApi {
    fn upload(&self, blob: &[u8], meta: &UploadMeta) -> Result<Uploaded, KhError> {
        let mut headers = vec![
            ("Content-Type", "application/octet-stream".to_string()),
            ("X-KH-Kind", "pdf".to_string()),
            ("X-KH-Label", meta.label.clone()),
            // Headers are byte strings; the worker decodes this to carry any Unicode name.
            ("X-KH-Business", encode_component(&meta.business)),
        ];
        if let Some(e) = &meta.expires {
            headers.push(("X-KH-Expires", e.clone()));
        }
        let text = self.call("POST", "/api/files", &headers, Some(blob))?;
        #[derive(Deserialize)]
        struct R {
            token: String,
            created: String,
            expires: Option<String>,
        }
        let r: R = Self::json(&text)?;
        Ok(Uploaded {
            token: r.token,
            created: r.created,
            expires: r.expires.filter(|e| !e.is_empty()),
        })
    }

    fn list(&self) -> Result<FileList, KhError> {
        Self::json(&self.call("GET", "/api/files", &[], None)?)
    }

    fn revoke(&self, token: &str) -> Result<(), KhError> {
        let path = format!("/api/files/{}", encode_component(token));
        self.call("DELETE", &path, &[], None).map(|_| ())
    }

    fn events(&self, since: Option<&str>) -> Result<Vec<SharedEvent>, KhError> {
        let query = since.map_or(String::new(), |s| format!("?since={}", encode_component(s)));
        #[derive(Deserialize)]
        struct R {
            events: Vec<SharedEvent>,
        }
        let r: R = Self::json(&self.call("GET", &format!("/api/events{query}"), &[], None)?)?;
        Ok(r.events)
    }
}

// --- jsonl helpers (REF jsonl.ts appendJsonl / replaceJsonlLines) ---------------------------

/// `JSON.stringify` with `order` first, then the other keys sorted; nulls kept, as TS does.
fn serialize(entry: &Map<String, Value>, order: &[&str]) -> String {
    let mut rest: Vec<&String> = entry
        .keys()
        .filter(|k| !order.contains(&k.as_str()))
        .collect();
    rest.sort();
    let keys = order.iter().copied().chain(rest.iter().map(|k| k.as_str()));
    let parts: Vec<String> = keys
        .filter_map(|k| {
            entry
                .get(k)
                .map(|v| format!("{}:{}", Value::String(k.to_string()), v))
        })
        .collect();
    format!("{{{}}}", parts.join(","))
}

fn to_map<T: serde::Serialize>(v: &T) -> Map<String, Value> {
    match serde_json::to_value(v) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    }
}

/// One entry per line, whatever the file ended with.
pub fn append_jsonl(text: &str, entry: &Map<String, Value>, order: &[&str]) -> String {
    let sep = if text.is_empty() || text.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    format!("{text}{sep}{}\n", serialize(entry, order))
}

/// A [`replace_jsonl_lines`] callback: `Some(new object)` rewrites the line.
pub type LineEdit<'a> = dyn FnMut(&Map<String, Value>) -> Option<Map<String, Value>> + 'a;

/// Only lines whose callback returns an object are rewritten; the rest stay byte-for-byte.
pub fn replace_jsonl_lines(text: &str, replace: &mut LineEdit<'_>, order: &[&str]) -> String {
    let lines: Vec<String> = text
        .split('\n')
        .enumerate()
        .map(|(i, raw)| {
            let bom = if i == 0 && raw.starts_with('\u{feff}') {
                "\u{feff}"
            } else {
                ""
            };
            let cr = if raw.ends_with('\r') { "\r" } else { "" };
            let body = &raw[bom.len()..raw.len() - cr.len()];
            if body.trim().is_empty() {
                return raw.to_string();
            }
            match serde_json::from_str::<Value>(body) {
                Ok(Value::Object(m)) => match replace(&m) {
                    Some(next) => format!("{bom}{}{cr}", serialize(&next, order)),
                    None => raw.to_string(),
                },
                _ => raw.to_string(),
            }
        })
        .collect();
    lines.join("\n")
}

// --- helpers --------------------------------------------------------------------------------

/// JS `Date#toISOString`: UTC, milliseconds, `Z`.
pub fn iso(ts: jiff::Timestamp) -> String {
    ts.strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// A ULID (Crockford base32: 48-bit ms time + 80 random bits).
pub fn ulid(ts: jiff::Timestamp) -> String {
    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut rnd = [0u8; 10];
    getrandom::fill(&mut rnd).expect("OS random source");
    let ms = u128::try_from(ts.as_millisecond().max(0)).unwrap_or(0) & ((1 << 48) - 1);
    let mut value = ms << 80;
    for (i, b) in rnd.iter().enumerate() {
        value |= u128::from(*b) << (8 * (9 - i));
    }
    (0..26)
        .rev()
        .map(|i| ALPHABET[((value >> (5 * i)) & 31) as usize] as char)
        .collect()
}

fn read_text(cx: &Ctx, path: &str) -> Result<String, KhError> {
    match cx.store.read(path)? {
        Some(f) => Ok(f.text()?.to_string()),
        None => Ok(String::new()),
    }
}

fn links_of(text: &str) -> Vec<LinkRecord> {
    parse_jsonl(text, validate_link)
        .0
        .into_iter()
        .map(|(_, l)| l)
        .collect()
}

/// The profile's name (shown on the landing page); no valid profile = `Invalid`.
pub fn business_name(cx: &Ctx) -> Result<String, KhError> {
    let text = read_text(cx, PROFILE_PATH)?;
    if text.is_empty() {
        return Err(KhError::Invalid(format!(
            "{PROFILE_PATH} is missing: enable business first"
        )));
    }
    let raw = parse_yaml(&text)
        .map_err(|_| KhError::Invalid(format!("{PROFILE_PATH} is not valid YAML")))?;
    let profile = validate_profile(&raw)
        .map_err(|_| KhError::Invalid(format!("{PROFILE_PATH} is not a valid profile")))?;
    Ok(profile.name)
}

/// The issued document `number`: its YAML path and PDF path.
pub fn find_issued(cx: &Ctx, number: &str) -> Result<(String, String), KhError> {
    let yaml = cx
        .store
        .tree()?
        .into_iter()
        .map(|e| e.path)
        .find(|p| {
            p.starts_with(BUSINESS_ROOT)
                && p.ends_with(&format!("/{number}.yaml"))
                && matches!(classify_business_path(p), BusinessPath::Issued { .. })
        })
        .ok_or_else(|| KhError::NotFound(format!("no issued document {number}")))?;
    let pdf = format!("{}.pdf", yaml.strip_suffix(".yaml").unwrap_or(&yaml));
    Ok((yaml, pdf))
}

fn is_token(t: &str) -> bool {
    t.len() == 22
        && t.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn is_day(s: &str) -> bool {
    s.parse::<jiff::civil::Date>().is_ok() && s.len() == 10
}

/// Keeps the kind (exit code) of a failed save, with [`NOT_SAVED_MESSAGE`] in front.
fn not_saved(e: KhError) -> KhError {
    let m = |c: String| format!("{NOT_SAVED_MESSAGE} ({c})");
    match e {
        KhError::Conflict(c) => KhError::Conflict(m(c)),
        KhError::Auth(c) => KhError::Auth(m(c)),
        KhError::Net(c) => KhError::Net(m(c)),
        other => KhError::Other(m(other.to_string())),
    }
}

// --- create ---------------------------------------------------------------------------------

/// Uploads `<number>.pdf` encrypted, then records the link in `links.jsonl` (one commit).
/// `expires` is a day (`YYYY-MM-DD`); the service keeps the link through its end in UTC.
pub fn create(
    cx: &Ctx,
    api: &dyn ShareApi,
    base_url: &str,
    number: &str,
    expires: Option<&str>,
) -> Result<Outcome, KhError> {
    if let Some(e) = expires
        && !is_day(e)
    {
        return Err(KhError::Usage(format!(
            "--expires {e}: expected YYYY-MM-DD"
        )));
    }
    let (_, pdf_path) = find_issued(cx, number)?;
    let business = business_name(cx)?;
    let pdf = cx
        .store
        .read(&pdf_path)?
        .ok_or_else(|| KhError::NotFound(format!("{pdf_path}: no PDF to share")))?;
    let key = new_share_key();
    let blob = encrypt_share_blob(&pdf.bytes, &key).map_err(KhError::Other)?;
    let uploaded = api.upload(
        &blob,
        &UploadMeta {
            label: number.to_string(),
            business,
            expires: expires.map(str::to_string),
        },
    )?;
    // A token outside the format would put whatever the service said into the link and repo.
    if !is_token(&uploaded.token) {
        let _ = api.revoke(&uploaded.token);
        return Err(KhError::Other(INVALID_ANSWER_MESSAGE.into()));
    }
    let url = share_url(base_url, &uploaded.token, &key);
    let record = LinkRecord {
        id: ulid(cx.now.timestamp()),
        doc: number.to_string(),
        url: url.clone(),
        created: iso(cx.now.timestamp()),
        expires: expires.map(|e| format!("{e}T23:59:59Z")),
        revoked: None,
    };
    let order = key_order(RecordKind::Link);
    let entry = to_map(&record);
    let saved = cx.store.edit(
        LINKS_PATH,
        &cx.message(format!("business: share link for {number}")),
        &|old| {
            let text = std::str::from_utf8(old.unwrap_or_default())
                .map_err(|_| KhError::Invalid(format!("{LINKS_PATH} is not UTF-8")))?;
            Ok(append_jsonl(text, &entry, &order).into_bytes())
        },
    );
    let commit = match saved {
        Ok(c) => c,
        Err(e) => {
            // Best effort: the file stays unreachable without the key, which nobody has.
            let _ = api.revoke(&uploaded.token);
            return Err(not_saved(e));
        }
    };
    let mut o = Outcome::new("share.create")
        .committed(&commit)
        .path(LINKS_PATH)
        .id(&record.id)
        .with("doc", number)
        .with("url", url)
        .with("token", uploaded.token);
    if let Some(e) = &record.expires {
        o = o.with("expires", e.as_str());
    }
    Ok(o)
}

// --- list -----------------------------------------------------------------------------------

/// The link records of `links.jsonl`, one object per link (`kind: "link"`).
pub fn list(cx: &Ctx) -> Result<Vec<Value>, KhError> {
    let text = read_text(cx, LINKS_PATH)?;
    Ok(links_of(&text)
        .into_iter()
        .map(|l| {
            let token = parse_share_url(&l.url).map(|u| u.token);
            let state = if l.revoked.is_some() {
                "revoked"
            } else {
                "active"
            };
            let mut m = Map::new();
            m.insert("kind".into(), "link".into());
            m.insert("path".into(), LINKS_PATH.into());
            m.insert("id".into(), l.id.into());
            m.insert("doc".into(), l.doc.into());
            m.insert("state".into(), state.into());
            m.insert("created".into(), l.created.into());
            m.insert("expires".into(), l.expires.into());
            m.insert("revoked".into(), l.revoked.into());
            m.insert("token".into(), token.into());
            m.insert("url".into(), l.url.into());
            Value::Object(m)
        })
        .collect())
}

// --- revoke ---------------------------------------------------------------------------------

/// Revokes on the service first (404 = already gone), then marks the lines `revoked` in one
/// commit. `ids` empty = every link not yet revoked (`--all`). A link on another service is an
/// error for a named id and skipped for `--all`.
pub fn revoke(
    cx: &Ctx,
    api: &dyn ShareApi,
    service: &str,
    ids: &[String],
) -> Result<Outcome, KhError> {
    let links = links_of(&read_text(cx, LINKS_PATH)?);
    let all = ids.is_empty();
    let mut targets: Vec<LinkRecord> = Vec::new();
    let mut skipped: Vec<Value> = Vec::new();
    if all {
        targets.extend(links.iter().filter(|l| l.revoked.is_none()).cloned());
    } else {
        for id in ids {
            let link = links
                .iter()
                .find(|l| &l.id == id)
                .ok_or_else(|| KhError::NotFound(format!("{id}: {LINK_GONE_MESSAGE}")))?;
            targets.push(link.clone());
        }
    }
    let mut revoke_ids: Vec<String> = Vec::new();
    // A service failure stops the loop; the links revoked before it are still recorded.
    let mut failure: Option<KhError> = None;
    for link in &targets {
        let Some(parsed) = parse_share_url(&link.url) else {
            if all {
                skipped.push(serde_json::json!({"id": link.id, "reason": "not a share link"}));
                continue;
            }
            return Err(KhError::Invalid(format!(
                "{}: this link in the repository is not a share link",
                link.id
            )));
        };
        // A 404 from another service would read as "already revoked" while the link stays live,
        // and a host read from the repository is never called.
        if parsed.host != service {
            let host = parsed
                .host
                .split_once("://")
                .map_or("", |(_, h)| h)
                .to_string();
            if all {
                skipped.push(
                    serde_json::json!({"id": link.id, "reason": format!("created on {host}")}),
                );
                continue;
            }
            return Err(KhError::Usage(format!(
                "This link was created on {host}. Switch the share service to {host} (KH_SHARE_URL) to revoke it."
            )));
        }
        match api.revoke(&parsed.token) {
            Ok(()) | Err(KhError::NotFound(_)) => {}
            Err(e) => {
                failure = Some(e);
                break;
            }
        }
        if link.revoked.is_none() {
            revoke_ids.push(link.id.clone());
        }
    }
    let stamp = iso(cx.now.timestamp());
    let order = key_order(RecordKind::Link);
    let docs: Vec<&str> = targets
        .iter()
        .filter(|l| revoke_ids.contains(&l.id))
        .map(|l| l.doc.as_str())
        .collect();
    let message = match docs.as_slice() {
        [one] => format!("business: revoke share link for {one}"),
        many => format!("business: revoke {} share links", many.len()),
    };
    let commit = cx.store.edit(LINKS_PATH, &cx.message(message), &|old| {
        let text = std::str::from_utf8(old.unwrap_or_default())
            .map_err(|_| KhError::Invalid(format!("{LINKS_PATH} is not UTF-8")))?;
        let found = RefCell::new(Vec::<String>::new());
        let next = replace_jsonl_lines(
            text,
            &mut |raw| {
                let id = raw.get("id").and_then(Value::as_str)?;
                if !revoke_ids.iter().any(|r| r == id) {
                    return None;
                }
                found.borrow_mut().push(id.to_string());
                let mut m = raw.clone();
                m.insert("revoked".into(), Value::String(stamp.clone()));
                Some(m)
            },
            &order,
        );
        if let Some(gone) = revoke_ids.iter().find(|r| !found.borrow().contains(r)) {
            return Err(KhError::NotFound(format!("{gone}: {LINK_GONE_MESSAGE}")));
        }
        Ok(next.into_bytes())
    })?;
    let mut o = Outcome::new("share.revoke")
        .committed(&commit)
        .path(LINKS_PATH)
        .with("revoked", revoke_ids.clone())
        .with("at", stamp.as_str());
    if let Some(e) = failure {
        if revoke_ids.is_empty() {
            return Err(e);
        }
        let note = format!(
            "; {} link(s) revoked before the failure are recorded, run it again for the rest",
            revoke_ids.len()
        );
        return Err(match e {
            KhError::Auth(m) => KhError::Auth(m + &note),
            KhError::Net(m) => KhError::Net(m + &note),
            other => KhError::Other(other.to_string() + &note),
        });
    }
    if let [one] = ids {
        o = o.id(one);
    }
    if !skipped.is_empty() {
        o = o.with("skipped", skipped);
    }
    Ok(o)
}

/// The worker's file list (`kh share list --remote`).
pub fn remote(api: &dyn ShareApi) -> Result<FileList, KhError> {
    api.list()
}

// --- sync -----------------------------------------------------------------------------------

/// New `downloaded` events: ids not in the events file yet, for tokens that have a link record.
pub fn download_events(
    existing: &str,
    server: &[SharedEvent],
    links: &[LinkRecord],
) -> Vec<DocEvent> {
    let mut seen: Vec<String> = parse_jsonl(existing, validate_event)
        .0
        .into_iter()
        .map(|(_, e)| e.id)
        .collect();
    let doc_of: Vec<(String, String)> = links
        .iter()
        .filter_map(|l| parse_share_url(&l.url).map(|u| (u.token, l.doc.clone())))
        .collect();
    let mut out = Vec::new();
    for e in server {
        let Some((_, doc)) = doc_of.iter().rev().find(|(t, _)| *t == e.token) else {
            continue;
        };
        if seen.contains(&e.id) {
            continue;
        }
        seen.push(e.id.clone());
        out.push(DocEvent {
            id: e.id.clone(),
            at: e.at.clone(),
            doc: doc.clone(),
            type_: "downloaded".into(),
            note: Some(e.client.clone()),
        });
    }
    out
}

fn since_of(events_text: &str) -> Option<String> {
    parse_jsonl(events_text, validate_event)
        .0
        .into_iter()
        .filter(|(_, e)| e.type_ == "downloaded")
        .filter_map(|(_, e)| e.at.parse::<jiff::Timestamp>().ok())
        .max()
        .and_then(|t| {
            t.checked_sub(jiff::SignedDuration::from_millis(OVERLAP_MS))
                .ok()
        })
        .map(iso)
}

/// Appends the service's new download events to `events.jsonl` in one commit; nothing new = no
/// commit. A full page (500) is followed by the next one from its last event, 1 ms back (ids
/// dedupe), up to 20 pages. Deviation: the service is asked once, before the edit (TS asks inside
/// it); a conflict retry re-reads both files and re-dedupes the fetched events.
pub fn sync(cx: &Ctx, api: &dyn ShareApi) -> Result<Outcome, KhError> {
    let mut fetched: Vec<SharedEvent> = Vec::new();
    let mut cursor = since_of(&read_text(cx, EVENTS_PATH)?);
    for _ in 0..MAX_PAGES {
        let page = api.events(cursor.as_deref())?;
        let full = page.len() >= PAGE;
        let last = page.last().map(|e| e.at.clone());
        fetched.extend(page);
        let Some(last) = last.filter(|_| full) else {
            break;
        };
        let Ok(at) = last.parse::<jiff::Timestamp>() else {
            break;
        };
        cursor = at
            .checked_sub(jiff::SignedDuration::from_millis(1))
            .ok()
            .map(iso);
    }
    let order = key_order(RecordKind::Event);
    let build = |events: &str, links: &str| -> String {
        download_events(events, &fetched, &links_of(links))
            .iter()
            .fold(events.to_string(), |acc, e| {
                append_jsonl(&acc, &to_map(e), &order)
            })
    };
    let preview = download_events(
        &read_text(cx, EVENTS_PATH)?,
        &fetched,
        &links_of(&read_text(cx, LINKS_PATH)?),
    )
    .len();
    let added = Cell::new(0usize);
    let commit = cx.store.edit_many(
        &[EVENTS_PATH, LINKS_PATH],
        &cx.message(format!("business: {preview} downloads")),
        &|files| {
            let text = |i: usize| -> Result<String, KhError> {
                match &files[i] {
                    Some(f) => Ok(f.text()?.to_string()),
                    None => Ok(String::new()),
                }
            };
            let (events, links) = (text(0)?, text(1)?);
            let next = build(&events, &links);
            added.set(download_events(&events, &fetched, &links_of(&links)).len());
            if next == events {
                return Ok(Vec::new());
            }
            Ok(vec![(EVENTS_PATH.to_string(), Some(next.into_bytes()))])
        },
    )?;
    Ok(Outcome::new("share.sync")
        .committed(&commit)
        .path(EVENTS_PATH)
        .with("added", added.get())
        .with("fetched", fetched.len()))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;
    use crate::formats::share_crypto::decrypt_share_blob;
    use crate::store::mem::MemStore;

    const PROFILE: &str = "name: Jana Beispiel\naddress:\n  street: Musterweg 1\n  postcode: \"10115\"\n  city: Berlin\n  country: DE\nvat_id: DE123456789\ncontact:\n  name: Jana Beispiel\n  email: jana@example.com\nbank:\n  iban: DE89370400440532013000\njurisdiction: de\nvat_regime: regular\ncurrency: EUR\nlanguage: de\npayment_terms_days: 14\ndefault_vat_rate: \"19\"\n";
    const INVOICE: &str = ".kh/business/invoices/2026/RE-2026-0001.yaml";
    const PDF: &str = ".kh/business/invoices/2026/RE-2026-0001.pdf";
    const HOST: &str = "https://docs.kaihuman.com";
    const TOKEN: &str = "AAAAAAAAAAAAAAAAAAAAAA";

    #[derive(Default)]
    struct Fake {
        token: Option<String>,
        upload_err: Option<KhError>,
        revoke_err: Option<KhError>,
        pages: Vec<Vec<SharedEvent>>,
        uploads: RefCell<Vec<(Vec<u8>, UploadMeta)>>,
        revoked: RefCell<Vec<String>>,
        asked: RefCell<Vec<Option<String>>>,
    }

    impl ShareApi for Fake {
        fn upload(&self, blob: &[u8], meta: &UploadMeta) -> Result<Uploaded, KhError> {
            if let Some(e) = &self.upload_err {
                return Err(e.clone());
            }
            self.uploads
                .borrow_mut()
                .push((blob.to_vec(), meta.clone()));
            Ok(Uploaded {
                token: self.token.clone().unwrap_or(TOKEN.into()),
                created: "2026-12-12T10:00:00.000Z".into(),
                expires: meta.expires.clone(),
            })
        }
        fn list(&self) -> Result<FileList, KhError> {
            Ok(FileList {
                files: vec![],
                used: 0,
                quota: 10,
            })
        }
        fn revoke(&self, token: &str) -> Result<(), KhError> {
            self.revoked.borrow_mut().push(token.into());
            match &self.revoke_err {
                Some(e) => Err(e.clone()),
                None => Ok(()),
            }
        }
        fn events(&self, since: Option<&str>) -> Result<Vec<SharedEvent>, KhError> {
            let n = self.asked.borrow().len();
            self.asked.borrow_mut().push(since.map(str::to_string));
            Ok(self.pages.get(n).cloned().unwrap_or_default())
        }
    }

    fn now() -> jiff::Zoned {
        "2026-12-12T10:00:00Z[UTC]".parse().unwrap()
    }

    fn store() -> MemStore {
        let s = MemStore::with(&[
            (".kh/business/business.yaml", PROFILE),
            (INVOICE, "number: RE-2026-0001\n"),
        ]);
        s.set(PDF, b"%PDF-1.7 hello");
        s
    }

    fn link_line(id: &str, token: &str, doc: &str, host: &str) -> String {
        let key = "k".repeat(43);
        format!(
            "{{\"id\":\"{id}\",\"doc\":\"{doc}\",\"url\":\"{host}/d/{token}#{key}\",\"created\":\"2026-10-26T10:00:00Z\"}}\n"
        )
    }

    // --- createShareLink

    #[test]
    fn create_encrypts_the_pdf_uploads_and_commits_a_link_that_parses_back() {
        let s = store();
        let api = Fake::default();
        let o = create(&Ctx::new(&s, now()), &api, HOST, "RE-2026-0001", None).unwrap();
        let (blob, meta) = api.uploads.borrow()[0].clone();
        assert_eq!(
            meta,
            UploadMeta {
                label: "RE-2026-0001".into(),
                business: "Jana Beispiel".into(),
                expires: None
            }
        );
        let url = o.data["url"].as_str().unwrap().to_string();
        let parsed = parse_share_url(&url).unwrap();
        assert_eq!(parsed.host, HOST);
        assert_eq!(parsed.token, TOKEN);
        assert_eq!(
            decrypt_share_blob(&blob, &parsed.key).unwrap(),
            b"%PDF-1.7 hello"
        );
        let text = s.text(LINKS_PATH).unwrap();
        let links = links_of(&text);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].url, url);
        assert_eq!(links[0].doc, "RE-2026-0001");
        assert_eq!(links[0].created, "2026-12-12T10:00:00.000Z");
        assert!(
            crate::formats::business::ids::is_ulid(&links[0].id),
            "{}",
            links[0].id
        );
        assert!(text.starts_with(&format!("{{\"id\":\"{}\",\"doc\":", links[0].id)));
        assert_eq!(
            s.commits(),
            vec![(
                "business: share link for RE-2026-0001".into(),
                vec![LINKS_PATH.into()]
            )]
        );
    }

    #[test]
    fn create_sends_and_records_the_expiry() {
        let s = store();
        let api = Fake::default();
        create(
            &Ctx::new(&s, now()),
            &api,
            HOST,
            "RE-2026-0001",
            Some("2026-12-31"),
        )
        .unwrap();
        assert_eq!(
            api.uploads.borrow()[0].1.expires.as_deref(),
            Some("2026-12-31")
        );
        assert_eq!(
            links_of(&s.text(LINKS_PATH).unwrap())[0].expires.as_deref(),
            Some("2026-12-31T23:59:59Z")
        );
        assert!(matches!(
            create(
                &Ctx::new(&s, now()),
                &api,
                HOST,
                "RE-2026-0001",
                Some("31.12.2026")
            ),
            Err(KhError::Usage(_))
        ));
    }

    #[test]
    fn create_appends_after_existing_lines_without_final_newline() {
        let s = store();
        s.set(
            LINKS_PATH,
            link_line("01M5XK7A00R2TQ8E9ZYPNMWD04", "x", "AN-2026-001", HOST)
                .trim_end()
                .as_bytes(),
        );
        create(
            &Ctx::new(&s, now()),
            &Fake::default(),
            HOST,
            "RE-2026-0001",
            None,
        )
        .unwrap();
        assert_eq!(links_of(&s.text(LINKS_PATH).unwrap()).len(), 2);
    }

    #[test]
    fn create_revokes_the_upload_when_the_commit_fails() {
        let s = store();
        s.interfere(LINKS_PATH, b"a\n");
        s.interfere(LINKS_PATH, b"b\n");
        let api = Fake::default();
        let e = create(&Ctx::new(&s, now()), &api, HOST, "RE-2026-0001", None).unwrap_err();
        assert!(
            matches!(&e, KhError::Conflict(m) if m.starts_with(NOT_SAVED_MESSAGE)),
            "{e:?}"
        );
        assert_eq!(*api.revoked.borrow(), vec![TOKEN.to_string()]);
        assert!(s.commits().is_empty());
    }

    #[test]
    fn create_reports_the_commit_failure_when_the_revoke_fails_too() {
        let s = store();
        s.interfere(LINKS_PATH, b"a\n");
        s.interfere(LINKS_PATH, b"b\n");
        let api = Fake {
            revoke_err: Some(KhError::Net("down".into())),
            ..Fake::default()
        };
        let e = create(&Ctx::new(&s, now()), &api, HOST, "RE-2026-0001", None).unwrap_err();
        assert!(e.to_string().contains(NOT_SAVED_MESSAGE));
    }

    #[test]
    fn create_refuses_a_malformed_token_before_committing() {
        let s = store();
        let api = Fake {
            token: Some("../evil".into()),
            ..Fake::default()
        };
        let e = create(&Ctx::new(&s, now()), &api, HOST, "RE-2026-0001", None).unwrap_err();
        assert_eq!(
            e.to_string(),
            KhError::Other(INVALID_ANSWER_MESSAGE.into()).to_string()
        );
        assert_eq!(*api.revoked.borrow(), vec!["../evil".to_string()]);
        assert_eq!(s.text(LINKS_PATH), None);
    }

    #[test]
    fn create_commits_nothing_when_the_upload_fails() {
        let s = store();
        let api = Fake {
            upload_err: Some(KhError::Net(UNREACHABLE_MESSAGE.into())),
            ..Fake::default()
        };
        let e = create(&Ctx::new(&s, now()), &api, HOST, "RE-2026-0001", None).unwrap_err();
        assert!(matches!(e, KhError::Net(_)));
        assert!(s.commits().is_empty());
        assert!(api.revoked.borrow().is_empty());
    }

    #[test]
    fn create_needs_the_document_and_its_pdf() {
        let s = store();
        let api = Fake::default();
        assert!(matches!(
            create(&Ctx::new(&s, now()), &api, HOST, "RE-2026-0009", None),
            Err(KhError::NotFound(_))
        ));
        let s = MemStore::with(&[(".kh/business/business.yaml", PROFILE), (INVOICE, "x")]);
        assert!(matches!(
            create(&Ctx::new(&s, now()), &api, HOST, "RE-2026-0001", None),
            Err(KhError::NotFound(_))
        ));
        assert!(api.uploads.borrow().is_empty());
    }

    // --- revokeShareLink

    const L1: &str = "01M5XK7A00R2TQ8E9ZYPNMWD04";
    const L2: &str = "01M5XK7A00R2TQ8E9ZYPNMWD05";

    fn with_links(lines: &[String]) -> MemStore {
        let s = store();
        s.set(LINKS_PATH, lines.concat().as_bytes());
        s
    }

    #[test]
    fn revoke_refuses_a_link_from_another_service() {
        let s = with_links(&[link_line(
            L1,
            TOKEN,
            "RE-2026-0001",
            "https://other.example",
        )]);
        let api = Fake::default();
        let e = revoke(&Ctx::new(&s, now()), &api, HOST, &[L1.into()]).unwrap_err();
        assert!(e.to_string().contains("other.example"), "{e}");
        assert!(api.revoked.borrow().is_empty());
        assert!(s.commits().is_empty());
    }

    #[test]
    fn revoke_treats_404_as_revoked_and_marks_the_right_line_only() {
        let s = with_links(&[
            link_line(L1, TOKEN, "RE-2026-0001", HOST),
            link_line(L2, "BBBBBBBBBBBBBBBBBBBBBB", "AN-2026-001", HOST),
        ]);
        let api = Fake {
            revoke_err: Some(KhError::NotFound("gone".into())),
            ..Fake::default()
        };
        revoke(&Ctx::new(&s, now()), &api, HOST, &[L1.into()]).unwrap();
        let text = s.text(LINKS_PATH).unwrap();
        let lines: Vec<&str> = text.trim_end().split('\n').collect();
        assert!(
            lines[0].ends_with(",\"revoked\":\"2026-12-12T10:00:00.000Z\"}"),
            "{}",
            lines[0]
        );
        assert_eq!(
            format!("{}\n", lines[1]),
            link_line(L2, "BBBBBBBBBBBBBBBBBBBBBB", "AN-2026-001", HOST)
        );
        assert_eq!(
            s.commits()[0].0,
            "business: revoke share link for RE-2026-0001"
        );
    }

    #[test]
    fn revoke_commits_nothing_when_the_service_refuses_or_is_down() {
        for err in [
            KhError::Auth("forbidden".into()),
            KhError::Net("down".into()),
        ] {
            let s = with_links(&[link_line(L1, TOKEN, "RE-2026-0001", HOST)]);
            let api = Fake {
                revoke_err: Some(err),
                ..Fake::default()
            };
            assert!(revoke(&Ctx::new(&s, now()), &api, HOST, &[L1.into()]).is_err());
            assert!(s.commits().is_empty());
        }
    }

    #[test]
    fn revoke_refuses_a_link_no_longer_in_the_repository() {
        let s = with_links(&[link_line(L1, TOKEN, "RE-2026-0001", HOST)]);
        let e = revoke(&Ctx::new(&s, now()), &Fake::default(), HOST, &[L2.into()]).unwrap_err();
        assert!(matches!(e, KhError::NotFound(m) if m.contains(LINK_GONE_MESSAGE)));
        s.interfere(LINKS_PATH, b"");
        let e = revoke(&Ctx::new(&s, now()), &Fake::default(), HOST, &[L1.into()]).unwrap_err();
        assert!(matches!(e, KhError::NotFound(m) if m.contains(LINK_GONE_MESSAGE)));
    }

    #[test]
    fn revoke_all_revokes_active_links_of_this_service_in_one_commit() {
        let other = "CCCCCCCCCCCCCCCCCCCCCC";
        let s = with_links(&[
            link_line(L1, TOKEN, "RE-2026-0001", HOST),
            link_line(L2, "BBBBBBBBBBBBBBBBBBBBBB", "AN-2026-001", HOST),
            link_line(
                "01M5XK7A00R2TQ8E9ZYPNMWD06",
                other,
                "RE-2026-0002",
                "https://other.example",
            ),
        ]);
        let api = Fake::default();
        let o = revoke(&Ctx::new(&s, now()), &api, HOST, &[]).unwrap();
        assert_eq!(o.data["revoked"], serde_json::json!([L1, L2]));
        assert_eq!(o.data["skipped"].as_array().unwrap().len(), 1);
        assert_eq!(api.revoked.borrow().len(), 2);
        assert_eq!(s.commits().len(), 1);
        assert_eq!(s.commits()[0].0, "business: revoke 2 share links");
        let again = revoke(&Ctx::new(&s, now()), &api, HOST, &[]).unwrap();
        assert_eq!(again.commit, None);
        assert_eq!(s.commits().len(), 1);
    }

    #[test]
    fn revoke_all_records_what_was_revoked_before_a_failure() {
        struct Flaky(RefCell<usize>);
        impl ShareApi for Flaky {
            fn upload(&self, _: &[u8], _: &UploadMeta) -> Result<Uploaded, KhError> {
                unreachable!()
            }
            fn list(&self) -> Result<FileList, KhError> {
                unreachable!()
            }
            fn revoke(&self, _: &str) -> Result<(), KhError> {
                *self.0.borrow_mut() += 1;
                if *self.0.borrow() == 2 {
                    return Err(KhError::Net("down".into()));
                }
                Ok(())
            }
            fn events(&self, _: Option<&str>) -> Result<Vec<SharedEvent>, KhError> {
                unreachable!()
            }
        }
        let s = with_links(&[
            link_line(L1, TOKEN, "RE-2026-0001", HOST),
            link_line(L2, "BBBBBBBBBBBBBBBBBBBBBB", "AN-2026-001", HOST),
        ]);
        let e = revoke(&Ctx::new(&s, now()), &Flaky(RefCell::new(0)), HOST, &[]).unwrap_err();
        assert!(
            matches!(&e, KhError::Net(m) if m.contains("1 link(s) revoked")),
            "{e:?}"
        );
        let links = links_of(&s.text(LINKS_PATH).unwrap());
        assert!(links[0].revoked.is_some());
        assert!(links[1].revoked.is_none());
    }

    #[test]
    fn list_reads_links_with_state_and_token() {
        let s = with_links(&[link_line(L1, TOKEN, "RE-2026-0001", HOST)]);
        let items = list(&Ctx::new(&s, now())).unwrap();
        assert_eq!(items[0]["kind"], "link");
        assert_eq!(items[0]["state"], "active");
        assert_eq!(items[0]["token"], TOKEN);
    }

    // --- share-sync

    fn ev(id: &str, token: &str, at: &str) -> SharedEvent {
        SharedEvent {
            id: id.into(),
            token: token.into(),
            label: String::new(),
            at: at.into(),
            client: "browser".into(),
        }
    }

    fn links() -> Vec<LinkRecord> {
        links_of(&link_line(L1, TOKEN, "RE-2026-0001", HOST))
    }

    #[test]
    fn download_events_map_token_to_doc_and_keep_the_client_as_note() {
        let out = download_events(
            "",
            &[ev(
                "01M5XK7A00R2TQ8E9ZYPNMWE01",
                TOKEN,
                "2026-11-01T10:00:00.000Z",
            )],
            &links(),
        );
        assert_eq!(
            out,
            vec![DocEvent {
                id: "01M5XK7A00R2TQ8E9ZYPNMWE01".into(),
                at: "2026-11-01T10:00:00.000Z".into(),
                doc: "RE-2026-0001".into(),
                type_: "downloaded".into(),
                note: Some("browser".into())
            }]
        );
    }

    #[test]
    fn download_events_skip_known_ids_repeats_and_unknown_tokens() {
        let a = ev(
            "01M5XK7A00R2TQ8E9ZYPNMWE01",
            TOKEN,
            "2026-11-01T10:00:00.000Z",
        );
        let b = ev(
            "01M5XK7A00R2TQ8E9ZYPNMWE02",
            TOKEN,
            "2026-11-01T11:00:00.000Z",
        );
        let c = ev(
            "01M5XK7A00R2TQ8E9ZYPNMWE03",
            "ZZZZZZZZZZZZZZZZZZZZZZ",
            "2026-11-01T11:00:00.000Z",
        );
        let existing = "{\"id\":\"01M5XK7A00R2TQ8E9ZYPNMWE01\",\"at\":\"2026-11-01T10:00:00.000Z\",\"doc\":\"RE-2026-0001\",\"type\":\"downloaded\",\"note\":\"browser\"}\n";
        let out = download_events(existing, &[a, b.clone(), b, c], &links());
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].id, "01M5XK7A00R2TQ8E9ZYPNMWE02");
    }

    fn sync_store(events: &str) -> MemStore {
        let s = with_links(&[link_line(L1, TOKEN, "RE-2026-0001", HOST)]);
        if !events.is_empty() {
            s.set(EVENTS_PATH, events.as_bytes());
        }
        s
    }

    #[test]
    fn sync_asks_from_10_minutes_before_the_latest_download_or_from_the_start() {
        let s = sync_store(
            "{\"id\":\"01M5XK7A00R2TQ8E9ZYPNMWE01\",\"at\":\"2026-11-01T10:00:00.000Z\",\"doc\":\"RE-2026-0001\",\"type\":\"downloaded\",\"note\":\"bot\"}\n",
        );
        let api = Fake::default();
        sync(&Ctx::new(&s, now()), &api).unwrap();
        assert_eq!(
            *api.asked.borrow(),
            vec![Some("2026-11-01T09:50:00.000Z".to_string())]
        );
        let s = sync_store("");
        let api = Fake::default();
        let o = sync(&Ctx::new(&s, now()), &api).unwrap();
        assert_eq!(*api.asked.borrow(), vec![None]);
        assert_eq!(o.commit, None);
        assert!(s.commits().is_empty());
    }

    #[test]
    fn sync_appends_the_new_events_in_one_commit() {
        let s = sync_store("");
        let api = Fake {
            pages: vec![vec![
                ev(
                    "01M5XK7A00R2TQ8E9ZYPNMWE01",
                    TOKEN,
                    "2026-11-01T10:00:00.000Z",
                ),
                ev(
                    "01M5XK7A00R2TQ8E9ZYPNMWE02",
                    TOKEN,
                    "2026-11-01T11:00:00.000Z",
                ),
            ]],
            ..Fake::default()
        };
        let o = sync(&Ctx::new(&s, now()), &api).unwrap();
        assert_eq!(o.data["added"], 2);
        assert_eq!(
            s.commits(),
            vec![("business: 2 downloads".into(), vec![EVENTS_PATH.into()])]
        );
        let text = s.text(EVENTS_PATH).unwrap();
        let lines: Vec<&str> = text.trim_end().split('\n').collect();
        assert_eq!(
            lines[0],
            "{\"id\":\"01M5XK7A00R2TQ8E9ZYPNMWE01\",\"at\":\"2026-11-01T10:00:00.000Z\",\"doc\":\"RE-2026-0001\",\"type\":\"downloaded\",\"note\":\"browser\"}"
        );
        assert_eq!(lines.len(), 2);
    }

    #[test]
    fn sync_pages_past_a_full_page_and_stops_after_20() {
        let other: Vec<SharedEvent> = (0..PAGE)
            .map(|i| {
                ev(
                    &format!("X{i}"),
                    "ZZZZZZZZZZZZZZZZZZZZZZ",
                    "2026-11-02T10:00:00.000Z",
                )
            })
            .collect();
        let s = sync_store("");
        let api = Fake {
            pages: vec![
                other.clone(),
                vec![ev(
                    "01M5XK7A00R2TQ8E9ZYPNMWE09",
                    TOKEN,
                    "2026-11-02T10:00:00.000Z",
                )],
            ],
            ..Fake::default()
        };
        let o = sync(&Ctx::new(&s, now()), &api).unwrap();
        assert_eq!(o.data["added"], 1);
        assert_eq!(
            api.asked.borrow()[1].as_deref(),
            Some("2026-11-02T09:59:59.999Z")
        );
        let api = Fake {
            pages: vec![other; 25],
            ..Fake::default()
        };
        sync(&Ctx::new(&sync_store(""), now()), &api).unwrap();
        assert_eq!(api.asked.borrow().len(), MAX_PAGES);
    }

    #[test]
    fn sync_re_reads_and_re_dedupes_after_a_conflict() {
        let s = sync_store("");
        let line = "{\"id\":\"01M5XK7A00R2TQ8E9ZYPNMWE01\",\"at\":\"2026-11-01T10:00:00.000Z\",\"doc\":\"RE-2026-0001\",\"type\":\"downloaded\",\"note\":\"browser\"}\n";
        s.interfere(EVENTS_PATH, line.as_bytes());
        let api = Fake {
            pages: vec![vec![
                ev(
                    "01M5XK7A00R2TQ8E9ZYPNMWE01",
                    TOKEN,
                    "2026-11-01T10:00:00.000Z",
                ),
                ev(
                    "01M5XK7A00R2TQ8E9ZYPNMWE02",
                    TOKEN,
                    "2026-11-01T11:00:00.000Z",
                ),
            ]],
            ..Fake::default()
        };
        let o = sync(&Ctx::new(&s, now()), &api).unwrap();
        assert_eq!(o.data["added"], 1);
        let text = s.text(EVENTS_PATH).unwrap();
        assert_eq!(text.matches("01M5XK7A00R2TQ8E9ZYPNMWE01").count(), 1);
        assert_eq!(text.lines().count(), 2);
        assert_eq!(api.asked.borrow().len(), 1);
    }

    #[test]
    fn helpers_encode_origin_and_ulid() {
        assert_eq!(
            encode_component("Jana & Söhne/x"),
            "Jana%20%26%20S%C3%B6hne%2Fx"
        );
        assert_eq!(
            service_origin("https://Docs.example.com:443/path?q#f").as_deref(),
            Some("https://docs.example.com")
        );
        assert_eq!(service_origin("http://docs.example.com"), None);
        assert_eq!(
            service_origin("http://[::1]").as_deref(),
            Some("http://[::1]")
        );
        assert_eq!(
            service_origin("http://[::1]:8080").as_deref(),
            Some("http://[::1]:8080")
        );
        assert_eq!(
            service_origin("http://127.0.0.1:9/x").as_deref(),
            Some("http://127.0.0.1:9")
        );
        let u = ulid(now().timestamp());
        assert_eq!(u.len(), 26);
        assert!(u.starts_with("01M9"), "{u}");
        assert!(crate::formats::business::ids::is_ulid(&u));
    }
}
