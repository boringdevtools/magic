//! Pure helpers: numeric ts compare, emit filter, output lines.
use crate::cmd::slack::types::Message;
use std::cmp::Ordering;

/// Parse `secs.micros` into numbers (micros right-padded/truncated to 6 digits).
fn parse_ts(s: &str) -> Option<(u64, u64)> {
    let (secs, frac) = match s.split_once('.') {
        Some((a, b)) => (a, b),
        None => (s, ""),
    };
    if secs.is_empty() || !secs.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut f: String = frac.chars().take(6).collect();
    while f.len() < 6 {
        f.push('0');
    }
    Some((secs.parse().ok()?, f.parse().ok()?))
}

/// Compare Slack ts values as (secs, micros), never as floats; `None` if either is invalid.
pub fn ts_cmp(a: &str, b: &str) -> Option<Ordering> {
    Some(parse_ts(a)?.cmp(&parse_ts(b)?))
}

/// Drop own messages and every subtype except `thread_broadcast` (and `bot_message` with bots).
pub fn should_emit(m: &Message, user_id: &str, include_bots: bool) -> bool {
    if m.user.as_deref() == Some(user_id) {
        return false;
    }
    match m.subtype.as_deref() {
        None | Some("thread_broadcast") => true,
        Some("bot_message") => include_bots,
        Some(_) => false,
    }
}

fn author(m: &Message) -> Option<&str> {
    m.user.as_deref().or(m.bot_id.as_deref())
}

pub fn thread_of<'a>(m: &'a Message, target_thread: Option<&'a str>) -> Option<&'a str> {
    m.thread_ts.as_deref().or(target_thread)
}

pub fn jsonl_line(channel: &str, target_thread: Option<&str>, m: &Message) -> String {
    serde_json::json!({
        "channel": channel,
        "thread_ts": thread_of(m, target_thread),
        "ts": m.ts,
        "user": author(m),
        "text": m.text,
    })
    .to_string()
}

pub fn pretty_line(channel: &str, target_thread: Option<&str>, m: &Message) -> String {
    let th = thread_of(m, target_thread)
        .map(|t| format!(" thread {t}"))
        .unwrap_or_default();
    format!(
        "[{channel}{th} {}] {}: {}",
        m.ts,
        author(m).unwrap_or("?"),
        m.text
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use Ordering::*;

    fn msg(ts: &str) -> Message {
        Message {
            ts: ts.into(),
            user: Some("U2".into()),
            text: "hi".into(),
            ..Default::default()
        }
    }

    #[test]
    fn ts_compare() {
        assert_eq!(ts_cmp("1.000001", "1.000002"), Some(Less));
        assert_eq!(ts_cmp("10.5", "9.999999"), Some(Greater));
        assert_eq!(ts_cmp("1.5", "1.500000"), Some(Equal));
        assert_eq!(ts_cmp("1.1", "1.000100"), Some(Greater));
        assert_eq!(ts_cmp("1700000000.123456", "1700000000.123457"), Some(Less));
        assert_eq!(ts_cmp("2", "1.999999"), Some(Greater));
        assert_eq!(ts_cmp("x", "1.0"), None);
        assert_eq!(ts_cmp("1.0", ""), None);
        assert_eq!(ts_cmp("1.a", "1.0"), None);
    }

    #[test]
    fn filtering() {
        let m = msg("1.1");
        assert!(should_emit(&m, "U1", false));
        assert!(!should_emit(&m, "U2", false));
        let mut s = msg("1.1");
        s.subtype = Some("channel_join".into());
        assert!(!should_emit(&s, "U1", true));
        s.subtype = Some("thread_broadcast".into());
        assert!(should_emit(&s, "U1", false));
        s.subtype = Some("bot_message".into());
        assert!(!should_emit(&s, "U1", false));
        assert!(should_emit(&s, "U1", true));
    }

    #[test]
    fn lines() {
        let m = msg("5.5");
        let v: serde_json::Value = serde_json::from_str(&jsonl_line("C1", None, &m)).unwrap();
        assert_eq!(v["thread_ts"], serde_json::Value::Null);
        assert_eq!(v["user"], "U2");
        assert_eq!(v["channel"], "C1");
        let v: serde_json::Value =
            serde_json::from_str(&jsonl_line("C1", Some("4.0"), &m)).unwrap();
        assert_eq!(v["thread_ts"], "4.0");
        let mut b = msg("5.5");
        b.user = None;
        b.bot_id = Some("B9".into());
        let v: serde_json::Value = serde_json::from_str(&jsonl_line("C1", None, &b)).unwrap();
        assert_eq!(v["user"], "B9");
        b.bot_id = None;
        let v: serde_json::Value = serde_json::from_str(&jsonl_line("C1", None, &b)).unwrap();
        assert_eq!(v["user"], serde_json::Value::Null);
        assert_eq!(
            pretty_line("C1", Some("4.0"), &m),
            "[C1 thread 4.0 5.5] U2: hi"
        );
    }
}
