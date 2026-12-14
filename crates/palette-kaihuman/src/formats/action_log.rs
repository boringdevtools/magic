//! `.actionlog.md`: frontmatter, then `- YYYY-MM-DD HH:mm:ss description #tags` lines.
//!
//! Port of REF `formats/action-log.ts` (parse, serialize, append: all reached through
//! `addActionLogEntry`). Timestamps are local time, as the widget writes them.

use jiff::Timestamp;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionLogEntry {
    /// `YYYY-MM-DD HH:mm:ss`, local time.
    pub timestamp: String,
    pub description: String,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActionLogFile {
    /// Insertion-ordered `key: value` pairs (a repeated key keeps its first position).
    pub frontmatter: Vec<(String, String)>,
    pub entries: Vec<ActionLogEntry>,
}

fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// `#([\w-]+)` matches in `text`, in order.
pub(crate) fn hash_tags(text: &str) -> Vec<String> {
    let mut tags = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find('#') {
        let after = &rest[at + 1..];
        let end = after
            .find(|c: char| !(is_word(c) || c == '-'))
            .unwrap_or(after.len());
        if end > 0 {
            tags.push(after[..end].to_string());
        }
        rest = &after[end..];
    }
    tags
}

/// `^(\d{4}-\d{2}-\d{2}\s\d{2}:\d{2}:\d{2})\s+(.+)`: the timestamp and the rest.
fn split_timestamp(text: &str) -> Option<(&str, &str)> {
    const SHAPE: &[u8] = b"dddd-dd-dd dd:dd:dd";
    let bytes = text.as_bytes();
    if bytes.len() < SHAPE.len() || !text.is_char_boundary(SHAPE.len()) {
        return None;
    }
    let ok = SHAPE.iter().zip(bytes).all(|(shape, b)| match shape {
        b'd' => b.is_ascii_digit(),
        b' ' => b.is_ascii_whitespace(),
        other => other == b,
    });
    if !ok {
        return None;
    }
    let (stamp, rest) = text.split_at(SHAPE.len());
    let trimmed = rest.trim_start();
    if trimmed.len() == rest.len() || trimmed.is_empty() {
        return None;
    }
    Some((stamp, trimmed))
}

/// Parses `.actionlog.md` content; frontmatter between `---` lines, then list items.
pub fn parse_action_log(content: &str) -> ActionLogFile {
    let mut file = ActionLogFile::default();
    if content.is_empty() {
        return file;
    }
    let mut in_frontmatter = false;
    let mut fm_count = 0;
    for raw in content.split('\n') {
        let line = js_trim(raw);
        if line == "---" {
            fm_count += 1;
            in_frontmatter = fm_count == 1;
            continue;
        }
        if in_frontmatter {
            if let Some((key, value)) = line.split_once(':') {
                let key = js_trim(key);
                if !key.is_empty() {
                    let value = js_trim(value).to_string();
                    match file.frontmatter.iter_mut().find(|(k, _)| k == key) {
                        Some(pair) => pair.1 = value,
                        None => file.frontmatter.push((key.to_string(), value)),
                    }
                }
            }
            continue;
        }
        // `^\s*([-*])\s+(.+)` on the trimmed line.
        let Some(after_bullet) = line.strip_prefix(['-', '*']) else {
            continue;
        };
        let text = js_trim(after_bullet);
        if text.len() == after_bullet.len() || text.is_empty() {
            continue;
        }
        if let Some((stamp, rest)) = split_timestamp(text) {
            file.entries.push(ActionLogEntry {
                timestamp: stamp.to_string(),
                description: rest.to_string(),
                tags: hash_tags(rest),
            });
        }
    }
    file
}

/// No trailing newline, as the widget writes it.
pub fn serialize_action_log(data: &ActionLogFile) -> String {
    let mut lines = vec!["---".to_string()];
    lines.extend(data.frontmatter.iter().map(|(k, v)| format!("{k}: {v}")));
    lines.extend(["---", "", "# Action Log", ""].map(String::from));
    lines.extend(
        data.entries
            .iter()
            .map(|e| format!("- {} {}", e.timestamp, e.description)),
    );
    lines.join("\n")
}

/// `YYYY-MM-DD HH:mm:ss` of a zoned time.
fn stamp_of(z: &jiff::Zoned) -> String {
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        z.year(),
        z.month(),
        z.day(),
        z.hour(),
        z.minute(),
        z.second()
    )
}

/// `YYYY-MM-DD HH:mm:ss` in the system time zone for `now_ms` (Unix ms).
fn local_timestamp(now_ms: i64) -> String {
    let ts = Timestamp::from_millisecond(now_ms).unwrap_or(Timestamp::UNIX_EPOCH);
    stamp_of(&ts.to_zoned(super::dates::zone()))
}

