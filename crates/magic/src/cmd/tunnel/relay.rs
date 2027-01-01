//! `setup`, `status` and `remove`: the relay in the owner's Cloudflare account, through
//! Cloudflare's own CLI `cf` (pinned, from a lock file, in a folder that is deleted again).

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use zeroize::Zeroizing;

use crate::cmd::common::have;
use crate::cmd::drive::{Coded, coded};
use crate::cmd::env;

const SECRET: &str = "tunnel";
const VAR: &str = "MAGIC_TUNNEL_TOKEN";
/// Marks the DNS record as made here; `remove` deletes no other.
const COMMENT: &str = "magic tunnel";
const WORKER: &str = "magic-tunnel";
/// Cloudflare's placeholder for names that only a Worker answers.
const PLACEHOLDER: &str = "100::";

const FILES: [(&str, &str); 5] = [
    ("worker.js", include_str!("relay/worker.js")),
    (
        "cloudflare.config.ts",
        include_str!("relay/cloudflare.config.ts"),
    ),
    ("vite.config.js", include_str!("relay/vite.config.js")),
    ("package.json", include_str!("relay/package.json")),
    ("package-lock.json", include_str!("relay/package-lock.json")),
];

fn fail(e: impl std::fmt::Display) -> Coded {
    coded(1, e.to_string())
}

/// The content of the ee file: a line to source, so that `ee exec tunnel` works too.
fn token_in(text: &str) -> Option<&str> {
    text.lines()
        .find_map(|l| l.trim().strip_prefix(VAR)?.strip_prefix('='))
        .map(|t| t.trim().trim_matches(['"', '\'']))
        .filter(|t| t.len() >= 20 && t.bytes().all(|b| b.is_ascii_graphic()))
}

pub fn token() -> Result<Zeroizing<String>, Coded> {
    if let Ok(t) = std::env::var(VAR)
        && !t.is_empty()
    {
        return Ok(Zeroizing::new(t));
    }
    if !env::has_secret(SECRET) {
        return Err(coded(3, "no token here: run `magic tunnel setup`"));
    }
    let bytes = env::read_secret(SECRET).map_err(|e| coded(e.code.code(), e.msg))?;
    std::str::from_utf8(&bytes)
        .ok()
        .and_then(token_in)
        .map(|t| Zeroizing::new(t.to_owned()))
        .ok_or_else(|| coded(1, "the ee file `tunnel` has no usable token"))
}

