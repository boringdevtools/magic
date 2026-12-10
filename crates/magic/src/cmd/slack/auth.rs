//! Token setup and identity (session A).
//!
//! Token chain: `SLACK_USER_TOKEN` env, then file `$XDG_CONFIG_HOME/magic/slack/token` (0600).
//! The OS keyring is deliberately skipped: the existing keyring code is coupled to the ee
//! master-key id, so reusing it for a Slack token is not clean. Only `xoxp-` tokens are accepted.

use std::collections::BTreeMap;
use std::io::BufRead;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use anyhow::{Context, Result, anyhow};
use clap::Args;
use serde::{Deserialize, Serialize};

use super::api::{Client, coded, urlencode};
use super::types::Target;

#[derive(Args)]
pub struct AuthArgs {
    /// login | status | manifest | logout
    pub action: String,
    /// app name shown in Slack (manifest, login; max 35 chars)
    #[arg(long, default_value = "magic slk")]
    pub name: String,
    /// manifest: print only the one-click "create app" URL
    #[arg(long)]
    pub link: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub user_id: String,
    pub team_id: String,
    pub team: String,
    pub interval_secs: u64,
    pub aliases: BTreeMap<String, String>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            user_id: String::new(),
            team_id: String::new(),
            team: String::new(),
            interval_secs: 60,
            aliases: BTreeMap::new(),
        }
    }
}

const SCOPES: &[&str] = &[
    "chat:write",
    "reactions:write",
    "channels:history",
    "groups:history",
    "im:history",
    "mpim:history",
    "channels:read",
    "groups:read",
    "im:read",
    "mpim:read",
    "users:read",
];

fn config_home() -> PathBuf {
    match std::env::var("XDG_CONFIG_HOME") {
        Ok(x) if !x.is_empty() => PathBuf::from(x),
        _ => PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".config"),
    }
}

fn token_path() -> PathBuf {
    config_home().join("magic/slack/token")
}

fn config_path() -> PathBuf {
    config_home().join("magic/slack.toml")
}

