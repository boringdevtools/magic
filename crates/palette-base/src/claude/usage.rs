//! Mode: Claude usage (`u`, opt-in; group `claude`).
//!
//! Moved from palette-kaihuman (plan palette-7 F18). Rows, pace, reset text, money and age tone
//! are pure; the mode fetches every account in a thread. It answers only when an accounts file
//! exists: `$XDG_CONFIG_HOME/magic/palette/claude-usage.conf`, then the read-only fallbacks
//! `$XDG_CONFIG_HOME/kaihuman/claude-usage.conf` and `$OMARCHY_CLAUDE_USAGE_CONF`
//! ([`conf_candidates`]). The last good answer is cached (`<cache>/claude-usage.json`); a cache
//! older than 5 min is shown first and synced behind it (`more`, then the final list).
//! `$MAGIC_PALETTE_CLAUDE_API` (alias `$KAIHUMAN_CLAUDE_API`) replaces both endpoints' origin.
//! There is no background tick any more: the sync runs when the mode is queried.

use std::path::{Path, PathBuf};
use std::time::Duration;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use palette_core::modes::{Ctx, Mode, ModeMeta, Query, Sink};
use palette_core::proto::{Badge, Item, Tone};
use serde_json::{Value, json};

fn item_id(mode: &str, rest: &str) -> String {
    format!("{mode}:{rest}")
}

/// A missing or unreadable file is `None`.
fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// Write then rename (temp name unique per process and call); creates the parent directory.
fn write_json(path: &Path, value: &Value) -> Result<(), String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    }
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_file_name(format!(".{name}.{}.{n}.tmp", std::process::id()));
    std::fs::write(&tmp, text)
        .and_then(|()| std::fs::rename(&tmp, path))
        .map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("could not write {}: {e}", path.display())
        })
}

/// Where Enter on a usage row goes.
pub const CLAUDE_USAGE_URL: &str = "https://claude.ai/settings/usage";
const CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
const TOKEN_ORIGIN: &str = "https://platform.claude.com";
const USAGE_ORIGIN: &str = "https://api.anthropic.com";
const OAUTH_BETA: &str = "oauth-2025-04-20";
const USER_AGENT: &str = "magic-palette";
/// A token this close to expiring is refreshed first, as omarchy's script does.
const REFRESH_MARGIN_MS: u64 = 60_000;
/// A cached answer younger than this is shown as it is; an older one is synced behind it.
pub const USAGE_SYNC_AFTER_MS: u64 = 5 * 60 * 1000;
const MINUTE_MS: i64 = 60_000;
const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;

fn window_label(key: &str) -> Option<&'static str> {
    Some(match key {
        "five_hour" => "Session (5h)",
        "seven_day" => "Weekly (all models)",
        "seven_day_opus" => "Weekly (Opus)",
        "seven_day_sonnet" => "Weekly (Sonnet)",
        "seven_day_oauth_apps" => "Weekly (OAuth apps)",
        "seven_day_cowork" => "Weekly (Cowork)",
        _ => return None,
    })
}

fn window_seconds(key: &str) -> Option<i64> {
    match key {
        "five_hour" => Some(5 * HOUR),
        "seven_day"
        | "seven_day_opus"
        | "seven_day_sonnet"
        | "seven_day_oauth_apps"
        | "seven_day_cowork" => Some(7 * DAY),
        _ => None,
    }
}

fn clamp(v: f64) -> f64 {
    v.clamp(0.0, 100.0)
}

/// `██████░░░░░░`: `width` cells filled in proportion, clamped.
pub fn usage_bar(percent: f64, width: usize) -> String {
    let filled = ((clamp(percent) / 100.0) * width as f64).round() as usize;
    "█".repeat(filled) + &"░".repeat(width - filled)
}

