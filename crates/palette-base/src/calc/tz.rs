//! Time zones (plan palette-7 F4): `time in tokyo`, `3pm london in new york`, `14:30 utc to pst`.
//! jiff IANA names plus a small city alias table.

use jiff::{Timestamp, Zoned, civil, tz::TimeZone};
use palette_core::proto::Item;

use super::item;

/// City or short name → IANA zone.
const ALIASES: &[(&str, &str)] = &[
    ("london", "Europe/London"),
    ("paris", "Europe/Paris"),
    ("berlin", "Europe/Berlin"),
    ("madrid", "Europe/Madrid"),
    ("rome", "Europe/Rome"),
    ("amsterdam", "Europe/Amsterdam"),
    ("zurich", "Europe/Zurich"),
    ("vienna", "Europe/Vienna"),
    ("stockholm", "Europe/Stockholm"),
    ("moscow", "Europe/Moscow"),
    ("istanbul", "Europe/Istanbul"),
    ("dubai", "Asia/Dubai"),
    ("mumbai", "Asia/Kolkata"),
    ("delhi", "Asia/Kolkata"),
    ("bangkok", "Asia/Bangkok"),
    ("singapore", "Asia/Singapore"),
    ("hong kong", "Asia/Hong_Kong"),
    ("shanghai", "Asia/Shanghai"),
    ("beijing", "Asia/Shanghai"),
    ("tokyo", "Asia/Tokyo"),
    ("seoul", "Asia/Seoul"),
    ("sydney", "Australia/Sydney"),
    ("melbourne", "Australia/Melbourne"),
    ("auckland", "Pacific/Auckland"),
    ("new york", "America/New_York"),
    ("nyc", "America/New_York"),
    ("boston", "America/New_York"),
    ("chicago", "America/Chicago"),
    ("denver", "America/Denver"),
    ("los angeles", "America/Los_Angeles"),
    ("la", "America/Los_Angeles"),
    ("san francisco", "America/Los_Angeles"),
    ("sf", "America/Los_Angeles"),
    ("toronto", "America/Toronto"),
    ("vancouver", "America/Vancouver"),
    ("mexico city", "America/Mexico_City"),
    ("sao paulo", "America/Sao_Paulo"),
    ("buenos aires", "America/Argentina/Buenos_Aires"),
    ("cairo", "Africa/Cairo"),
    ("lagos", "Africa/Lagos"),
    ("johannesburg", "Africa/Johannesburg"),
    ("nairobi", "Africa/Nairobi"),
    ("utc", "UTC"),
    ("gmt", "UTC"),
];

pub fn resolve_zone(name: &str) -> Option<(String, TimeZone)> {
    let n = name.trim().to_lowercase();
    if n.is_empty() {
        return None;
    }
    let iana = ALIASES
        .iter()
        .find(|(a, _)| *a == n)
        .map(|(_, z)| z.to_string())
        .or_else(|| {
            // `asia/tokyo`, `america/new york`: capitalise each part.
            let cased: Vec<String> = n
                .split('/')
                .map(|p| {
                    p.split([' ', '_'])
                        .map(|w| {
                            let mut c = w.chars();
                            c.next().map_or(String::new(), |f| {
                                f.to_uppercase().collect::<String>() + c.as_str()
                            })
                        })
                        .collect::<Vec<_>>()
                        .join("_")
                })
                .collect();
            Some(cased.join("/"))
        })?;
    if !iana.contains('/') && iana != "UTC" {
        return None; // bare words are not zone names (keeps `time in` honest)
    }
    TimeZone::get(&iana).ok().map(|tz| (iana, tz))
}

/// `3pm`, `3:30 pm`, `15:30`; the text left over after the clock.
fn clock(s: &str) -> Option<(i8, i8, &str)> {
    let s = s.trim_start();
    let end = s
        .find(|c: char| !(c.is_ascii_digit() || c == ':'))
        .unwrap_or(s.len());
    let (num, mut rest) = s.split_at(end);
    let (h, m) = match num.split_once(':') {
        Some((h, m)) => (h.parse::<i8>().ok()?, m.parse::<i8>().ok()?),
        None => (num.parse::<i8>().ok()?, 0),
    };
    let r = rest.trim_start();
    let pm = if let Some(x) = r.strip_prefix("pm") {
        rest = x;
        Some(true)
    } else if let Some(x) = r.strip_prefix("am") {
        rest = x;
        Some(false)
    } else {
        None
    };
    let h = match pm {
        Some(true) if h < 12 => h + 12,
        Some(false) if h == 12 => 0,
        _ => h,
    };
    ((0..24).contains(&h) && (0..60).contains(&m)).then_some((h, m, rest))
}

fn show(z: &Zoned, zone: &str) -> (String, String) {
    (
        z.strftime("%H:%M %a %-d %b").to_string(),
        format!("{zone} ({})", z.strftime("%Z")),
    )
}

/// `(value, subtitle)` for a time-zone question at `now`.
pub fn convert_tz(text: &str, now: Timestamp) -> Option<(String, String)> {
    let t = text.trim().to_lowercase();
    for p in ["time in ", "now in ", "time "] {
        if let Some(zone) = t.strip_prefix(p) {
            let (name, tz) = resolve_zone(zone)?;
            return Some(show(&now.to_zoned(tz), &name));
        }
    }
    // `<clock> <from> (in|to) <to>`
    let (h, m, rest) = clock(&t)?;
    let (from, to) = rest
        .split_once(" in ")
        .or_else(|| rest.split_once(" to "))?;
    let (fname, ftz) = resolve_zone(from)?;
    let (tname, ttz) = resolve_zone(to)?;
    let date = now.to_zoned(ftz.clone()).date();
    let at = civil::DateTime::from_parts(date, civil::time(h, m, 0, 0))
        .to_zoned(ftz)
        .ok()?;
    let _ = fname;
    Some(show(&at.with_time_zone(ttz), &tname))
}

pub fn tz_items(text: &str) -> Vec<Item> {
    match convert_tz(text, Timestamp::now()) {
        Some((v, sub)) => vec![item("tz", v, sub)],
        None => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    #[test]
    fn tz_city_aliases() {
        let now = at("2026-01-15T12:00:00Z");
        let r = convert_tz("time in tokyo", now).unwrap();
        assert_eq!(r.0, "21:00 Thu 15 Jan");
        assert_eq!(r.1, "Asia/Tokyo (JST)");
        let r = convert_tz("3pm london to new york", now).unwrap();
        assert_eq!(r.0, "10:00 Thu 15 Jan");
        assert_eq!(r.1, "America/New_York (EST)");
        let r = convert_tz("14:30 utc in asia/kolkata", now).unwrap();
        assert!(r.0.starts_with("20:00"), "{r:?}");
        for (a, _) in ALIASES {
            assert!(resolve_zone(a).is_some(), "{a}");
        }
        assert!(convert_tz("time in nowhere", now).is_none());
        assert!(convert_tz("time in", now).is_none());
        assert!(convert_tz("hello world", now).is_none());
    }
}
