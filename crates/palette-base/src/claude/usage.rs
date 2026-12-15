//! Mode: Claude usage (`u`, opt-in; group `claude`).
//!
//! Moved from palette-kaihuman (plan palette-7 F18). Rows, pace, reset text, money and age tone
//! are pure; the mode fetches every account in a thread. It answers only when accounts are
//! configured: the profiles of `$XDG_CONFIG_HOME/magic/claude.toml` (when it has any), else
//! `$XDG_CONFIG_HOME/magic/palette/claude-usage.conf`, then the read-only fallbacks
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
use palette_core::proto::{Badge, Item, Meter, Tone};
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

/// A row title: the label padded so the percentages line up in a monospace font. The bar itself
/// is the row's [`Meter`] accessory (design round 3).
fn meter(label: &str, percent: f64, pace: Option<f64>) -> String {
    let mut s = format!("{label:<20} {:>3}%", format!("{}", percent.round()));
    if let Some(p) = pace {
        s.push_str(&format!("  pace {}%", p.round()));
    }
    s
}

/// The meter accessory: fill = usage, tick = pace; warn from 75 %, bad from 90 %.
pub fn usage_meter(percent: f64, pace: Option<f64>) -> Meter {
    let p = clamp(percent);
    Meter {
        value: p / 100.0,
        mark: pace.map(|x| clamp(x) / 100.0),
        tone: if p >= 90.0 {
            Some(Tone::Bad)
        } else if p >= 75.0 {
            Some(Tone::Warn)
        } else {
            None
        },
    }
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
            let mut i = row(
                &w.key,
                meter(&w.label, w.percent, pace),
                usage_reset(w.resets_at.as_deref(), now_ms, tz),
            );
            i.meter = Some(usage_meter(w.percent, pace));
            i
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
        let pace = Some(month_pace(now_ms, tz));
        let mut i = row(
            "spend",
            meter("Monthly spend", percent, pace),
            format!(
                "{} of {}{severity}",
                money(spend.and_then(|s| s.get("used"))),
                money(spend.and_then(|s| s.get("limit")))
            ),
        );
        i.meter = Some(usage_meter(percent, pace));
        rows.push(i);
    } else if get(extra, "is_enabled") == Some(json!(true)) {
        let currency = get(extra, "currency")
            .and_then(|c| c.as_str().map(String::from))
            .unwrap_or_else(|| "USD".into());
        let places = get(extra, "decimal_places")
            .and_then(|p| p.as_i64())
            .unwrap_or(2) as i32;
        let n = |k: &str| get(extra, k).and_then(|v| v.as_f64()).unwrap_or(0.0);
        let pace = Some(month_pace(now_ms, tz));
        let mut i = row(
            "extra",
            meter("Extra credits", n("utilization"), pace),
            format!(
                "{} of {}",
                format_money(n("used_credits"), places, &currency),
                format_money(n("monthly_limit"), places, &currency)
            ),
        );
        i.meter = Some(usage_meter(n("utilization"), pace));
        rows.push(i);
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

use palette_core::claude_conf::{SETUP_COMMAND, expand_home};
pub use palette_core::claude_conf::{conf_candidates, find_conf, parse_accounts};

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
    let text = serde_json::to_string_pretty(doc).map_err(|e| e.to_string())?;
    crate::clipboard::store::write_private(path, text.as_bytes())
        .map_err(|e| format!("could not update {}: {e}", path.display()))
}

/// The last usage fetched per account. Each account entry is `{name, usage?, fetchedAt?, error?,
/// retryAt?, rl429?}`: `usage` is the last good answer and survives a failed sync (`error` then
/// sits beside it); `retryAt` (ms) is the 429 backoff, `rl429` the consecutive 429 count. Files
/// written before this (`{name, usage}` only) still load; their age is the top-level one.
#[derive(Debug)]
pub struct UsageCache {
    pub accounts: Value,
    /// When the newest usage in it was fetched.
    pub fetched_at: u64,
    /// When a sync last ran, answered or not: the next one waits [`USAGE_SYNC_AFTER_MS`] from it.
    pub attempted_at: u64,
}

impl UsageCache {
    fn to_value(&self) -> Value {
        json!({"accounts": self.accounts, "fetchedAt": self.fetched_at,
            "attemptedAt": self.attempted_at})
    }