fn humanize(key: &str) -> String {
    let words = key.replace('_', " ");
    let mut c = words.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

fn parse_ts(s: Option<&str>) -> Option<Timestamp> {
    s?.parse().ok()
}

/// How much of the window's time has passed, in percent; unknown for windows of no fixed length.
pub fn usage_pace(key: &str, resets_at: Option<&str>, now_ms: i64) -> Option<f64> {
    let length = window_seconds(key)? as f64;
    let resets = parse_ts(resets_at)?;
    let remaining = (resets.as_millisecond() - now_ms) as f64 / 1000.0;
    Some(clamp((length - remaining) / length * 100.0))
}

/// How much of the calendar month has passed, in percent, in `tz`.
pub fn month_pace(now_ms: i64, tz: &TimeZone) -> f64 {
    let Ok(now) = Timestamp::from_millisecond(now_ms) else {
        return 0.0;
    };
    let date = now.to_zoned(tz.clone()).date();
    let edge = |d: jiff::civil::Date| {
        d.to_zoned(tz.clone())
            .map(|z| z.timestamp().as_millisecond())
            .unwrap_or(0)
    };
    let start = edge(date.first_of_month());
    let end = edge(date.last_of_month().tomorrow().unwrap_or(date));
    if end <= start {
        return 0.0;
    }
    clamp((now_ms - start) as f64 / (end - start) as f64 * 100.0)
}

const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// `resets in 2h 5m (Tue 23 Sep 14:00)`, in `tz`; empty without a valid time.
pub fn usage_reset(resets_at: Option<&str>, now_ms: i64, tz: &TimeZone) -> String {
    let Some(resets) = parse_ts(resets_at) else {
        return String::new();
    };
    let seconds = (resets.as_millisecond() - now_ms).div_euclid(1000);
    let relative = if seconds <= 0 {
        "now".to_string()
    } else if seconds < HOUR {
        format!("{}m", seconds / 60)
    } else if seconds < DAY {
        format!("{}h {}m", seconds / HOUR, (seconds % HOUR) / 60)
    } else {
        format!("{}d {}h", seconds / DAY, (seconds % DAY) / HOUR)
    };
    let z = resets.to_zoned(tz.clone());
    let at = format!(
        "{} {:02} {} {:02}:{:02}",
        DAYS[z.weekday().to_sunday_zero_offset() as usize],
        z.day(),
        MONTHS[(z.month() - 1) as usize],
        z.hour(),
        z.minute()
    );
    format!("resets in {relative} ({at})")
}

/// `$1,234.56`, `€5.00`, `CHF 5.00`.
pub fn format_money(minor: f64, exponent: i32, currency: &str) -> String {
    let value = minor / 10f64.powi(exponent);
    let fixed = format!("{:.2}", value.abs());
    let (int, frac) = fixed.split_once('.').unwrap_or((&fixed, "00"));
    let mut grouped = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(c);
    }
    let sign = if value < 0.0 && fixed != "0.00" {
        "-"
    } else {
        ""
    };
    let symbol = match currency {
        "USD" => "$".to_string(),
        "EUR" => "€".to_string(),
        "GBP" => "£".to_string(),
        c => format!("{c} "),
    };
    format!("{symbol}{sign}{grouped}.{frac}")
}

fn money(v: Option<&Value>) -> String {
    let f = |k: &str| v.and_then(|v| v.get(k));
    format_money(
        f("amount_minor").and_then(Value::as_f64).unwrap_or(0.0),
        f("exponent").and_then(Value::as_i64).unwrap_or(2) as i32,
        f("currency").and_then(Value::as_str).unwrap_or("USD"),
    )
}

/// A row title: the label padded so the percentages line up in a monospace font.
fn meter(label: &str, percent: f64, pace: Option<f64>) -> String {
    let mut s = format!(
        "{label:<20} {:>3}%  {}",
        format!("{}", percent.round()),
        usage_bar(percent, 12)
    );
    if let Some(p) = pace {
        s.push_str(&format!("  pace {}%", p.round()));
    }
    s
}

struct Window {
    key: String,
    label: String,
    percent: f64,
    resets_at: Option<String>,
}

/// Every populated rate-limit window, the fullest first.
fn usage_windows(usage: &Value) -> Vec<Window> {
    let mut out: Vec<Window> = usage
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(k, _)| !matches!(k.as_str(), "limits" | "spend" | "extra_usage"))
        .filter_map(|(key, v)| {
            let u = v.as_object()?.get("utilization")?;
            let percent = u
                .as_f64()
                .or_else(|| u.as_str().and_then(|s| s.trim().parse().ok()))?;
            Some(Window {
                key: key.clone(),
                label: window_label(key).map_or_else(|| humanize(key), str::to_string),
                percent,
                resets_at: v.get("resets_at").and_then(Value::as_str).map(String::from),
            })
        })
        .collect();
    out.sort_by(|a, b| b.percent.total_cmp(&a.percent));
    out
}