/// Loads `slack.toml`; a missing file is the default config.
pub fn config() -> Result<Config> {
    let p = config_path();
    match std::fs::read_to_string(&p) {
        Ok(s) => toml::from_str(&s).with_context(|| format!("parsing {}", p.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(e).with_context(|| format!("reading {}", p.display())),
    }
}

fn check_token(t: &str) -> Result<String> {
    let t = t.trim();
    if t.starts_with("xoxp-") && t.len() > 5 {
        Ok(t.to_string())
    } else {
        Err(coded(
            3,
            "slack token must be a user token starting with xoxp- (see `magic slack auth login`)",
        ))
    }
}

/// The user token: env `SLACK_USER_TOKEN`, else the token file. Exit code 3 when missing/invalid.
pub fn token() -> Result<String> {
    if let Ok(t) = std::env::var("SLACK_USER_TOKEN")
        && !t.trim().is_empty()
    {
        return check_token(&t);
    }
    match std::fs::read_to_string(token_path()) {
        Ok(t) => check_token(&t),
        Err(_) => Err(coded(
            3,
            "no slack token: set SLACK_USER_TOKEN or run `magic slack auth login`",
        )),
    }
}

fn usage(msg: impl Into<String>) -> anyhow::Error {
    coded(2, msg)
}

fn valid_ts(s: &str) -> bool {
    match s.split_once('.') {
        Some((a, b)) => {
            !a.is_empty()
                && !b.is_empty()
                && a.bytes().all(|c| c.is_ascii_digit())
                && b.bytes().all(|c| c.is_ascii_digit())
        }
        None => false,
    }
}

fn valid_channel(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

/// `p1700000000123456` -> `1700000000.123456`.
fn p_to_ts(p: &str) -> Option<String> {
    let d = p.strip_prefix('p')?;
    if d.len() <= 6 || !d.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let (s, m) = d.split_at(d.len() - 6);
    Some(format!("{s}.{m}"))
}

/// Parses `C123`, `C123:ts`, `#alias`, `#alias:ts` and message permalinks. For a permalink the
/// `thread_ts` query wins, else the message ts from `p<digits>` becomes `thread_ts`.
pub fn parse_target(s: &str, cfg: &Config) -> Result<Target> {
    let s = s.trim();
    if s.starts_with("http://") || s.starts_with("https://") {
        let (path, query) = s.split_once('?').unwrap_or((s, ""));
        let path = path.split('#').next().unwrap_or(path);
        let segs: Vec<&str> = path.split('/').collect();
        let i = segs
            .iter()
            .position(|x| *x == "archives")
            .ok_or_else(|| usage(format!("not a slack message permalink: {s}")))?;
        let (Some(ch), Some(p)) = (segs.get(i + 1), segs.get(i + 2)) else {
            return Err(usage(format!("not a slack message permalink: {s}")));
        };
        if !valid_channel(ch) {
            return Err(usage(format!("bad channel in permalink: {s}")));
        }
        let q = query
            .split('&')
            .find_map(|kv| kv.strip_prefix("thread_ts="))
            .filter(|t| valid_ts(t));
        let ts = match q {
            Some(t) => t.to_string(),
            None => p_to_ts(p).ok_or_else(|| usage(format!("bad message id in permalink: {s}")))?,
        };
        return Ok(Target {
            channel: ch.to_string(),
            thread_ts: Some(ts),
        });
    }
    let (head, ts) = match s.split_once(':') {
        Some((h, t)) => (h, Some(t)),
        None => (s, None),
    };
    let channel = if let Some(alias) = head.strip_prefix('#') {
        cfg.aliases.get(alias).cloned().ok_or_else(|| {
            usage(format!(
                "unknown channel alias #{alias} (see slack.toml [aliases])"
            ))
        })?
    } else {
        head.to_string()
    };
    if !valid_channel(&channel) {
        return Err(usage(format!(
            "bad target {s:?}: expected C123, C123:ts, #alias or a permalink"
        )));
    }
    if let Some(t) = ts
        && !valid_ts(t)
    {
        return Err(usage(format!("bad ts {t:?} (expected 1700000000.123456)")));
    }
    Ok(Target {
        channel,
        thread_ts: ts.map(str::to_string),
    })
}

/// Complete app manifest: user-token-only app (no bot user, no events, no redirect URL),
/// importable as-is via "Create New App → From a manifest".
fn manifest_json(name: &str) -> Result<serde_json::Value> {
    let n = name.trim();
    if n.is_empty() || n.chars().count() > 35 {
        return Err(coded(2, "--name must be 1-35 characters"));
    }
    Ok(serde_json::json!({
        "_metadata": {"major_version": 1, "minor_version": 1},
        "display_information": {
            "name": n,
            "description": "Personal CLI: watch threads, reply and react as yourself (magic slk)",
            "background_color": "#2c2d30"
        },
        "oauth_config": {"scopes": {"user": SCOPES}},
        "settings": {
            "org_deploy_enabled": false,
            "socket_mode_enabled": false,
            "is_hosted": false,
            "token_rotation_enabled": false
        }
    }))
}

fn manifest_link(m: &serde_json::Value) -> String {
    format!(
        "https://api.slack.com/apps?new_app=1&manifest_json={}",
        urlencode(&m.to_string())
    )
}

fn write_private(p: &std::path::Path, data: &str) -> Result<()> {
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = p.with_extension("tmp");
    std::fs::write(&tmp, data)?;
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    std::fs::rename(&tmp, p)?;
    Ok(())
}

fn client_with(token: String) -> Client {
    let base = std::env::var("SLACK_API_URL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| super::api::DEFAULT_BASE.to_string());
    Client::new(base, token)
}

pub fn run(a: AuthArgs) -> Result<()> {
    match a.action.as_str() {
        "manifest" => {
            let m = manifest_json(&a.name)?;
            if a.link {
                println!("{}", manifest_link(&m));
            } else {
                println!("{}", serde_json::to_string_pretty(&m)?);
            }
            Ok(())
        }
        "status" => {
            let v = Client::from_env()?.auth_test()?;
            let o = serde_json::json!({
                "ok": true,
                "user_id": v["user_id"], "user": v["user"],
                "team_id": v["team_id"], "team": v["team"],
            });
            println!("{o}");
            Ok(())
        }
        "login" => login(&a.name),
        "logout" => {
            match std::fs::remove_file(token_path()) {
                Ok(()) => eprintln!("slack: token file removed"),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    eprintln!("slack: no token file")
                }
                Err(e) => return Err(anyhow!(e).context("removing token file")),
            }
            if std::env::var("SLACK_USER_TOKEN").is_ok() {
                eprintln!("slack: SLACK_USER_TOKEN is still set in this environment");
            }
            Ok(())
        }
        other => Err(usage(format!(
            "unknown auth action {other:?} (login | status | manifest | logout)"
        ))),
    }
}

fn login(name: &str) -> Result<()> {
    let m = manifest_json(name)?;
    eprintln!("1. Create the app from this manifest (open the link, pick the workspace, Create):");
    eprintln!("   {}", manifest_link(&m));
    eprintln!("{}", serde_json::to_string_pretty(&m)?);
    eprintln!("2. Install it to your workspace, copy the User OAuth Token (xoxp-...).");
    eprintln!("3. Paste it here and press enter:");
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    let token = check_token(&line)?;
    let v = client_with(token.clone()).auth_test()?;
    write_private(&token_path(), &format!("{token}\n"))?;
    let mut cfg = config()?;
    cfg.user_id = v["user_id"].as_str().unwrap_or_default().to_string();
    cfg.team_id = v["team_id"].as_str().unwrap_or_default().to_string();
    cfg.team = v["team"].as_str().unwrap_or_default().to_string();
    write_private(&config_path(), &toml::to_string(&cfg)?)?;
    eprintln!("slack: logged in as {} in {}", cfg.user_id, cfg.team);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Config {
        let mut c = Config::default();
        c.aliases.insert("dev".into(), "C0DEV".into());
        c
    }

    fn t(ch: &str, ts: Option<&str>) -> Target {
        Target {
            channel: ch.into(),
            thread_ts: ts.map(Into::into),
        }
    }

    #[test]
    fn parses_plain_and_alias() {
        let c = cfg();
        assert_eq!(parse_target("C123", &c).unwrap(), t("C123", None));
        assert_eq!(
            parse_target("C123:1700000000.123456", &c).unwrap(),
            t("C123", Some("1700000000.123456"))
        );
        assert_eq!(parse_target("#dev", &c).unwrap(), t("C0DEV", None));
        assert_eq!(
            parse_target("#dev:1.2", &c).unwrap(),
            t("C0DEV", Some("1.2"))
        );
    }

    #[test]
    fn parses_permalinks() {
        let c = cfg();
        assert_eq!(
            parse_target("https://x.slack.com/archives/C123/p1700000000123456", &c).unwrap(),
            t("C123", Some("1700000000.123456"))
        );
        assert_eq!(
            parse_target(
                "https://x.slack.com/archives/C123/p1700000005000000?thread_ts=1700000000.123456&cid=C123",
                &c
            )
            .unwrap(),
            t("C123", Some("1700000000.123456"))
        );
    }

    #[test]
    fn rejects_bad_targets() {
        let c = cfg();
        for bad in [
            "",
            "#nope",
            "c123",
            "C123:abc",
            "C123:1700000000",
            "https://x.slack.com/foo",
        ] {
            assert!(parse_target(bad, &c).is_err(), "{bad}");
        }
    }

    #[test]
    fn config_defaults() {
        let c: Config = toml::from_str("user_id = \"U1\"\n[aliases]\na = \"C1\"\n").unwrap();
        assert_eq!(c.interval_secs, 60);
        assert_eq!(c.aliases["a"], "C1");
    }

    #[test]
    fn token_prefix_checked() {
        assert!(check_token("xoxb-1").is_err());
        assert!(check_token(" xoxp-1\n").is_ok());
    }
}
