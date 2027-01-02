//! `setup`, `renew` and `remove`: the relay in the owner's Fly.io account (Machines API), its
//! DNS records through Cloudflare's own CLI `cf` (pinned, in a folder that is deleted again).

use std::io::IsTerminal;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use zeroize::Zeroizing;

use super::cert;
use super::keys::Keys;
use crate::cmd::common::have;
use crate::cmd::drive::{Coded, coded};

/// Marks the DNS records as made here; no other is ever changed or deleted.
const COMMENT: &str = "magic tunnel";
/// `cf` with everything it needs, by hash.
const CF: [(&str, &str); 2] = [
    ("package.json", include_str!("relay/package.json")),
    ("package-lock.json", include_str!("relay/package-lock.json")),
];
const RELAY: &str = include_str!("relay/relay.js");
/// Node.js 24 on Alpine, by digest.
const IMAGE: &str =
    "node:24-alpine@sha256:deb5d6677935319519001805859a80efb24b45a7e9e291f574809f3b938eba6f";

fn fail(e: impl std::fmt::Display) -> Coded {
    coded(1, e.to_string())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The names of tunnels are below this one.
pub fn zone(domain: &str) -> String {
    format!("tunnel.{domain}")
}

/// Names of apps are unique in all of Fly.io; the domain is, too.
pub fn app_name(domain: &str) -> String {
    let hash = hex(&Sha256::digest(domain.as_bytes()));
    format!("magic-tunnel-{}", &hash[..12])
}

// --- Fly.io --------------------------------------------------------------------------------

struct Fly {
    agent: ureq::Agent,
    base: String,
    bearer: Zeroizing<String>,
}

impl Fly {
    fn sign_in() -> Result<Fly, Coded> {
        let base = match std::env::var("MAGIC_TUNNEL_FLY_API") {
            Ok(v) if v.starts_with("http://127.0.0.1:") => v,
            _ => "https://api.machines.dev".into(),
        };
        let token = fly_token()?;
        Ok(Fly {
            agent: ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(90)))
                .http_status_as_error(false)
                .max_redirects(0)
                .build()
                .into(),
            base,
            bearer: Zeroizing::new(format!("Bearer {}", token.as_str())),
        })
    }

    /// `None` = 404.
    fn ask(&self, method: &str, path: &str, body: Option<Value>) -> Result<Option<Value>, Coded> {
        let url = format!("{}/v1/{path}", self.base);
        let request = ureq::http::Request::builder()
            .method(method)
            .uri(url)
            .header("authorization", self.bearer.as_str())
            .header("content-type", "application/json")
            .body(body.map(|b| b.to_string()).unwrap_or_default())
            .map_err(fail)?;
        let mut answer = self
            .agent
            .run(request)
            .map_err(|e| fail(format!("Fly.io: {e}")))?;
        let status = answer.status().as_u16();
        let text = answer.body_mut().read_to_string().unwrap_or_default();
        let json: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        match status {
            200..=299 => Ok(Some(json)),
            404 => Ok(None),
            401 => Err(fail("Fly.io does not accept this token")),
            n => {
                let why = json["error"].as_str().unwrap_or("").to_owned();
                Err(fail(format!("Fly.io: {method} {path}: {n} {why}")))
            }
        }
    }

    fn must(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value, Coded> {
        self.ask(method, path, body)?
            .ok_or_else(|| fail(format!("Fly.io: {method} {path}: not found")))
    }

    /// The dedicated IPv4 and the IPv6 address of the app. A shared IPv4 would not do: there
    /// Fly.io has to end TLS itself.
    fn addresses(&self, app: &str) -> Result<[String; 2], Coded> {
        let path = format!("apps/{app}/ip_assignments");
        let have = self.must("GET", &path, None)?;
        let mut out = [String::new(), String::new()];
        for (at, kind) in ["v4", "v6"].into_iter().enumerate() {
            out[at] = match address(&have, kind) {
                Some(ip) => ip,
                None => {
                    let made = self.must("POST", &path, Some(json!({ "type": kind })))?;
                    made["ip"]
                        .as_str()
                        .filter(|ip| ip.parse::<std::net::IpAddr>().is_ok())
                        .ok_or_else(|| fail("Fly.io gave no address"))?
                        .to_owned()
                }
            };
        }
        Ok(out)
    }
}

