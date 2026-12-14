//! Port of REF formats `timezones` (`*.timezones.json`): the file, the curated zone list, ISO
//! week, year progress and the time in an IANA zone (jiff instead of `Intl`).

use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TimezoneEntry {
    #[serde(default)]
    pub id: String,
    /// IANA name, e.g. `Europe/Paris`.
    #[serde(default)]
    pub name: String,
    /// Offset when the entry was added, `+HH:MM`.
    #[serde(default)]
    pub offset: String,
    #[serde(default)]
    pub cities: Vec<String>,
    #[serde(default, rename = "createdAt")]
    pub created_at: i64,
    #[serde(default, rename = "updatedAt")]
    pub updated_at: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TimezoneData {
    #[serde(default)]
    pub timezones: Vec<TimezoneEntry>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn data_from(v: &Value, strict: bool) -> Result<TimezoneData, String> {
    let Some(obj) = v.as_object() else {
        return Ok(TimezoneData::default());
    };
    let Some(list) = obj.get("timezones").and_then(Value::as_array) else {
        if strict && obj.contains_key("timezones") {
            return Err("\"timezones\" is not a list".into());
        }
        return Ok(TimezoneData {
            timezones: Vec::new(),
            extra: if strict { obj.clone() } else { Map::new() },
        });
    };
    let mut timezones = Vec::new();
    for e in list {
        match serde_json::from_value::<TimezoneEntry>(e.clone()) {
            Ok(t) => timezones.push(t),
            Err(_) if strict => return Err("a timezone entry cannot be read".into()),
            Err(_) => {}
        }
    }
    let extra = obj
        .iter()
        .filter(|(k, _)| k.as_str() != "timezones")
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    Ok(TimezoneData { timezones, extra })
}

/// Empty, broken or mistyped input is an empty list; an unreadable entry is skipped.
pub fn parse_timezones(json: &str) -> TimezoneData {
    if json.trim().is_empty() {
        return TimezoneData::default();
    }
    let Ok(v) = serde_json::from_str::<Value>(json) else {
        return TimezoneData::default();
    };
    data_from(&v, false).unwrap_or_default()
}

/// The write-path parse: invalid JSON or an unreadable entry is an error (the file must not be
/// replaced); other valid JSON that is no zone file reads as empty, as before.
pub fn parse_timezones_strict(json: &str) -> Result<TimezoneData, String> {
    if json.trim().is_empty() {
        return Ok(TimezoneData::default());
    }
    let v = serde_json::from_str::<Value>(json)
        .map_err(|_| "the timezones file is not valid JSON".to_string())?;
    data_from(&v, true)
}

/// `JSON.stringify(data, null, 2)`: no trailing newline.
pub fn serialize_timezones(data: &TimezoneData) -> String {
    serde_json::to_string_pretty(data).unwrap_or_default()
}

pub struct AvailableTimezone {
    pub name: &'static str,
    pub offset: &'static str,
    pub cities: &'static [&'static str],
}

macro_rules! tz {
    ($n:expr, $o:expr, [$($c:expr),*]) => {
        AvailableTimezone { name: $n, offset: $o, cities: &[$($c),*] }
    };
}

/// A curated list of popular timezones (the console's "Add Timezone" list).
pub const AVAILABLE_TIMEZONES: &[AvailableTimezone] = &[
    tz!("UTC", "+00:00", ["UTC"]),
    tz!(
        "Europe/London",
        "+00:00",
        ["London", "Edinburgh", "Dublin", "Lisbon"]
    ),
    tz!(
        "Europe/Paris",
        "+01:00",
        [
            "Paris",
            "Berlin",
            "Rome",
            "Madrid",
            "Amsterdam",
            "Brussels",
            "Vienna"
        ]
    ),
    tz!(
        "Europe/Athens",
        "+02:00",
        ["Athens", "Bucharest", "Istanbul", "Cairo", "Jerusalem"]
    ),
    tz!("Europe/Moscow", "+03:00", ["Moscow", "St. Petersburg"]),
    tz!("Asia/Dubai", "+04:00", ["Dubai", "Abu Dhabi"]),
    tz!("Asia/Karachi", "+05:00", ["Karachi", "Islamabad"]),
    tz!(
        "Asia/Kolkata",
        "+05:30",
        ["Mumbai", "Delhi", "Bangalore", "Kolkata"]
    ),
    tz!("Asia/Dhaka", "+06:00", ["Dhaka"]),
    tz!("Asia/Bangkok", "+07:00", ["Bangkok", "Hanoi", "Jakarta"]),
    tz!(
        "Asia/Singapore",
        "+08:00",
        [
            "Singapore",
            "Kuala Lumpur",
            "Hong Kong",
            "Beijing",
            "Shanghai",
            "Taipei",
            "Perth"
        ]
    ),
    tz!("Asia/Tokyo", "+09:00", ["Tokyo", "Seoul", "Osaka"]),
    tz!(
        "Australia/Sydney",
        "+11:00",
        ["Sydney", "Melbourne", "Canberra"]
    ),
    tz!("Pacific/Auckland", "+13:00", ["Auckland", "Wellington"]),
    tz!("Atlantic/Azores", "-01:00", ["Azores"]),
    tz!(
        "America/Sao_Paulo",
        "-03:00",
        ["São Paulo", "Rio de Janeiro", "Brasilia", "Buenos Aires"]
    ),
    tz!(
        "America/New_York",
        "-05:00",
        [
            "New York",
            "Washington DC",
            "Boston",
            "Miami",
            "Toronto",
            "Montreal"
        ]
    ),
    tz!(
        "America/Chicago",
        "-06:00",
        ["Chicago", "Houston", "Dallas", "Mexico City"]
    ),
    tz!(
        "America/Denver",
        "-07:00",
        ["Denver", "Salt Lake City", "Calgary"]
    ),
    tz!(
        "America/Los_Angeles",
        "-08:00",
        [
            "Los Angeles",
            "San Francisco",
            "Seattle",
            "Vancouver",
            "Las Vegas"
        ]
    ),
    tz!("America/Anchorage", "-09:00", ["Anchorage"]),
    tz!("Pacific/Honolulu", "-10:00", ["Honolulu"]),
];

/// The curated entry of `name` (case-insensitive), if any.
pub fn available(name: &str) -> Option<&'static AvailableTimezone> {
    AVAILABLE_TIMEZONES
        .iter()
        .find(|t| t.name.eq_ignore_ascii_case(name))
}