/// One account's rows, under a heading naming it (and its plan tier).
pub fn usage_rows(
    account: &str,
    usage: Option<&Value>,
    error: Option<&str>,
    now_ms: i64,
    tz: &TimeZone,
) -> Vec<Item> {
    let tier = usage
        .and_then(|u| u.get("rate_limit_tier"))
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty());
    let group = tier.map_or_else(|| account.to_string(), |t| format!("{account} · {t}"));
    let row = |id: &str, title: String, subtitle: String| {
        let mut i = Item::new(item_id("usage", &format!("{account}:{id}")), title);
        i.subtitle = (!subtitle.is_empty()).then_some(subtitle);
        i.section = Some(group.clone());
        i.url = Some(CLAUDE_USAGE_URL.into());
        i
    };
    let Some(usage) = usage else {
        return vec![row(
            "error",
            "Could not load usage".into(),
            error.unwrap_or("No answer").into(),
        )];
    };
    let mut rows: Vec<Item> = usage_windows(usage)
        .into_iter()
        .map(|w| {
            let pace = usage_pace(&w.key, w.resets_at.as_deref(), now_ms);
            row(
                &w.key,
                meter(&w.label, w.percent, pace),
                usage_reset(w.resets_at.as_deref(), now_ms, tz),
            )
        })
        .collect();

    let spend = usage.get("spend").filter(|s| s.is_object());
    let extra = usage.get("extra_usage").filter(|s| s.is_object());
    let get = |v: Option<&Value>, k: &str| v.and_then(|v| v.get(k)).cloned();
    if get(spend, "enabled") == Some(json!(true)) {
        let severity = get(spend, "severity")
            .and_then(|s| s.as_str().map(String::from))
            .filter(|s| !s.is_empty() && s != "normal")
            .map(|s| format!("  [{s}]"))
            .unwrap_or_default();
        let percent = get(spend, "percent")
            .and_then(|p| p.as_f64())
            .unwrap_or(0.0);
        rows.push(row(
            "spend",
            meter("Monthly spend", percent, Some(month_pace(now_ms, tz))),
            format!(
                "{} of {}{severity}",
                money(spend.and_then(|s| s.get("used"))),
                money(spend.and_then(|s| s.get("limit")))
            ),
        ));
    } else if get(extra, "is_enabled") == Some(json!(true)) {
        let currency = get(extra, "currency")
            .and_then(|c| c.as_str().map(String::from))
            .unwrap_or_else(|| "USD".into());
        let places = get(extra, "decimal_places")
            .and_then(|p| p.as_i64())
            .unwrap_or(2) as i32;
        let n = |k: &str| get(extra, k).and_then(|v| v.as_f64()).unwrap_or(0.0);
        rows.push(row(
            "extra",
            meter(
                "Extra credits",
                n("utilization"),
                Some(month_pace(now_ms, tz)),
            ),
            format!(
                "{} of {}",
                format_money(n("used_credits"), places, &currency),
                format_money(n("monthly_limit"), places, &currency)
            ),
        ));
    }
    if rows.is_empty() {
        rows.push(row(
            "none",
            "No usage limits reported for this account".into(),
            String::new(),
        ));
    }
    rows
}

pub fn usage_needs_sync(fetched_at: u64, now: u64) -> bool {
    now.saturating_sub(fetched_at) >= USAGE_SYNC_AFTER_MS
}

/// `just now`, `12 min ago`, `2h 5m ago`, `3 days ago`.
pub fn usage_age(fetched_at: u64, now: u64) -> String {
    let minutes = ((now as i64 - fetched_at as i64).div_euclid(MINUTE_MS)).max(0);
    if minutes < 1 {
        return "just now".into();
    }
    if minutes < 60 {
        return format!("{minutes} min ago");
    }
    let hours = minutes / 60;
    if hours < 48 {
        return format!("{hours}h {}m ago", minutes % 60);
    }
    format!("{} days ago", hours / 24)
}

/// Green under 15 minutes, yellow up to an hour, red beyond.
pub fn usage_age_tone(fetched_at: u64, now: u64) -> Tone {
    let minutes = (now as i64 - fetched_at as i64) as f64 / MINUTE_MS as f64;
    if minutes < 15.0 {
        Tone::Ok
    } else if minutes <= 60.0 {
        Tone::Warn
    } else {
        Tone::Bad
    }
}

/// Where the last sync stands.
#[derive(Clone, Debug, PartialEq)]
pub enum SyncState {
    Cached,
    Syncing,
    Synced,
    Failed(String),
}

/// The first row: how old the usage below it is, and whether it is being synced.
pub fn usage_status_row(fetched_at: u64, now: u64, state: &SyncState) -> Item {
    let age = usage_age(fetched_at, now);
    let subtitle = match state {
        SyncState::Synced => "Synced — cached for the next 5 min".to_string(),
        SyncState::Syncing => "Syncing in the background…".into(),
        SyncState::Cached => "Fresh — synced again once it is 5 min old".into(),
        SyncState::Failed(why) => format!("Sync failed: {why}"),
    };
    let mut i = Item::new(
        item_id("usage", "status"),
        if *state == SyncState::Synced {
            format!("Usage synced {age}")
        } else {
            format!("Cached usage from {age}")
        },
    );
    i.subtitle = Some(subtitle);
    i.section = Some("Usage".into());
    i.badge = Some(Badge {
        text: age,
        tone: usage_age_tone(fetched_at, now),
    });
    i
}

// ---- accounts, credentials, endpoints ----

fn expand_home(path: &str, home: &Path) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None if path == "~" => home.to_path_buf(),
        None => PathBuf::from(path),
    }
}