fn sha256_hex(s: &str) -> String {
    Sha256::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The project of the relay in a folder of its own, with its tools.
struct Project {
    dir: TempDir,
}

impl Project {
    fn new(domain: &str) -> Result<Project, Coded> {
        if !have("npm") {
            return Err(coded(1, "npm not found: install Node.js"));
        }
        let dir = tempfile::Builder::new()
            .prefix("magic-tunnel-")
            .tempdir()
            .map_err(fail)?;
        for (name, text) in FILES {
            let text = text.replace("@DOMAIN@", domain);
            std::fs::write(dir.path().join(name), text).map_err(fail)?;
        }
        eprintln!("Getting Cloudflare's tools (about 280 MB, deleted afterwards)…");
        // No install scripts: nothing here needs one.
        let ok = Command::new("npm")
            .args(["ci", "--ignore-scripts", "--no-audit", "--no-fund"])
            .current_dir(dir.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .status()
            .map_err(fail)?
            .success();
        if !ok {
            return Err(coded(1, "npm ci failed"));
        }
        Ok(Project { dir })
    }

    fn cf(&self, args: &[&str]) -> Command {
        let mut c = Command::new(self.dir.path().join("node_modules/.bin/cf"));
        c.args(args).current_dir(self.dir.path());
        c
    }

    /// Runs `cf` and reads the JSON it prints.
    fn ask(&self, args: &[&str]) -> Result<Value, Coded> {
        let out = self
            .cf(args)
            .stdin(Stdio::null())
            .stderr(Stdio::inherit())
            .output()
            .map_err(fail)?;
        if !out.status.success() {
            return Err(coded(1, format!("cf {} failed", args[..2].join(" "))));
        }
        serde_json::from_slice(&out.stdout)
            .map_err(|_| coded(1, format!("cf {}: unexpected answer", args[..2].join(" "))))
    }

    fn sign_in(&self) -> Result<(), Coded> {
        let known = |v: Value| v.get("authenticated").and_then(Value::as_bool) != Some(false);
        if self.ask(&["auth", "whoami"]).map(known).unwrap_or(false) {
            return Ok(());
        }
        let _ = self.cf(&["auth", "login"]).status();
        if self.ask(&["auth", "whoami"]).map(known).unwrap_or(false) {
            return Ok(());
        }
        Err(coded(1, "not signed in to Cloudflare"))
    }

    fn records(&self, domain: &str) -> Result<Vec<Value>, Coded> {
        let name = format!("*.{domain}");
        match self.ask(&["dns", "records", "list", "--zone", domain, "--name", &name])? {
            Value::Array(a) => Ok(a),
            mut v => match v["result"].take() {
                Value::Array(a) => Ok(a),
                _ => Err(coded(1, "cf dns records: unexpected answer")),
            },
        }
    }
}

#[derive(Debug, PartialEq)]
enum Dns {
    Create,
    Keep,
    /// The record leads somewhere without Cloudflare in between.
    Foreign(String),
}

/// What to do about `*.domain`, given the records of that name.
fn dns(records: &[Value]) -> Dns {
    let address = |r: &&Value| matches!(r["type"].as_str(), Some("A" | "AAAA" | "CNAME"));
    let all: Vec<&Value> = records.iter().filter(address).collect();
    match all.iter().find(|r| r["proxied"] != json!(true)) {
        Some(r) => Dns::Foreign(r["content"].as_str().unwrap_or("?").into()),
        None if all.is_empty() => Dns::Create,
        None => Dns::Keep,
    }
}

pub struct Setup {
    pub domain: String,
    pub new_token: bool,
}

/// Uploads the relay. Returns the token; the new address may need a moment (`wait`).
pub fn setup(s: &Setup) -> Result<Zeroizing<String>, Coded> {
    let domain = &s.domain;
    let project = Project::new(domain)?;
    project.sign_in()?;
    let records = dns(&project.records(domain)?);
    if let Dns::Foreign(to) = &records {
        return Err(coded(
            1,
            format!(
                "*.{domain} leads to {to}, not through Cloudflare. Use another domain, or switch that record to \"Proxied\"."
            ),
        ));
    }
    let token = if s.new_token || !env::has_secret(SECRET) {
        let t = Zeroizing::new(super::random_hex(32));
        let line = Zeroizing::new(format!("{VAR}={}\n", t.as_str()));
        env::replace_secret(SECRET, line.as_bytes()).map_err(|e| coded(e.code.code(), e.msg))?;
        t
    } else {
        token()?
    };
    // Only the hash leaves this computer.
    let secrets = project.dir.path().join("secrets.json");
    let hash = json!({ "TOKEN_SHA256": sha256_hex(&token) });
    std::fs::write(&secrets, hash.to_string()).map_err(fail)?;
    let deployed = project
        .cf(&["deploy", "--secrets-file", "secrets.json"])
        .stdin(Stdio::null())
        .stdout(std::io::stderr())
        .status()
        .map_err(fail)?;
    if !deployed.success() {
        return Err(coded(1, "cf deploy failed; nothing else was changed"));
    }
    if records == Dns::Create {
        let body = json!({
            "type": "AAAA", "name": "*", "content": PLACEHOLDER,
            "proxied": true, "ttl": 1, "comment": COMMENT,
        })
        .to_string();
        project.ask(&[
            "dns", "records", "create", "--zone", domain, "--body", &body,
        ])?;
    }
    Ok(token)
}

pub fn wait(domain: &str, token: &str) -> Result<(), Coded> {
    eprintln!("Waiting for the relay…");
    let began = Instant::now();
    loop {
        match status(domain, token) {
            Ok(()) => return Ok(()),
            Err(e) if began.elapsed() > Duration::from_secs(90) => {
                return Err(coded(
                    1,
                    format!(
                        "the relay is uploaded but does not answer yet ({e}). A new address can take some minutes: try `magic tunnel status`."
                    ),
                ));
            }
            Err(_) => std::thread::sleep(Duration::from_secs(3)),
        }
    }
}

/// `Ok` = the relay runs and knows this token.
pub fn status(domain: &str, token: &str) -> Result<(), String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(10)))
        .http_status_as_error(false)
        .max_redirects(0)
        .build()
        .into();
    let mut answer = agent
        .get(format!("https://relay-tunnel.{domain}/status"))
        .header("authorization", format!("Bearer {token}"))
        .call()
        .map_err(|e| e.to_string())?;
    let body = answer.body_mut().read_to_string().unwrap_or_default();
    judge(answer.status().as_u16(), &body)
}