/// `+HH:MM` / `-HH:MM` for an offset in seconds.
pub fn format_offset(seconds: i32) -> String {
    let sign = if seconds < 0 { '-' } else { '+' };
    let a = seconds.unsigned_abs();
    format!("{sign}{:02}:{:02}", a / 3600, (a % 3600) / 60)
}

/// The zone `name`, or `None` when jiff does not know it.
pub fn zone(name: &str) -> Option<TimeZone> {
    TimeZone::get(name).ok()
}

/// What the widget shows for one zone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZoneTime {
    /// `HH:MM`, 24 hours.
    pub time: String,
    /// `Wednesday, Sep 23`.
    pub date: String,
    /// Current offset, `+HH:MM`.
    pub offset: String,
    pub week: i8,
}

/// The time in an IANA zone at `now`; `None` for an unknown zone.
pub fn current_time_in_zone(iana: &str, now: Timestamp) -> Option<ZoneTime> {
    let z = now.to_zoned(zone(iana)?);
    Some(ZoneTime {
        time: z.strftime("%H:%M").to_string(),
        date: z.strftime("%A, %b %-d").to_string(),
        offset: format_offset(z.offset().seconds()),
        week: iso_week_number(z.date()),
    })
}

/// ISO 8601 week number.
pub fn iso_week_number(d: jiff::civil::Date) -> i8 {
    d.iso_week_date().week()
}

#[derive(Clone, Debug, PartialEq)]
pub struct YearProgress {
    pub percentage: f64,
    pub day_of_year: i64,
    pub days_remaining: i64,
    pub days_in_year: i64,
}