/// `name = /path/to/.claude` per line, `#` comments, `~` for home. With none, `default = ~/.claude`.
pub fn parse_accounts(text: &str) -> Vec<(String, String)> {
    let accounts: Vec<(String, String)> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .map(|(n, p)| (n.trim().to_string(), p.trim().to_string()))
        .filter(|(n, p)| !n.is_empty() && !p.is_empty())
        .collect();
    if accounts.is_empty() {
        vec![("default".into(), "~/.claude".into())]
    } else {
        accounts
    }
}

pub fn needs_refresh(expires_at_ms: u64, now_ms: u64) -> bool {
    now_ms + REFRESH_MARGIN_MS >= expires_at_ms
}

/// The credentials document with a refreshed token in it; the refresh token rotates only when
/// the answer carries a new one.
pub fn with_refreshed_token(mut doc: Value, answer: &Value, now_ms: u64) -> Result<Value, String> {
    let access = answer
        .get("access_token")
        .and_then(Value::as_str)
        .ok_or("the token refresh sent no access token")?;
    let expires_in = answer
        .get("expires_in")
        .and_then(Value::as_u64)
        .unwrap_or(3600);
    let oauth = doc
        .get_mut("claudeAiOauth")
        .and_then(Value::as_object_mut)
        .ok_or("the credentials hold no claudeAiOauth")?;
    oauth.insert("accessToken".into(), json!(access));
    if let Some(r) = answer.get("refresh_token").and_then(Value::as_str) {
        oauth.insert("refreshToken".into(), json!(r));
    }
    oauth.insert("expiresAt".into(), json!(now_ms + expires_in * 1000));
    Ok(doc)
}

/// Written beside the original and renamed over it, readable by the user alone. A failure
/// leaves the original untouched.
fn write_credentials(path: &Path, doc: &Value) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = path.with_extension("json.tmp");
    let text = serde_json::to_string_pretty(doc).map_err(|e| e.to_string())?;
    let r = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .and_then(|()| std::fs::rename(&tmp, path));
    r.map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("could not update {}: {e}", path.display())
    })
}

/// The last usage fetched with any usage in it.
#[derive(Debug)]
pub struct UsageCache {
    pub accounts: Value,
    pub fetched_at: u64,
}

impl UsageCache {
    fn to_value(&self) -> Value {
        json!({"accounts": self.accounts, "fetchedAt": self.fetched_at})
    }

    fn from_value(v: &Value) -> Option<UsageCache> {
        Some(UsageCache {
            accounts: v.get("accounts")?.clone(),
            fetched_at: v.get("fetchedAt")?.as_u64()?,
        })
    }
}

/// Whether a fetch is worth caching: one where every account failed would only hide the last
/// good numbers.
pub fn has_usage(answer: &Value) -> bool {
    answer["accounts"]
        .as_array()
        .is_some_and(|a| a.iter().any(|x| x.get("usage").is_some()))
}

fn net(e: impl std::fmt::Display) -> String {
    format!("Could not reach Claude: {e}")
}

const CONF_NAME: &str = "claude-usage.conf";

/// Where the accounts file is looked for, first match wins: the magic palette config, then the
/// kaihuman and omarchy files as read-only fallbacks. `config` = `Paths::config`
/// (`<xdg config>/magic/palette`).
pub fn conf_candidates(config: &Path, omarchy: Option<&Path>) -> Vec<PathBuf> {
    let mut v = vec![config.join(CONF_NAME)];
    if let Some(xdg) = config.parent().and_then(Path::parent) {
        v.push(xdg.join("kaihuman").join(CONF_NAME));
    }
    v.extend(omarchy.map(Path::to_path_buf));
    v
}

/// The first candidate that reads, with its text.
pub fn find_conf(candidates: &[PathBuf]) -> Option<(PathBuf, String)> {
    candidates
        .iter()
        .find_map(|p| Some((p.clone(), std::fs::read_to_string(p).ok()?)))
}

fn system_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// What a query thread needs; shared with the mode.
struct Shared {
    conf: Vec<PathBuf>,
    base: Option<String>,
    cache: PathBuf,
    home: PathBuf,
    now: Box<dyn Fn() -> u64 + Send + Sync>,
}

/// The Claude usage mode.
pub struct Usage {
    meta: ModeMeta,
    shared: std::sync::Arc<Shared>,
}

impl Usage {
    /// Production wiring: env for the omarchy file and the API origin, `ctx.paths` for the rest.
    pub fn from_ctx(ctx: Ctx) -> Self {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let omarchy = var("OMARCHY_CLAUDE_USAGE_CONF").map(PathBuf::from);
        Usage::with(
            ctx.meta,
            conf_candidates(&ctx.paths.config, omarchy.as_deref()),
            var("MAGIC_PALETTE_CLAUDE_API").or_else(|| var("KAIHUMAN_CLAUDE_API")),
            ctx.paths.cache.join("claude-usage.json"),
            var("HOME").map_or_else(|| PathBuf::from("."), PathBuf::from),
            Box::new(system_now_ms),
        )
    }

