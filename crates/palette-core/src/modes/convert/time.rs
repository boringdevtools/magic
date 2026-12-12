//! Convert: timestamps (10 digits = seconds, 13 = milliseconds) and ISO dates.

use jiff::{
    Timestamp,
    civil::DateTime,
    tz::{Offset, TimeZone},
};

use super::{Cur, item};
use crate::proto::Item;

struct Iso {
    y: i16,
    mo: i8,
    d: i8,
    time: Option<(i8, i8, i8, i64)>,
    /// `Some(None)` = `Z`, `Some(Some(s))` = offset seconds.
    zone: Option<Option<i32>>,
}

fn two(c: &mut Cur) -> Option<i8> {
    let a = c.peek().filter(char::is_ascii_digit)?;
    c.i += 1;
    let b = c.peek().filter(char::is_ascii_digit)?;
    c.i += 1;
    Some((a as u8 - b'0') as i8 * 10 + (b as u8 - b'0') as i8)
}

/// REF `ISO_DATE`: `YYYY-MM-DD[(T| )hh:mm[:ss[.f+]][Z|±hh[:]mm]]`, syntax only.
fn parse_iso(text: &str) -> Option<Iso> {
    let mut c = Cur::new(text);
    let y = c.digits();
    if y.len() != 4 {
        return None;
    }
    let y: i16 = y.parse().ok()?;
    if !c.eat('-') {
        return None;
    }
    let mo = two(&mut c)?;
    if !c.eat('-') {
        return None;
    }
    let d = two(&mut c)?;
    if c.end() {
        return Some(Iso {
            y,
            mo,
            d,
            time: None,
            zone: None,
        });
    }
    if !(c.eat(' ') || c.eat('T') || c.eat('t')) {
        return None;
    }
    let h = two(&mut c)?;
    if !c.eat(':') {
        return None;
    }
    let mi = two(&mut c)?;
    let (mut s, mut ms) = (0, 0);
    if c.eat(':') {
        s = two(&mut c)?;
        if c.eat('.') {
            let f = c.digits();
            if f.is_empty() {
                return None;
            }
            let three: String = format!("{f}00").chars().take(3).collect();
            ms = three.parse().ok()?;
        }
    }
    let zone = if c.eat('Z') || c.eat('z') {
        Some(None)
    } else if let Some(sign) = c.peek().filter(|x| *x == '+' || *x == '-') {
        c.i += 1;
        let oh = two(&mut c)?;
        c.eat(':');
        let om = two(&mut c)?;
        let secs = (oh as i32 * 60 + om as i32) * 60;
        Some(Some(if sign == '-' { -secs } else { secs }))
    } else {
        None
    };
    c.end().then_some(Iso {
        y,
        mo,
        d,
        time: Some((h, mi, s, ms)),
        zone,
    })
}

pub(super) fn is_iso_date(text: &str) -> bool {
    parse_iso(text).is_some()
}

/// Milliseconds since 1970, like `Date.parse` (date only = UTC, time without zone = local).
fn parse_ms(text: &str) -> Option<i64> {
    let iso = parse_iso(text)?;
    let (h, mi, s, frac) = iso.time.unwrap_or((0, 0, 0, 0));
    let dt = DateTime::new(iso.y, iso.mo, iso.d, h, mi, s, 0).ok()?;
    let tz = match (iso.time, iso.zone) {
        (None, _) | (_, Some(None)) => TimeZone::UTC,
        (_, Some(Some(secs))) => TimeZone::fixed(Offset::from_seconds(secs).ok()?),
        (Some(_), None) => TimeZone::system(),
    };
    let ts = tz.to_timestamp(dt).ok()?;
    Some(ts.as_second() * 1000 + frac)
}

pub(super) fn time_items(text: &str) -> Vec<Item> {
    let digits = text.chars().all(|c| c.is_ascii_digit());
    if digits && (text.len() == 10 || text.len() == 13) {
        let n: i64 = text.parse().unwrap_or(0);
        let ms = if text.len() == 10 { n * 1000 } else { n };
        let Ok(ts) = Timestamp::from_millisecond(ms) else {
            return Vec::new();
        };
        return vec![
            item(
                "time:iso",
                ts.strftime("%Y-%m-%dT%H:%M:%S.%3fZ").to_string(),
                "ISO 8601, UTC".into(),
            ),
            item(
                "time:local",
                ts.to_zoned(TimeZone::system())
                    .strftime("%Y-%m-%d %H:%M:%S")
                    .to_string(),
                "Local time".into(),
            ),
        ];
    }
    if let Some(ms) = parse_ms(text) {
        return vec![
            item(
                "time:s",
                ms.div_euclid(1000).to_string(),
                "Unix time, seconds".into(),
            ),
            item("time:ms", ms.to_string(), "Unix time, milliseconds".into()),
        ];
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use crate::modes::convert::tests::values;

    #[test]
    fn ten_digits_seconds_thirteen_milliseconds() {
        assert_eq!(values("1790208000", false)[0], "2026-09-24T00:00:00.000Z");
        assert_eq!(
            values("1790208000000", false)[0],
            "2026-09-24T00:00:00.000Z"
        );
        assert_eq!(
            values("1790208000123", false)[0],
            "2026-09-24T00:00:00.123Z"
        );
        assert_eq!(values("1790208000", false).len(), 2);
        assert!(values("17902080001", false).is_empty());
    }

    #[test]
    fn iso_date_into_unix_time() {
        assert_eq!(
            values("2026-09-24T00:00:00Z", false),
            ["1790208000", "1790208000000"]
        );
        assert_eq!(values("2026-09-24", false), ["1790208000", "1790208000000"]);
        assert_eq!(
            values("2026-09-24T02:00:00.5+02:00", false),
            ["1790208000", "1790208000500"]
        );
        assert_eq!(values("2026-09-24 02:00+0200", false)[0], "1790208000");
        assert!(values("2026-13-24", false).is_empty());
        assert!(values("2026-02-30", false).is_empty());
    }

    #[test]
    fn local_time_without_zone_is_reported() {
        assert_eq!(values("2026-09-24T00:00:00", false).len(), 2);
    }
}