    fn from_value(v: &Value) -> Option<UsageCache> {
        let fetched_at = v.get("fetchedAt")?.as_u64()?;
        Some(UsageCache {
            accounts: v.get("accounts")?.clone(),
            fetched_at,
            attempted_at: v
                .get("attemptedAt")
                .and_then(Value::as_u64)
                .unwrap_or(fetched_at),
        })
    }
}

/// A 429 waits at least this long before the next call for that account.
const BACKOFF_MIN_MS: u64 = 5 * 60_000;
const BACKOFF_MAX_MS: u64 = 60 * 60_000;

/// How long to leave an account alone after its `n`th consecutive 429: `Retry-After` or 5 min,
/// whichever is longer, doubling per further 429, capped at 1 h (a longer `Retry-After` wins).
pub fn backoff_ms(retry_after_s: Option<u64>, n: u64) -> u64 {
    let ra = retry_after_s.unwrap_or(0).saturating_mul(1000);
    let base = ra.max(BACKOFF_MIN_MS);
    let doubled = base.saturating_mul(1 << n.saturating_sub(1).min(10));
    doubled.min(BACKOFF_MAX_MS.max(ra))
}

/// Why one account failed; `status` and `retry_after_s` only for an HTTP answer.
struct AccErr {
    msg: String,
    status: Option<u16>,
    retry_after_s: Option<u64>,
}

impl From<String> for AccErr {
    fn from(msg: String) -> Self {
        AccErr {
            msg,
            status: None,
            retry_after_s: None,
        }
    }
}

/// `Claude answered 429 (rate_limit_error: slow down)`; only 401/403 suggest signing in again.
fn http_error(status: u16, body: &str) -> String {
    let err = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.get("error").cloned());
    let field = |k: &str| {
        err.as_ref()
            .and_then(|e| e.get(k))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(String::from)
    };
    let detail = match (field("type"), field("message")) {
        (Some(t), Some(m)) => Some(format!("{t}: {m}")),
        (None, Some(m)) => Some(m),
        _ => None,
    }
    .map(|d| {
        let cut: String = d.chars().take(120).collect();
        if cut.len() < d.len() {
            format!("{cut}…")
        } else {
            cut
        }
    });
    let mut s = format!("Claude answered {status}");
    if let Some(d) = detail {
        s.push_str(&format!(" ({d})"));
    }
    if matches!(status, 401 | 403) {
        s.push_str(" — open Claude Code to sign in again");
    }
    s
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
    /// One sync at a time: the endpoint rate-limits per token and a query runs per keystroke.
    syncing: std::sync::atomic::AtomicBool,
}

/// Clears [`Shared::syncing`] when the sync thread ends, even by panic.
struct SyncGuard(std::sync::Arc<Shared>);

impl Drop for SyncGuard {
    fn drop(&mut self) {
        self.0
            .syncing
            .store(false, std::sync::atomic::Ordering::Release);
    }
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
                syncing: std::sync::atomic::AtomicBool::new(false),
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