    /// Everything injected (tests): conf candidates, API origin, cache file, home, clock (ms).
    pub fn with(
        meta: ModeMeta,
        conf: Vec<PathBuf>,
        base: Option<String>,
        cache: PathBuf,
        home: PathBuf,
        now: Box<dyn Fn() -> u64 + Send + Sync>,
    ) -> Self {
        Usage {
            meta,
            shared: std::sync::Arc::new(Shared {
                conf,
                base: base.map(|b| b.trim_end_matches('/').to_string()),
                cache,
                home,
                now,
            }),
        }
    }
}

impl Shared {
    fn token_url(&self) -> String {
        format!(
            "{}/v1/oauth/token",
            self.base.as_deref().unwrap_or(TOKEN_ORIGIN)
        )
    }

    fn usage_url(&self) -> String {
        format!(
            "{}/api/oauth/usage",
            self.base.as_deref().unwrap_or(USAGE_ORIGIN)
        )
    }

    fn access_token(&self, http: &ureq::Agent, dir: &Path, now: u64) -> Result<String, String> {
        let path = dir.join(".credentials.json");
        let text = std::fs::read_to_string(&path)
            .map_err(|_| format!("No Claude credentials in {}", dir.display()))?;
        let doc: Value = serde_json::from_str(&text)
            .map_err(|e| format!("{} is unreadable: {e}", path.display()))?;
        let oauth = doc.get("claudeAiOauth").cloned().unwrap_or_default();
        let Some(token) = oauth.get("accessToken").and_then(Value::as_str) else {
            return Err("No OAuth token — run `claude` to sign in".into());
        };
        let expires_at = oauth.get("expiresAt").and_then(Value::as_u64).unwrap_or(0);
        if !needs_refresh(expires_at, now) {
            return Ok(token.to_string());
        }
        let refresh = oauth
            .get("refreshToken")
            .and_then(Value::as_str)
            .ok_or("The token expired and there is no refresh token — run `claude` to sign in")?;
        let body = json!({"grant_type": "refresh_token", "refresh_token": refresh,
            "client_id": CLIENT_ID});
        let mut resp = http
            .post(&self.token_url())
            .header("anthropic-beta", OAUTH_BETA)
            .header("User-Agent", USER_AGENT)
            .header("Content-Type", "application/json")
            .send(body.to_string().as_bytes())
            .map_err(net)?;
        let status = resp.status();
        if !status.is_success() {
            return Err(format!(
                "Refreshing the token failed ({status}) — open Claude Code to sign in again"
            ));
        }
        let answer: Value =
            serde_json::from_str(&resp.body_mut().read_to_string().map_err(net)?).map_err(net)?;
        let doc = with_refreshed_token(doc, &answer, now)?;
        // The rotated refresh token is only in `doc`: keep going with it even when the
        // write-back fails (the file stays as it was).
        if let Err(e) = write_credentials(&path, &doc) {
            eprintln!("magic-palette: {e}");
        }
        Ok(doc["claudeAiOauth"]["accessToken"]
            .as_str()
            .unwrap_or_default()
            .to_string())
    }

    fn account_usage(&self, http: &ureq::Agent, dir: &Path, now: u64) -> Result<Value, String> {
        let token = self.access_token(http, dir, now)?;
        let mut resp = http
            .get(&self.usage_url())
            .header("Authorization", &format!("Bearer {token}"))
            .header("anthropic-beta", OAUTH_BETA)
            .header("anthropic-version", "2023-06-01")
            .header("User-Agent", USER_AGENT)
            .call()
            .map_err(net)?;
        if !resp.status().is_success() {
            return Err(format!(
                "Claude answered {} — open Claude Code to sign in again",
                resp.status().as_u16()
            ));
        }
        let text = resp
            .body_mut()
            .read_to_string()
            .map_err(|e| format!("Could not read the usage: {e}"))?;
        serde_json::from_str(&text).map_err(|e| format!("Could not read the usage: {e}"))
    }