fn address(list: &Value, kind: &str) -> Option<String> {
    list["ips"].as_array()?.iter().find_map(|a| {
        let ip: std::net::IpAddr = a["ip"].as_str()?.parse().ok()?;
        let public = match ip {
            std::net::IpAddr::V4(_) => kind == "v4",
            // `fdaa:…` is an address in the private network of Fly.io.
            std::net::IpAddr::V6(ip) => kind == "v6" && !ip.is_unique_local(),
        };
        let usable = public && a["shared"] != json!(true) && a["egress"] != json!(true);
        usable.then(|| ip.to_string())
    })
}

/// From the environment, from `fly`, or typed in. It is not kept.
fn fly_token() -> Result<Zeroizing<String>, Coded> {
    let clean = |t: String| {
        let t = Zeroizing::new(t);
        let t = t.trim();
        let ok = t.len() > 10 && t.bytes().all(|b| (0x20..0x7f).contains(&b));
        ok.then(|| Zeroizing::new(t.to_owned()))
    };
    if let Some(t) = std::env::var("FLY_API_TOKEN").ok().and_then(clean) {
        return Ok(t);
    }
    for fly in ["fly", "flyctl"] {
        if !have(fly) {
            continue;
        }
        let out = Command::new(fly)
            .args(["auth", "token", "--quiet"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output();
        if let Ok(out) = out
            && out.status.success()
            && let Some(t) = String::from_utf8(out.stdout).ok().and_then(clean)
        {
            return Ok(t);
        }
    }
    if !(std::io::stdin().is_terminal() && std::io::stderr().is_terminal()) {
        return Err(coded(
            3,
            "no token of Fly.io: set FLY_API_TOKEN, or sign in with `fly auth login`",
        ));
    }
    eprintln!(
        "Make a token at https://fly.io/user/personal_access_tokens (it is used once and not kept)."
    );
    let typed = super::ask_hidden("Fly.io token: ").map_err(fail)?;
    clean(typed).ok_or_else(|| coded(3, "no token"))
}

/// The one machine. It stops when nobody is connected and starts with the next connection.
fn machine(cert: &[u8]) -> Value {
    json!({
        "image": IMAGE,
        "init": { "exec": ["node", "/relay.js"] },
        "env": { "PORT": "8443", "RELAY_CERT": STANDARD.encode(cert) },
        "files": [{ "guest_path": "/relay.js", "raw_value": STANDARD.encode(RELAY) }],
        "guest": { "cpu_kind": "shared", "cpus": 1, "memory_mb": 256 },
        "restart": { "policy": "on-failure", "max_retries": 10 },
        "services": [{
            "protocol": "tcp",
            "internal_port": 8443,
            "autostart": true,
            "autostop": "stop",
            "min_machines_running": 0,
            "concurrency": { "type": "connections", "soft_limit": 500, "hard_limit": 600 },
            // No `tls` here: the bytes of the visitors pass as they are.
            "ports": [{ "port": 443, "handlers": ["proxy_proto"] }],
        }],
    })
}

/// A self-signed certificate that the computers know by heart.
fn relay_identity() -> Result<(Vec<u8>, Zeroizing<Vec<u8>>), Coded> {
    let key = rcgen::KeyPair::generate().map_err(fail)?;
    let mut p = rcgen::CertificateParams::new(vec!["relay.tunnel".into()]).map_err(fail)?;
    p.distinguished_name = rcgen::DistinguishedName::new();
    let cert = p.self_signed(&key).map_err(fail)?;
    Ok((cert.der().to_vec(), Zeroizing::new(key.serialize_der())))
}

fn upload(fly: &Fly, s: &Setup, keys: &mut Keys) -> Result<[String; 2], Coded> {
    let app = app_name(&s.domain);
    let found = fly.ask("GET", &format!("apps/{app}"), None)?.is_some();
    if !found {
        let new = json!({ "name": app, "org_slug": s.org });
        fly.must("POST", "apps", Some(new))?;
    }
    let mut secrets = json!({ "TOKEN_SHA256": hex(&Sha256::digest(keys.token.as_bytes())) });
    if !found || s.new_token || keys.relay_cert.is_empty() {
        let (cert, key) = relay_identity()?;
        keys.relay_cert = cert;
        secrets["RELAY_KEY"] = STANDARD.encode(&*key).into();
    }
    // First here: a relay whose certificate nobody knows would be of no use.
    keys.save()?;
    let set = fly.must(
        "POST",
        &format!("apps/{app}/secrets"),
        Some(json!({ "values": secrets })),
    )?;
    let addresses = fly.addresses(&app)?;
    let mut body = json!({ "config": machine(&keys.relay_cert) });
    if let Some(version) = set["version"].as_u64() {
        body["min_secrets_version"] = version.into();
    }
    let machines = fly.must("GET", &format!("apps/{app}/machines"), None)?;
    let ids: Vec<&str> = machines
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m["id"].as_str())
        .collect();
    let made = match ids.first() {
        Some(id) => fly.must("POST", &format!("apps/{app}/machines/{id}"), Some(body))?,
        None => {
            body["name"] = "relay".into();
            body["region"] = s.region.as_str().into();
            fly.must("POST", &format!("apps/{app}/machines"), Some(body))?
        }
    };
    // Two machines would each know only some of the tunnels.
    for id in ids.iter().skip(1) {
        fly.ask(
            "DELETE",
            &format!("apps/{app}/machines/{id}?force=true"),
            None,
        )?;
    }
    if let Some(id) = made["id"].as_str() {
        fly.ask(
            "GET",
            &format!("apps/{app}/machines/{id}/wait?state=started&timeout=60"),
            None,
        )?;
    }
    Ok(addresses)
}

// --- Cloudflare's DNS ----------------------------------------------------------------------

/// The DNS of a domain, through `cf`.
struct Cloudflare {
    dir: TempDir,
    domain: String,
}

impl Cloudflare {
    fn sign_in(domain: &str, may_ask: bool) -> Result<Cloudflare, Coded> {
        if !have("npm") {
            return Err(coded(1, "npm not found: install Node.js"));
        }
        let dir = tempfile::Builder::new()
            .prefix("magic-tunnel-")
            .tempdir()
            .map_err(fail)?;
        for (name, text) in CF {
            std::fs::write(dir.path().join(name), text).map_err(fail)?;
        }
        if may_ask {
            eprintln!("Getting Cloudflare's CLI for the DNS records (deleted afterwards)…");
        }
        // No install scripts: nothing here needs one.
        let ok = Command::new("npm")
            .args(["ci", "--ignore-scripts", "--no-audit", "--no-fund"])
            .current_dir(dir.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(if may_ask {
                Stdio::inherit()
            } else {
                Stdio::null()
            })
            .status()
            .map_err(fail)?
            .success();
        if !ok {
            return Err(coded(1, "npm ci of Cloudflare's CLI failed"));
        }
        let cf = Cloudflare {
            dir,
            domain: domain.into(),
        };
        if !cf.known() && may_ask {
            let _ = cf.cf(&["auth", "login"]).status();
        }
        if !cf.known() {
            return Err(coded(1, "not signed in to Cloudflare"));
        }
        Ok(cf)
    }

    fn known(&self) -> bool {
        self.ask(&["auth", "whoami"])
            .is_ok_and(|v| v["authenticated"] != json!(false))
    }

    fn cf(&self, args: &[&str]) -> Command {
        let mut c = Command::new(self.dir.path().join("node_modules/.bin/cf"));
        c.args(args).current_dir(self.dir.path());
        c
    }

    /// Runs `cf` and reads the JSON it prints.
    fn ask(&self, args: &[&str]) -> Result<Value, Coded> {
        let out = self.cf(args).stdin(Stdio::null()).output().map_err(fail)?;
        let what = args[..2].join(" ");
        if !out.status.success() {
            let text = String::from_utf8_lossy(&out.stderr);
            let why = text.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("");
            return Err(coded(1, format!("cf {what}: {why}")));
        }
        serde_json::from_slice(&out.stdout)
            .map_err(|_| coded(1, format!("cf {what}: unexpected answer")))
    }

    fn records(&self, name: &str) -> Result<Vec<Value>, Coded> {
        let args = [
            "dns",
            "records",
            "list",
            "--zone",
            &self.domain,
            "--name",
            name,
        ];
        match self.ask(&args)? {
            Value::Array(a) => Ok(a),
            mut v => match v["result"].take() {
                Value::Array(a) => Ok(a),
                _ => Err(coded(1, "cf dns records: unexpected answer")),
            },
        }
    }

    fn delete(&self, records: &[Value]) -> Result<(), Coded> {
        for id in records.iter().filter_map(|r| r["id"].as_str()) {
            self.ask(&[
                "dns",
                "records",
                "delete",
                id,
                "--zone",
                &self.domain,
                "--force",
            ])?;
        }
        Ok(())
    }

    fn create(&self, mut body: Value) -> Result<(), Coded> {
        body["comment"] = COMMENT.into();
        let body = body.to_string();
        self.ask(&[
            "dns",
            "records",
            "create",
            "--zone",
            &self.domain,
            "--body",
            &body,
        ])?;
        Ok(())
    }

    /// `*.tunnel.<domain>` leads straight to the relay, not through Cloudflare's proxy.
    fn point(&self, addresses: &[String; 2]) -> Result<(), Coded> {
        let name = format!("*.{}", zone(&self.domain));
        let have = self.records(&name)?;
        let plan = plan(&have, addresses);
        if let Some(to) = plan.foreign {
            return Err(coded(
                1,
                format!("{name} already leads to {to}. Delete that record or use another domain."),
            ));
        }
        for (kind, ip) in plan.create {
            self.create(json!({
                "type": kind, "name": name, "content": ip, "proxied": false, "ttl": 300,
            }))?;
        }
        self.delete(&plan.delete)
    }
}

#[derive(Debug, Default, PartialEq)]
struct Plan {
    create: Vec<(&'static str, String)>,
    delete: Vec<Value>,
    /// A record that was not made here.
    foreign: Option<String>,
}

fn plan(have: &[Value], addresses: &[String; 2]) -> Plan {
    let mut plan = Plan::default();
    let want = [("A", &addresses[0]), ("AAAA", &addresses[1])];
    let mut there = Vec::new();
    for r in have {
        let kind = r["type"].as_str().unwrap_or("");
        if !matches!(kind, "A" | "AAAA" | "CNAME") {
            continue;
        }
        let to = r["content"].as_str().unwrap_or("?");
        let right = want.iter().any(|(k, ip)| *k == kind && *ip == to);
        if right && r["proxied"] != json!(true) {
            there.push(kind);
        } else if r["comment"] == COMMENT {
            plan.delete.push(r.clone());
        } else {
            plan.foreign = Some(to.into());
        }
    }
    for (kind, ip) in want {
        if !there.contains(&kind) {
            plan.create.push((kind, ip.clone()));
        }
    }
    plan
}

impl cert::Dns for Cloudflare {
    fn only(&self, zone: &str, account: &str) -> Result<(), Coded> {
        let value = format!("letsencrypt.org; validationmethods=dns-01; accounturi={account}");
        let have = self.records(zone)?;
        let caa: Vec<Value> = have.into_iter().filter(|r| r["type"] == "CAA").collect();
        let (right, other): (Vec<Value>, Vec<Value>) = caa
            .into_iter()
            .partition(|r| r["data"]["value"] == value.as_str());
        if let Some(r) = other.iter().find(|r| r["comment"] != COMMENT) {
            return Err(coded(
                1,
                format!(
                    "{zone} has a CAA record that is not from here ({}). Delete it first.",
                    r["content"].as_str().unwrap_or("?")
                ),
            ));
        }
        if right.is_empty() {
            self.create(json!({
                "type": "CAA", "name": zone, "ttl": 300,
                "data": { "flags": 0, "tag": "issue", "value": value },
            }))?;
        }
        self.delete(&other)
    }

    fn prove(&self, name: &str, value: &str) -> Result<(), Coded> {
        self.forget(name);
        self.create(json!({
            "type": "TXT", "name": name, "content": format!("\"{value}\""), "ttl": 60,
        }))?;
        if std::env::var_os("MAGIC_TUNNEL_ACME").is_some() {
            return Ok(());
        }
        // A wrong proof costs a try at Let's Encrypt, so look first.
        let began = Instant::now();
        while began.elapsed() < Duration::from_secs(90) {
            std::thread::sleep(Duration::from_secs(5));
            if txt(name).is_ok_and(|text| text.contains(value)) {
                break;
            }
        }
        Ok(())
    }

    fn forget(&self, name: &str) {
        if let Ok(have) = self.records(name) {
            let ours: Vec<Value> = have
                .into_iter()
                .filter(|r| r["type"] == "TXT" && r["comment"] == COMMENT)
                .collect();
            let _ = self.delete(&ours);
        }
    }
}

/// What the world sees as TXT records of a name.
fn txt(name: &str) -> Result<String, ureq::Error> {
    ureq::get(format!(
        "https://cloudflare-dns.com/dns-query?type=TXT&name={name}"
    ))
    .header("accept", "application/dns-json")
    .config()
    .timeout_global(Some(Duration::from_secs(10)))
    .build()
    .call()?
    .body_mut()
    .read_to_string()
}

// --- the commands --------------------------------------------------------------------------

pub struct Setup {
    pub domain: String,
    pub region: String,
    pub org: String,
    pub new_token: bool,
}

/// Uploads or updates the relay, its DNS records and, if needed, the certificate.
pub fn setup(s: &Setup) -> Result<Keys, Coded> {
    let fly = Fly::sign_in()?;
    let dns = Cloudflare::sign_in(&s.domain, true)?;
    // A look first, before anything costs money: is the domain there at all?
    dns.records(&format!("*.{}", zone(&s.domain)))?;
    let mut keys = Keys::load()?.unwrap_or_default();
    if s.new_token || keys.token.is_empty() {
        keys.token = Zeroizing::new(super::random_hex(32));
    }
    eprintln!("Fly.io: app {}…", app_name(&s.domain));
    let addresses = upload(&fly, s, &mut keys)?;
    eprintln!("DNS: *.{}…", zone(&s.domain));
    dns.point(&addresses)?;
    if keys.age() != super::keys::Age::Fresh || !keys.covers(&zone(&s.domain)) {
        eprintln!("Certificate from Let's Encrypt (can take two minutes)…");
        cert::issue(&zone(&s.domain), &mut keys, &dns)?;
        keys.save()?;
    }
    Ok(keys)
}

/// A new certificate. Without `may_ask` it opens no browser and says nothing.
pub fn renew(domain: &str, keys: &mut Keys, may_ask: bool) -> Result<(), Coded> {
    let dns = Cloudflare::sign_in(domain, may_ask)?;
    cert::issue(&zone(domain), keys, &dns)?;
    keys.save()
}

pub fn remove(domain: &str) -> Result<(), Coded> {
    let fly = Fly::sign_in()?;
    let dns = Cloudflare::sign_in(domain, true)?;
    let zone = zone(domain);
    for name in [format!("*.{zone}"), zone.clone()] {
        let ours: Vec<Value> = dns
            .records(&name)?
            .into_iter()
            .filter(|r| r["comment"] == COMMENT)
            .collect();
        dns.delete(&ours)?;
    }
    fly.ask("DELETE", &format!("apps/{}", app_name(domain)), None)?;
    Ok(())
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
    fn the_relay_gets_the_bytes_as_they_are() {
        let m = machine(b"cert");
        let port = &m["services"][0]["ports"][0];
        // A `tls` or `http` handler would end the encryption at Fly.io.
        assert_eq!(port["handlers"], json!(["proxy_proto"]));
        assert_eq!(m["services"][0]["ports"].as_array().unwrap().len(), 1);
        assert!(!m.to_string().contains("PRIVATE"));
    }

    #[test]
    fn only_an_own_public_address_will_do() {
        let list = json!({ "ips": [
            { "ip": "66.241.0.1", "shared": true },
            { "ip": "fdaa:0:1::3", "shared": false },
            { "ip": "192.0.2.9", "shared": false, "egress": true },
            { "ip": "192.0.2.1", "shared": false },
            { "ip": "2a09:8280:1::1", "shared": false },
        ]});
        assert_eq!(address(&list, "v4").as_deref(), Some("192.0.2.1"));
        assert_eq!(address(&list, "v6").as_deref(), Some("2a09:8280:1::1"));
        assert_eq!(address(&json!({ "ips": null }), "v4"), None);
    }

    #[test]
    fn records_of_others_are_never_changed() {
        let want = ["192.0.2.1".to_owned(), "2001:db8::1".to_owned()];
        let r = |kind: &str, to: &str, ours: bool| json!({"type": kind, "content": to, "proxied": false, "comment": if ours { COMMENT } else { "" }});
        let fresh = plan(&[], &want);
        assert_eq!(fresh.create.len(), 2);
        let same = [r("A", "192.0.2.1", true), r("AAAA", "2001:db8::1", true)];
        assert_eq!(plan(&same, &want), Plan::default());
        let moved = plan(&[r("A", "192.0.2.7", true), same[1].clone()], &want);
        assert_eq!(moved.create, [("A", "192.0.2.1".to_owned())]);
        assert_eq!(moved.delete.len(), 1);
        let other = plan(&[r("CNAME", "example.org", false)], &want);
        assert_eq!(other.foreign.as_deref(), Some("example.org"));
        assert!(other.delete.is_empty());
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