    fn account_usage(&self, http: &ureq::Agent, dir: &Path, now: u64) -> Result<Value, AccErr> {
        let token = self.access_token(http, dir, now)?;
        let mut resp = http
            .get(&self.usage_url())
            .header("Authorization", &format!("Bearer {token}"))
            .header("anthropic-beta", OAUTH_BETA)
            .header("anthropic-version", "2023-06-01")
            .header("User-Agent", USER_AGENT)
            .call()
            .map_err(net)?;
        let status = resp.status().as_u16();
        if !resp.status().is_success() {
            let retry_after_s = resp
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse().ok());
            let body = resp.body_mut().read_to_string().unwrap_or_default();
            return Err(AccErr {
                msg: http_error(status, &body),
                status: Some(status),
                retry_after_s,
            });
        }
        let text = resp
            .body_mut()
            .read_to_string()
            .map_err(|e| format!("Could not read the usage: {e}"))?;
        Ok(serde_json::from_str(&text).map_err(|e| format!("Could not read the usage: {e}"))?)
    }

    /// Every account's usage, or why there is none: one failing never hides the others, and a
    /// failure keeps the account's last good usage. An account in 429 backoff is not called.
    fn fetch(&self, conf: &str, prev: Option<&UsageCache>) -> UsageCache {
        let http: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(20)))
            .build()
            .into();
        let now = (self.now)();
        let accounts: Vec<Value> = parse_accounts(conf)
            .into_iter()
            .map(|(name, dir)| {
                let old = prev
                    .and_then(|p| p.accounts.as_array())
                    .and_then(|a| a.iter().find(|x| x["name"] == json!(name)));
                // Entries from an old cache carry no age of their own.
                let mut entry = old.cloned().unwrap_or_else(|| json!({"name": name}));
                if entry.get("usage").is_some() && entry.get("fetchedAt").is_none() {
                    entry["fetchedAt"] = json!(prev.map_or(0, |p| p.fetched_at));
                }
                if entry["retryAt"].as_u64().is_some_and(|t| now < t) {
                    return entry;
                }
                match self.account_usage(&http, &expand_home(&dir, &self.home), now) {
                    Ok(usage) => json!({"name": name, "usage": usage, "fetchedAt": now}),
                    Err(e) => {
                        let o = entry.as_object_mut().expect("an object");
                        let n = o.get("rl429").and_then(Value::as_u64).unwrap_or(0);
                        o.remove("retryAt");
                        o.remove("rl429");
                        o.insert("error".into(), json!(e.msg));
                        if e.status == Some(429) {
                            o.insert("rl429".into(), json!(n + 1));
                            o.insert(
                                "retryAt".into(),
                                json!(now + backoff_ms(e.retry_after_s, n + 1)),
                            );
                        }
                        entry
                    }
                }
            })
            .collect();
        let fetched_at = accounts
            .iter()
            .filter_map(|a| a["fetchedAt"].as_u64())
            .max()
            .unwrap_or(now);
        UsageCache {
            accounts: Value::Array(accounts),
            fetched_at,
            attempted_at: now,
        }
    }

    /// Fetches and stores the cache, also when every account failed (the backoff and the attempt
    /// time must outlive the query). The flag says whether any account answered.
    fn sync(&self, conf: &str, prev: Option<&UsageCache>) -> (UsageCache, bool) {
        let fresh = self.fetch(conf, prev);
        let answered = fresh.accounts.as_array().is_some_and(|a| {
            a.iter()
                .any(|x| x.get("usage").is_some() && x.get("error").is_none())
        });
        let _ = write_json(&self.cache, &fresh.to_value());
        (fresh, answered)
    }

    fn cached(&self) -> Option<UsageCache> {
        UsageCache::from_value(&read_json(&self.cache)?)
    }
}

fn rows_of(accounts: &Value, fetched_at: u64, now: u64) -> Vec<Item> {
    let tz = TimeZone::system();
    accounts
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|a| account_rows(a, fetched_at, now, &tz))
        .collect()
}

/// One cached account: its usage rows, led by a note when the usage is stale or the account is
/// backing off after a 429.
fn account_rows(a: &Value, fetched_at: u64, now: u64, tz: &TimeZone) -> Vec<Item> {
    let name = a["name"].as_str().unwrap_or("?");
    let error = a.get("error").and_then(Value::as_str).map(|e| {
        match a
            .get("retryAt")
            .and_then(Value::as_u64)
            .filter(|t| *t > now)
        {
            Some(t) => format!(
                "rate limited by Claude, next try in {}m",
                (t - now).div_ceil(60_000)
            ),
            None => e.to_string(),
        }
    });
    let usage = a.get("usage");
    let mut rows = usage_rows(name, usage, error.as_deref(), now as i64, tz);
    if let (Some(_), Some(e)) = (usage, &error) {
        let age = usage_age(a["fetchedAt"].as_u64().unwrap_or(fetched_at), now);
        let mut note = Item::new(
            item_id("usage", &format!("{name}:stale")),
            format!("Stale: {e}"),
        );
        note.subtitle = Some(format!("Numbers below are from {age}"));
        note.section = rows.first().and_then(|r| r.section.clone());
        note.url = Some(CLAUDE_USAGE_URL.into());
        rows.insert(0, note);
    }
    rows
}