    /// Every account's usage, or why there is none: one failing never hides the others.
    fn fetch(&self, conf: &str) -> UsageCache {
        let http: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(20)))
            .build()
            .into();
        let now = (self.now)();
        let accounts: Vec<Value> = parse_accounts(conf)
            .into_iter()
            .map(|(name, dir)| {
                match self.account_usage(&http, &expand_home(&dir, &self.home), now) {
                    Ok(usage) => json!({"name": name, "usage": usage}),
                    Err(error) => json!({"name": name, "error": error}),
                }
            })
            .collect();
        UsageCache {
            accounts: Value::Array(accounts),
            fetched_at: now,
        }
    }

    /// Fetches and, when any account answered, stores the cache.
    fn sync(&self, conf: &str) -> (UsageCache, bool) {
        let fresh = self.fetch(conf);
        let good = has_usage(&json!({"accounts": fresh.accounts}));
        if good {
            let _ = write_json(&self.cache, &fresh.to_value());
        }
        (fresh, good)
    }

    fn cached(&self) -> Option<UsageCache> {
        UsageCache::from_value(&read_json(&self.cache)?)
    }
}

fn rows_of(accounts: &Value, now: u64) -> Vec<Item> {
    let tz = TimeZone::system();
    accounts
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|a| {
            usage_rows(
                a["name"].as_str().unwrap_or("?"),
                a.get("usage"),
                a.get("error").and_then(Value::as_str),
                now as i64,
                &tz,
            )
        })
        .collect()
}

fn with_status(c: &UsageCache, now: u64, state: &SyncState) -> Vec<Item> {
    let mut items = vec![usage_status_row(c.fetched_at, now, state)];
    items.extend(rows_of(&c.accounts, now));
    items
}

fn first_error(accounts: &Value) -> String {
    accounts
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|a| a.get("error").and_then(Value::as_str))
        .unwrap_or("No answer")
        .to_string()
}

impl Mode for Usage {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }

    fn query(&mut self, _q: &Query, sink: Sink) {
        let sh = &self.shared;
        let Some((_, conf)) = find_conf(&sh.conf) else {
            sink.empty(format!(
                "Claude usage is off: create {} (name = ~/.claude, one account per line)",
                sh.conf[0].display()
            ));
            return;
        };
        let now = (sh.now)();
        let cached = sh.cached();
        if let Some(c) = cached
            .as_ref()
            .filter(|c| !usage_needs_sync(c.fetched_at, now))
        {
            sink.items(with_status(c, now, &SyncState::Cached));
            return;
        }
        if let Some(c) = &cached {
            sink.more(with_status(c, now, &SyncState::Syncing), true);
        }
        let sh = self.shared.clone();
        std::thread::spawn(move || {
            let (fresh, good) = sh.sync(&conf);
            let items = match (good, &cached) {
                (true, _) => with_status(&fresh, now, &SyncState::Synced),
                (false, Some(c)) => {
                    let why = SyncState::Failed(first_error(&fresh.accounts));
                    with_status(c, now, &why)
                }
                (false, None) => rows_of(&fresh.accounts, now),
            };
            sink.items(items);
        });
    }
}