fn judge(status: u16, body: &str) -> Result<(), String> {
    let version = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v["version"].as_u64());
    match (status, version) {
        (200, Some(1)) => Ok(()),
        (200, Some(_)) => Err("the relay has another version: run `magic tunnel setup`".into()),
        (401, _) => Err("the relay does not accept this token".into()),
        (n, _) => Err(format!("no relay there (answer {n})")),
    }
}

pub fn remove(domain: &str) -> Result<(), Coded> {
    let project = Project::new(domain)?;
    project.sign_in()?;
    for r in project.records(domain)? {
        let ours = r["comment"] == COMMENT && r["content"] == PLACEHOLDER;
        if let (true, Some(id)) = (ours, r["id"].as_str()) {
            project.ask(&["dns", "records", "delete", id, "--zone", domain, "--force"])?;
        }
    }
    let gone = project
        .cf(&["workers", "delete", WORKER, "--force"])
        .stdin(Stdio::null())
        .stdout(std::io::stderr())
        .status()
        .map_err(fail)?;
    if gone.success() {
        Ok(())
    } else {
        Err(coded(1, "cf workers delete failed"))
    }
}

/// Keeps what else is in the file.
pub fn save_domain(file: &Path, domain: &str) -> Result<(), Coded> {
    let text = match std::fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(fail(format!("{}: {e}", file.display()))),
    };
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .map_err(|e| fail(format!("{}: {e}", file.display())))?;
    doc["domain"] = toml_edit::value(domain);
    crate::cmd::teach::store::write_atomic(file, doc.to_string().as_bytes(), None).map_err(fail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_token_is_found_in_the_ee_file() {
        let t = "0123456789abcdef0123";
        assert_eq!(token_in(&format!("# x\n{VAR}={t}\n")), Some(t));
        assert_eq!(token_in(&format!("{VAR}=\"{t}\"")), Some(t));
        for bad in ["", "OTHER=0123456789abcdef0123", "MAGIC_TUNNEL_TOKEN=short"] {
            assert_eq!(token_in(bad), None, "{bad}");
        }
    }

    #[test]
    fn an_existing_wildcard_is_never_changed() {
        let r = |kind: &str, proxied: bool| json!({"type": kind, "proxied": proxied, "content": "192.0.2.1"});
        assert_eq!(dns(&[]), Dns::Create);
        assert_eq!(dns(&[r("A", true)]), Dns::Keep);
        assert_eq!(dns(&[r("MX", false)]), Dns::Create);
        assert_eq!(
            dns(&[r("A", true), r("A", false)]),
            Dns::Foreign("192.0.2.1".into())
        );
    }

    #[test]
    fn answers_of_the_relay() {
        assert!(judge(200, "{\"version\":1}").is_ok());
        assert!(judge(200, "{\"version\":2}").unwrap_err().contains("setup"));
        assert!(judge(200, "<html>").unwrap_err().contains("no relay"));
        assert!(judge(401, "wrong token").unwrap_err().contains("token"));
    }

    #[test]
    fn the_domain_goes_into_the_config_of_the_relay() {
        let config = FILES[1].1;
        assert_eq!(config.matches("@DOMAIN@").count(), 1);
        assert!(
            FILES
                .iter()
                .all(|(n, t)| *n == "cloudflare.config.ts" || !t.contains("@DOMAIN@"))
        );
    }

    #[test]
    fn saving_the_domain_keeps_comments() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("magic/tunnel.toml");
        save_domain(&file, "a.com").unwrap();
        std::fs::write(&file, "# mine\ndomain = \"a.com\"\n").unwrap();
        save_domain(&file, "b.com").unwrap();
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "# mine\ndomain = \"b.com\"\n"
        );
    }
}