fn with_status(c: &UsageCache, now: u64, state: &SyncState) -> Vec<Item> {
    let mut items = vec![usage_status_row(c.fetched_at, now, state)];
    items.extend(rows_of(&c.accounts, c.fetched_at, now));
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
            sink.items(vec![setup_row()]);
            return;
        };
        let now = (sh.now)();
        let cached = sh.cached();
        if let Some(c) = cached
            .as_ref()
            .filter(|c| !usage_needs_sync(c.attempted_at, now))
        {
            sink.items(with_status(c, now, &SyncState::Cached));
            return;
        }
        use std::sync::atomic::Ordering;
        if sh
            .syncing
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            // The running sync fills the cache; this query only shows what there is.
            sink.items(match &cached {
                Some(c) => with_status(c, now, &SyncState::Syncing),
                None => {
                    let mut i = Item::new(item_id("usage", "syncing"), "Syncing Claude usage…");
                    i.ephemeral = true;
                    vec![i]
                }
            });
            return;
        }
        if let Some(c) = &cached {
            sink.more(with_status(c, now, &SyncState::Syncing), true);
        }
        let sh = self.shared.clone();
        std::thread::spawn(move || {
            let guard = SyncGuard(sh.clone());
            let (fresh, answered) = sh.sync(&conf, cached.as_ref());
            let items = if answered {
                with_status(&fresh, now, &SyncState::Synced)
            } else if has_usage(&json!({"accounts": fresh.accounts})) {
                let why = SyncState::Failed(first_error(&fresh.accounts));
                with_status(&fresh, now, &why)
            } else {
                rows_of(&fresh.accounts, fresh.fetched_at, now)
            };
            // Released before the answer goes out: the next query may follow at once.
            drop(guard);
            sink.items(items);
        });
    }
}

/// The row shown while no accounts file exists: names the one command that fixes it, Enter
/// copies it.
pub fn setup_row() -> Item {
    Item {
        subtitle: Some(
            "Enter copies it; it finds your Claude sign-in and writes the config".into(),
        ),
        icon: Some("terminal".into()),
        copy: Some(SETUP_COMMAND.into()),
        ephemeral: true,
        ..Item::new(
            item_id("usage", "setup"),
            format!("Claude usage is off: run `{SETUP_COMMAND}`"),
        )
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
    fn usage_meter_tones_and_clamps() {
        assert_eq!(usage_meter(50.0, None).tone, None);
        assert_eq!(usage_meter(75.0, None).tone, Some(Tone::Warn));
        assert_eq!(usage_meter(95.0, Some(120.0)).tone, Some(Tone::Bad));
        assert_eq!(usage_meter(250.0, Some(120.0)).clamped(), (1.0, Some(1.0)));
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
                "Weekly (all models)   64%  pace 86%",
                "Session (5h)          12%  pace 80%",
                "Something new          3%",
            ]
        );
        let m = r[0].meter.as_ref().unwrap();
        assert!((m.value - 0.644).abs() < 1e-9 && (m.mark.unwrap() - 0.857).abs() < 0.01);
        assert_eq!(m.tone, None);
        assert_eq!(r[2].meter.as_ref().unwrap().mark, None);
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
    fn backoff_is_five_minutes_doubling_to_an_hour_and_honours_retry_after() {
        let m = 60_000;
        assert_eq!(backoff_ms(None, 1), 5 * m);
        assert_eq!(backoff_ms(Some(30), 1), 5 * m);
        assert_eq!(backoff_ms(Some(600), 1), 10 * m);
        assert_eq!(backoff_ms(None, 2), 10 * m);
        assert_eq!(backoff_ms(None, 3), 20 * m);
        assert_eq!(backoff_ms(None, 9), 60 * m);
        assert_eq!(backoff_ms(Some(7200), 1), 120 * m);
    }

    #[test]
    fn http_errors_carry_the_status_and_the_body_message() {
        let b = r#"{"error":{"type":"rate_limit_error","message":"slow down"}}"#;
        assert_eq!(
            http_error(429, b),
            "Claude answered 429 (rate_limit_error: slow down)"
        );
        assert_eq!(http_error(500, "not json"), "Claude answered 500");
        assert!(http_error(401, "{}").ends_with("sign in again"));
        let long = json!({"error": {"message": "x".repeat(300)}}).to_string();
        assert!(http_error(400, &long).chars().count() < 160);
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
                xdg.join("magic/claude.toml"),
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
