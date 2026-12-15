//! Trash retention (S3/T13). Pure: `date_days`, `expired`, `parse_dirs`, `parse_size`.
//! Trash dirs are named `yyyy-mm-dd` (UTC), local and on every remote.

/// Days since 1970-01-01 of `yyyy-mm-dd`; `None` for anything else.
pub fn date_days(name: &str) -> Option<i64> {
    let b = name.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<i64> {
        let t = &name[r];
        if t.bytes().all(|c| c.is_ascii_digit()) {
            t.parse().ok()
        } else {
            None
        }
    };
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    // days_from_civil
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// Names older than `days` days before `today`; only valid dates, never today or newer.
pub fn expired(dirs: &[String], today: &str, days: u32) -> Vec<String> {
    let Some(t) = date_days(today) else {
        return vec![];
    };
    let mut v: Vec<String> = dirs
        .iter()
        .filter(|d| date_days(d).is_some_and(|x| x < t && t - x > i64::from(days)))
        .cloned()
        .collect();
    v.sort();
    v
}

/// Dir names from `rclone lsf --dirs-only` output (`2026-12-01/`), valid dates only.
pub fn parse_dirs(lsf: &str) -> Vec<String> {
    lsf.lines()
        .map(|l| l.trim().trim_end_matches('/'))
        .filter(|l| date_days(l).is_some())
        .map(String::from)
        .collect()
}

/// Bytes from `rclone size --json` (`{"count":2,"bytes":10}`).
pub fn parse_size(json: &str) -> Option<u64> {
    serde_json::from_str::<serde_json::Value>(json)
        .ok()?
        .get("bytes")?
        .as_u64()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn days() {
        assert_eq!(date_days("1970-01-01"), Some(0));
        assert_eq!(date_days("2000-03-01"), Some(11017));
        assert_eq!(date_days("2026-12-12"), Some(20799));
        for bad in ["", "2026-13-01", "2026-1-01", "x026-01-01", "2026-12-12x"] {
            assert_eq!(date_days(bad), None, "{bad}");
        }
    }

    #[test]
    fn roundtrip_with_date_from_epoch() {
        for secs in [0u64, 86_400 * 59, 951_782_400, 4_102_444_800] {
            let d = crate::cmd::drive::plan::date_from_epoch(secs);
            assert_eq!(date_days(&d), Some((secs / 86_400) as i64), "{d}");
        }
    }

    #[test]
    fn expired_table() {
        let dirs = v(&[
            "2026-11-11",
            "2026-11-12",
            "2026-11-13",
            "2026-12-12",
            "2027-01-01",
            "tmp",
            "2026-02-30x",
        ]);
        // today 2026-12-12, 30 days: older than 30 days = up to 2026-11-11
        assert_eq!(expired(&dirs, "2026-12-12", 30), ["2026-11-11"]);
        assert_eq!(
            expired(&dirs, "2026-12-12", 0),
            ["2026-11-11", "2026-11-12", "2026-11-13"]
        );
        assert!(expired(&dirs, "bad", 30).is_empty());
    }

    #[test]
    fn parsing() {
        assert_eq!(
            parse_dirs("2026-12-01/\njunk/\n2026-12-02/\n"),
            ["2026-12-01", "2026-12-02"]
        );
        assert_eq!(parse_size(r#"{"count":2,"bytes":10}"#), Some(10));
        assert_eq!(parse_size("nope"), None);
    }
}