/// Registry constructor.
pub fn new(ctx: Ctx) -> Box<dyn Mode> {
    Box::new(Usage::from_ctx(ctx))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tz() -> TimeZone {
        jiff::tz::offset(2).to_time_zone()
    }

    fn local(y: i16, m: i8, d: i8, h: i8, min: i8) -> i64 {
        jiff::civil::date(y, m, d)
            .at(h, min, 0, 0)
            .to_zoned(tz())
            .unwrap()
            .timestamp()
            .as_millisecond()
    }

    fn iso(ms: i64) -> String {
        Timestamp::from_millisecond(ms).unwrap().to_string()
    }

    fn now() -> i64 {
        local(2026, 9, 23, 12, 0)
    }

    fn in_hours(h: i64) -> String {
        iso(now() + h * 3_600_000)
    }

    #[test]
    fn bar_fills_twelve_cells_clamped() {
        assert_eq!(usage_bar(50.0, 12), "██████░░░░░░");
        assert_eq!(usage_bar(-5.0, 12), "░".repeat(12));
        assert_eq!(usage_bar(250.0, 12), "█".repeat(12));
    }

    #[test]
    fn pace_is_how_much_of_a_known_window_has_passed() {
        assert_eq!(
            usage_pace("five_hour", Some(&in_hours(1)), now()),
            Some(80.0)
        );
        assert_eq!(
            usage_pace("seven_day", Some(&in_hours(7 * 24)), now()),
            Some(0.0)
        );
        assert_eq!(usage_pace("something_new", Some(&in_hours(1)), now()), None);
        assert_eq!(usage_pace("five_hour", None, now()), None);
    }

    #[test]
    fn month_pace_is_how_much_of_the_month_has_passed() {
        assert_eq!(month_pace(now(), &tz()), 75.0);
        assert_eq!(month_pace(local(2026, 2, 1, 0, 0), &tz()), 0.0);
        assert_eq!(month_pace(local(2026, 2, 15, 0, 0), &tz()), 50.0);
    }

    #[test]
    fn reset_says_how_long_and_when() {
        let r = |ms: i64| usage_reset(Some(&iso(ms)), now(), &tz());
        assert_eq!(
            r(local(2026, 9, 23, 12, 45)),
            "resets in 45m (Wed 23 Sep 12:45)"
        );
        assert_eq!(
            r(local(2026, 9, 23, 14, 5)),
            "resets in 2h 5m (Wed 23 Sep 14:05)"
        );
        assert_eq!(
            r(local(2026, 9, 26, 15, 0)),
            "resets in 3d 3h (Sat 26 Sep 15:00)"
        );
        assert!(r(local(2026, 9, 23, 11, 0)).starts_with("resets in now"));
        assert_eq!(usage_reset(None, now(), &tz()), "");
        assert_eq!(usage_reset(Some("garbage"), now(), &tz()), "");
    }

    #[test]
    fn money_uses_known_symbols_and_the_code_otherwise() {
        assert_eq!(format_money(123456.0, 2, "USD"), "$1,234.56");
        assert_eq!(format_money(500.0, 2, "EUR"), "€5.00");
        assert_eq!(format_money(5.0, 0, "CHF"), "CHF 5.00");
        assert_eq!(format_money(123456789.0, 2, "GBP"), "£1,234,567.89");
    }

    fn rows(account: &str, u: Option<Value>, e: Option<&str>) -> Vec<Item> {
        usage_rows(account, u.as_ref(), e, now(), &tz())
    }

    #[test]
    fn rows_list_windows_fullest_first_under_the_account_and_tier() {
        let r = rows(
            "work",
            Some(json!({
                "rate_limit_tier": "max_20x",
                "five_hour": {"utilization": 12, "resets_at": in_hours(1)},
                "seven_day": {"utilization": 64.4, "resets_at": in_hours(24)},
                "seven_day_opus": null,
                "something_new": {"utilization": 3},
            })),
            None,
        );
        let titles: Vec<&str> = r.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(
            titles,
            vec![
                format!(
                    "Weekly (all models)   64%  {}  pace 86%",
                    usage_bar(64.4, 12)
                ),
                format!(
                    "Session (5h)          12%  {}  pace 80%",
                    usage_bar(12.0, 12)
                ),
                format!("Something new          3%  {}", usage_bar(3.0, 12)),
            ]
        );
        assert_eq!(r[0].section.as_deref(), Some("work · max_20x"));
        assert_eq!(r[0].url.as_deref(), Some(CLAUDE_USAGE_URL));
        assert_eq!(r[0].id, "usage:work:seven_day");
        assert!(
            r[1].subtitle
                .as_deref()
                .unwrap()
                .starts_with("resets in 1h 0m")
        );
    }

    #[test]
    fn rows_add_spend_with_a_severity_worth_mentioning() {
        let r = rows(
            "me",
            Some(
                json!({"spend": {"enabled": true, "percent": 90, "severity": "warning",
                "used": {"amount_minor": 9000, "exponent": 2, "currency": "USD"},
                "limit": {"amount_minor": 10000, "exponent": 2, "currency": "USD"}}}),
            ),
            None,
        );
        assert!(r[0].title.contains("Monthly spend"));
        assert!(r[0].title.ends_with("pace 75%"));
        assert_eq!(
            r[0].subtitle.as_deref(),
            Some("$90.00 of $100.00  [warning]")
        );
    }

    #[test]
    fn rows_show_extra_usage_when_there_is_no_spend() {
        let r = rows(
            "me",
            Some(
                json!({"extra_usage": {"is_enabled": true, "utilization": 10,
                "used_credits": 250, "monthly_limit": 2500}}),
            ),
            None,
        );
        assert!(r[0].title.contains("Extra credits"));
        assert!(r[0].title.ends_with("pace 75%"));
        assert_eq!(r[0].subtitle.as_deref(), Some("$2.50 of $25.00"));
    }

    #[test]
    fn rows_say_when_there_is_nothing_or_why_there_is_no_answer() {
        assert_eq!(
            rows("me", Some(json!({})), None)[0].title,
            "No usage limits reported for this account"
        );
        let e = &rows("me", None, Some("no credentials in ~/.claude"))[0];
        assert_eq!(e.title, "Could not load usage");
        assert_eq!(e.subtitle.as_deref(), Some("no credentials in ~/.claude"));
        assert_eq!(e.section.as_deref(), Some("me"));
        assert_eq!(
            rows("me", None, None)[0].subtitle.as_deref(),
            Some("No answer")
        );
    }

    const T: u64 = 1_790_000_000_000;
    fn ago(minutes: f64) -> u64 {
        T - (minutes * 60_000.0) as u64
    }

    #[test]
    fn syncs_only_once_the_cache_is_5_minutes_old() {
        assert!(!usage_needs_sync(ago(4.9), T));
        assert!(usage_needs_sync(ago(5.0), T));
    }

    #[test]
    fn age_text() {
        assert_eq!(usage_age(ago(0.5), T), "just now");
        assert_eq!(usage_age(ago(12.0), T), "12 min ago");
        assert_eq!(usage_age(ago(125.0), T), "2h 5m ago");
        assert_eq!(usage_age(ago(3.0 * 24.0 * 60.0), T), "3 days ago");
    }

    #[test]
    fn age_tone() {
        assert_eq!(usage_age_tone(ago(14.0), T), Tone::Ok);
        assert_eq!(usage_age_tone(ago(15.0), T), Tone::Warn);
        assert_eq!(usage_age_tone(ago(60.0), T), Tone::Warn);
        assert_eq!(usage_age_tone(ago(61.0), T), Tone::Bad);
    }

    #[test]
    fn status_row_texts() {
        let s = usage_status_row(ago(12.0), T, &SyncState::Synced);
        assert_eq!(s.title, "Usage synced 12 min ago");
        let f = usage_status_row(ago(12.0), T, &SyncState::Failed("x".into()));
        assert_eq!(f.title, "Cached usage from 12 min ago");
        assert_eq!(f.subtitle.as_deref(), Some("Sync failed: x"));
        assert_eq!(f.id, "usage:status");
    }

    #[test]
    fn reads_accounts_like_omarchy() {
        let text = "# accounts\ndefault = ~/.claude\nwork= ~/.config/claude-work \nbroken\n = x\n";
        assert_eq!(
            parse_accounts(text),
            vec![
                ("default".to_string(), "~/.claude".to_string()),
                ("work".to_string(), "~/.config/claude-work".to_string()),
            ]
        );
        assert_eq!(
            parse_accounts("# nothing\n"),
            vec![("default".to_string(), "~/.claude".to_string())]
        );
    }

    #[test]
    fn refreshes_a_minute_before_expiry() {
        assert!(!needs_refresh(1_000_000, 1_000_000 - REFRESH_MARGIN_MS - 1));
        assert!(needs_refresh(1_000_000, 1_000_000 - REFRESH_MARGIN_MS));
        assert!(needs_refresh(0, 5));
    }

    #[test]
    fn refreshed_token_keeps_the_rest_of_the_credentials() {
        let doc = json!({"claudeAiOauth": {"accessToken": "old", "refreshToken": "r1",
            "expiresAt": 1, "scopes": ["x"]}, "other": true});
        let rotated = with_refreshed_token(
            doc.clone(),
            &json!({"access_token": "new", "refresh_token": "r2", "expires_in": 60}),
            1_000,
        )
        .unwrap();
        assert_eq!(
            rotated,
            json!({"claudeAiOauth": {"accessToken": "new", "refreshToken": "r2",
                "expiresAt": 61_000, "scopes": ["x"]}, "other": true})
        );
        let kept = with_refreshed_token(doc, &json!({"access_token": "new"}), 0).unwrap();
        assert_eq!(kept["claudeAiOauth"]["refreshToken"], "r1");
        assert_eq!(kept["claudeAiOauth"]["expiresAt"], 3_600_000);
        assert!(with_refreshed_token(json!({}), &json!({"access_token": "x"}), 0).is_err());
    }

    #[test]
    fn caches_only_an_answer_with_usage_in_it() {
        assert!(has_usage(
            &json!({"accounts": [{"name": "a", "error": "x"}, {"name": "b", "usage": {}}]})
        ));
        assert!(!has_usage(
            &json!({"accounts": [{"name": "a", "error": "x"}]})
        ));
        assert!(!has_usage(&json!({"accounts": []})));
    }

    #[test]
    fn credentials_are_written_0600() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".credentials.json");
        write_credentials(&path, &json!({"a": 1})).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn usage_conf_lookup_order() {
        let dir = tempfile::tempdir().unwrap();
        let xdg = dir.path().join("cfg");
        let config = xdg.join("magic/palette");
        let kai = xdg.join("kaihuman/claude-usage.conf");
        let omarchy = dir.path().join("omarchy.conf");
        let c = conf_candidates(&config, Some(&omarchy));
        assert_eq!(
            c,
            vec![
                config.join("claude-usage.conf"),
                kai.clone(),
                omarchy.clone()
            ]
        );
        assert!(find_conf(&c).is_none());
        std::fs::write(&omarchy, "o = ~/o").unwrap();
        assert_eq!(find_conf(&c).unwrap().1, "o = ~/o");
        std::fs::create_dir_all(kai.parent().unwrap()).unwrap();
        std::fs::write(&kai, "k = ~/k").unwrap();
        assert_eq!(find_conf(&c).unwrap().0, kai);
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(config.join("claude-usage.conf"), "m = ~/m").unwrap();
        assert_eq!(find_conf(&c).unwrap().1, "m = ~/m");
    }
}