/// Appends an entry stamped with local `now_ms`; `tags` not already typed into the description
/// (`#tag` substring) are appended to it.
pub fn append_action(
    data: &ActionLogFile,
    description: &str,
    tags: &[String],
    now_ms: i64,
) -> ActionLogFile {
    append_with_stamp(data, description, tags, local_timestamp(now_ms))
}

/// [`append_action`] stamped with the wall clock of `now` in its own zone (kh: `KH_NOW`).
pub fn append_action_zoned(
    data: &ActionLogFile,
    description: &str,
    tags: &[String],
    now: &jiff::Zoned,
) -> ActionLogFile {
    append_with_stamp(data, description, tags, stamp_of(now))
}

fn append_with_stamp(
    data: &ActionLogFile,
    description: &str,
    tags: &[String],
    timestamp: String,
) -> ActionLogFile {
    let mut all_tags: Vec<String> = Vec::new();
    for tag in tags.iter().cloned().chain(hash_tags(description)) {
        if !all_tags.contains(&tag) {
            all_tags.push(tag);
        }
    }
    let to_append: Vec<String> = tags
        .iter()
        .filter(|t| !description.contains(&format!("#{t}")))
        .map(|t| format!("#{t}"))
        .collect();
    let full = if to_append.is_empty() {
        description.to_string()
    } else {
        format!("{description} {}", to_append.join(" "))
    };
    let mut next = data.clone();
    next.entries.push(ActionLogEntry {
        timestamp,
        description: full,
        tags: all_tags,
    });
    next
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::tz::TimeZone;

    /// Unix ms of a local date-time in the system zone, like `new Date(y, m - 1, d, h, mi, s)`.
    fn local_ms(y: i16, mo: i8, d: i8, h: i8, mi: i8, s: i8) -> i64 {
        jiff::civil::date(y, mo, d)
            .at(h, mi, s, 0)
            .to_zoned(TimeZone::system())
            .unwrap()
            .timestamp()
            .as_millisecond()
    }

    #[test]
    fn parses_frontmatter_and_entries() {
        let file = parse_action_log(
            "---\nowner: me\nurl: a:b\n---\n\n# Action Log\n\n- 2025-03-19 19:20:03 Flexible #a #b-c\n* 2025-03-20 08:00:00   Second\n- no stamp\n- 2025-03-20 08:00:00\n",
        );
        assert_eq!(
            file.frontmatter,
            vec![("owner".into(), "me".into()), ("url".into(), "a:b".into())]
        );
        assert_eq!(file.entries.len(), 2);
        assert_eq!(file.entries[0].timestamp, "2025-03-19 19:20:03");
        assert_eq!(file.entries[0].description, "Flexible #a #b-c");
        assert_eq!(file.entries[0].tags, vec!["a", "b-c"]);
        assert_eq!(file.entries[1].description, "Second");
        assert_eq!(parse_action_log(""), ActionLogFile::default());
    }

    #[test]
    fn serializes_without_trailing_newline() {
        let file = ActionLogFile {
            frontmatter: vec![("k".into(), "v".into())],
            entries: vec![ActionLogEntry {
                timestamp: "2026-01-02 03:04:05".into(),
                description: "Did it #x".into(),
                tags: vec!["x".into()],
            }],
        };
        assert_eq!(
            serialize_action_log(&file),
            "---\nk: v\n---\n\n# Action Log\n\n- 2026-01-02 03:04:05 Did it #x"
        );
    }

    #[test]
    fn append_stamps_local_time_and_adds_missing_tags_only() {
        let now = local_ms(2026, 9, 24, 7, 5, 3);
        let out = append_action(
            &ActionLogFile::default(),
            "Shipped #work it",
            &["release".into(), "work".into()],
            now,
        );
        let e = &out.entries[0];
        assert_eq!(e.timestamp, "2026-09-24 07:05:03");
        assert_eq!(e.description, "Shipped #work it #release");
        assert_eq!(e.tags, vec!["release", "work"]);
    }

    #[test]
    fn zoned_append_uses_the_zone_of_now() {
        let now = jiff::civil::date(2026, 12, 12)
            .at(9, 5, 7, 0)
            .to_zoned(TimeZone::UTC)
            .unwrap();
        let next = append_action_zoned(&ActionLogFile::default(), "Ran #a", &["b".into()], &now);
        assert_eq!(next.entries[0].timestamp, "2026-12-12 09:05:07");
        assert_eq!(next.entries[0].description, "Ran #a #b");
        assert_eq!(next.entries[0].tags, ["b", "a"]);
    }
}