/// How far the year of `now` (in its own zone) has progressed.
pub fn year_progress(now: &jiff::Zoned) -> YearProgress {
    let start = now
        .with()
        .month(1)
        .day(1)
        .hour(0)
        .minute(0)
        .second(0)
        .subsec_nanosecond(0)
        .build()
        .ok();
    let Some(start) = start else {
        return YearProgress {
            percentage: 0.0,
            day_of_year: 0,
            days_remaining: 0,
            days_in_year: 0,
        };
    };
    let end = start
        .checked_add(jiff::Span::new().years(1))
        .unwrap_or(start.clone());
    let total = end.timestamp().as_millisecond() - start.timestamp().as_millisecond();
    let elapsed = now.timestamp().as_millisecond() - start.timestamp().as_millisecond();
    let day = 86_400_000i64;
    let day_of_year = elapsed / day;
    let days_in_year = total / day;
    YearProgress {
        percentage: (elapsed as f64 / total as f64 * 100.0).clamp(0.0, 100.0),
        day_of_year,
        days_remaining: days_in_year - day_of_year,
        days_in_year,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_empty_and_broken_input_as_empty() {
        assert_eq!(parse_timezones(""), TimezoneData::default());
        assert_eq!(parse_timezones("{nope"), TimezoneData::default());
        assert_eq!(
            parse_timezones("{\"timezones\":3}"),
            TimezoneData::default()
        );
        assert_eq!(parse_timezones("[]"), TimezoneData::default());
    }

    #[test]
    fn round_trips_with_ref_layout() {
        let src = r#"{
  "timezones": [
    {
      "id": "1",
      "name": "Europe/Paris",
      "offset": "+01:00",
      "cities": [
        "Paris"
      ],
      "createdAt": 5,
      "updatedAt": 6
    }
  ]
}"#;
        let d = parse_timezones(src);
        assert_eq!(d.timezones[0].name, "Europe/Paris");
        assert_eq!(serialize_timezones(&d), src);
        assert_eq!(
            serialize_timezones(&TimezoneData::default()),
            "{\n  \"timezones\": []\n}"
        );
    }

    #[test]
    fn keeps_unknown_keys() {
        let d = parse_timezones(r#"{"timezones":[{"id":"x","color":"red"}],"v":1}"#);
        let out: Value = serde_json::from_str(&serialize_timezones(&d)).unwrap();
        assert_eq!(out["v"], 1);
        assert_eq!(out["timezones"][0]["color"], "red");
    }

    #[test]
    fn offsets() {
        assert_eq!(format_offset(0), "+00:00");
        assert_eq!(format_offset(19_800), "+05:30");
        assert_eq!(format_offset(-18_000), "-05:00");
        assert_eq!(format_offset(-34_200), "-09:30");
    }

    #[test]
    fn time_in_a_zone() {
        let now: Timestamp = "2026-09-23T10:30:00Z".parse().unwrap();
        let t = current_time_in_zone("Asia/Kolkata", now).unwrap();
        assert_eq!(t.time, "16:00");
        assert_eq!(t.date, "Wednesday, Sep 23");
        assert_eq!(t.offset, "+05:30");
        assert_eq!(t.week, 39);
        let ny = current_time_in_zone("America/New_York", now).unwrap();
        assert_eq!(ny.time, "06:30");
        assert_eq!(ny.offset, "-04:00");
        assert!(current_time_in_zone("Nowhere/Land", now).is_none());
    }

    #[test]
    fn iso_weeks() {
        let d = |s: &str| s.parse::<jiff::civil::Date>().unwrap();
        assert_eq!(iso_week_number(d("2026-01-01")), 1);
        assert_eq!(iso_week_number(d("2021-01-03")), 53);
        assert_eq!(iso_week_number(d("2024-12-30")), 1);
    }

    #[test]
    fn curated_list() {
        assert_eq!(available("europe/paris").unwrap().cities[0], "Paris");
        assert!(available("Mars/Base").is_none());
        assert_eq!(AVAILABLE_TIMEZONES.len(), 22);
    }

    #[test]
    fn year_progress_of_a_leap_year() {
        let now: jiff::Zoned = "2024-01-02T12:00:00+00:00[UTC]".parse().unwrap();
        let p = year_progress(&now);
        assert_eq!(p.days_in_year, 366);
        assert_eq!(p.day_of_year, 1);
        assert_eq!(p.days_remaining, 365);
        assert!(p.percentage > 0.0 && p.percentage < 1.0);
    }
}
