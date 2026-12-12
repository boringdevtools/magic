//! `.events.csv`: `name;type;start iso date;end iso date`, no quoting.
//!
//! Port of REF `formats/events.ts`: `parseEvents`, `serializeEvents` and `getUpcomingEvents`.

use jiff::civil::Date;
use jiff::Span;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventEntry {
    pub name: String,
    /// `general`, `birthday` or any other lower-case word.
    pub r#type: String,
    /// ISO date `YYYY-MM-DD`.
    pub start_date: String,
    /// ISO date `YYYY-MM-DD`.
    pub end_date: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EventsData {
    pub entries: Vec<EventEntry>,
}

fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

pub fn parse_events(csv: &str) -> EventsData {
    if csv.is_empty() {
        return EventsData::default();
    }
    let text = js_trim(csv);
    let lines: Vec<&str> = text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    // Skip a header, if present (heuristic).
    let start = usize::from(
        lines
            .first()
            .is_some_and(|l| l.to_lowercase().starts_with("name;")),
    );
    let mut entries = Vec::new();
    for line in &lines[start..] {
        let line = js_trim(line);
        if line.is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split(';').collect();
        if parts.len() < 4 {
            continue;
        }
        let (name, kind, start, end) = (parts[0], parts[1], parts[2], parts[3]);
        if name.is_empty() || kind.is_empty() || start.is_empty() {
            continue;
        }
        let end = if end.is_empty() { start } else { end };
        entries.push(EventEntry {
            name: js_trim(name).to_string(),
            r#type: js_trim(kind).to_lowercase(),
            start_date: js_trim(start).to_string(),
            end_date: js_trim(end).to_string(),
        });
    }
    EventsData { entries }
}

pub fn serialize_events(data: &EventsData) -> String {
    let mut csv = String::from("name;type;start iso date;end iso date\n");
    for e in &data.entries {
        csv.push_str(&format!(
            "{};{};{};{}\n",
            e.name, e.r#type, e.start_date, e.end_date
        ));
    }
    csv
}

/// The next time an event is on: the start of a general event not over yet, the next
/// anniversary of a birthday.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpcomingEvent {
    pub entry: EventEntry,
    pub date: Date,
    pub days_until: i64,
    /// `TODAY`, `TOMORROW` or `IN <n> DAYS`.
    pub duration_label: String,
}

/// `year-month-day` as JavaScript's `new Date(y, m - 1, d)` reads it: a day past the end of
/// the month rolls into the next one (29 February of a common year = 1 March).
fn rolled_date(year: i16, month: i8, day: i8) -> Option<Date> {
    if !(1..=12).contains(&month) || day < 1 {
        return None;
    }
    Date::new(year, month, 1)
        .ok()?
        .checked_add(Span::new().days(i64::from(day) - 1))
        .ok()
}

/// `YYYY-M-D` parts; `None` for fewer than three numeric parts.
fn parse_parts(s: &str) -> Option<(i16, i8, i8)> {
    let mut it = s.split('-');
    let y = it.next()?.trim().parse().ok()?;
    let m = it.next()?.trim().parse().ok()?;
    let d = it.next()?.trim().parse().ok()?;
    Some((y, m, d))
}

/// Events from `today` on, the nearest first, at most `limit`.
pub fn get_upcoming_events(data: &EventsData, limit: usize, today: Date) -> Vec<UpcomingEvent> {
    let mut upcoming = Vec::new();
    for entry in &data.entries {
        let Some((y, m, d)) = parse_parts(&entry.start_date) else {
            continue;
        };
        let next = if entry.r#type == "birthday" {
            let Some(this_year) = rolled_date(today.year(), m, d) else {
                continue;
            };
            if this_year < today {
                let Some(n) = rolled_date(today.year() + 1, this_year.month(), this_year.day())
                else {
                    continue;
                };
                n
            } else {
                this_year
            }
        } else {
            let Some(start) = rolled_date(y, m, d) else {
                continue;
            };
            let end = match parse_parts(&entry.end_date) {
                Some((ey, em, ed)) if !entry.end_date.is_empty() => match rolled_date(ey, em, ed) {
                    Some(e) => e,
                    None => continue,
                },
                _ => start,
            };
            if end < today {
                continue;
            }
            start
        };
        let days_until = i64::from((next - today).get_days());
        let duration_label = match days_until {
            0 => "TODAY".to_string(),
            1 => "TOMORROW".to_string(),
            n => format!("IN {n} DAYS"),
        };
        upcoming.push(UpcomingEvent {
            entry: entry.clone(),
            date: next,
            days_until,
            duration_label,
        });
    }
    upcoming.sort_by_key(|u| u.days_until);
    upcoming.truncate(limit);
    upcoming
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, kind: &str, start: &str, end: &str) -> EventEntry {
        EventEntry {
            name: name.into(),
            r#type: kind.into(),
            start_date: start.into(),
            end_date: end.into(),
        }
    }

    #[test]
    fn parses_rows_skipping_header_and_short_lines() {
        let data = parse_events(
            "name;type;start iso date;end iso date\r\nOffsite;General;2026-09-25;2026-09-26\r\n\r\nbad;row\n;x;y;z\nSolo;general;2026-01-01;\n",
        );
        assert_eq!(
            data.entries,
            vec![
                entry("Offsite", "general", "2026-09-25", "2026-09-26"),
                entry("Solo", "general", "2026-01-01", "2026-01-01"),
            ]
        );
        assert_eq!(parse_events(""), EventsData::default());
    }

    #[test]
    fn counts_days_from_the_day_given_a_birthday_in_its_next_year() {
        let data = parse_events(
            "name;type;start iso date;end iso date\nOffsite;general;2026-09-25;2026-09-26\nOver;general;2026-09-01;2026-09-02\nAnna;birthday;1990-09-24;1990-09-24",
        );
        let up = get_upcoming_events(&data, 8, Date::constant(2026, 9, 23));
        let got: Vec<_> = up
            .iter()
            .map(|u| {
                (
                    u.entry.name.as_str(),
                    u.days_until,
                    u.duration_label.as_str(),
                )
            })
            .collect();
        assert_eq!(
            got,
            vec![("Anna", 1, "TOMORROW"), ("Offsite", 2, "IN 2 DAYS")]
        );
        // A birthday already passed this year, a running event, the limit.
        let late = get_upcoming_events(&data, 1, Date::constant(2026, 9, 25));
        assert_eq!(late.len(), 1);
        assert_eq!(
            (late[0].entry.name.as_str(), late[0].days_until),
            ("Offsite", 0)
        );
        let next_year = get_upcoming_events(&data, 8, Date::constant(2026, 9, 27));
        assert_eq!(next_year[0].date, Date::constant(2027, 9, 24));
    }

    #[test]
    fn serializes_with_header_and_trailing_newline() {
        let data = EventsData {
            entries: vec![entry("Trip", "general", "2026-10-01", "2026-10-01")],
        };
        assert_eq!(
            serialize_events(&data),
            "name;type;start iso date;end iso date\nTrip;general;2026-10-01;2026-10-01\n"
        );
        assert_eq!(
            serialize_events(&EventsData::default()),
            "name;type;start iso date;end iso date\n"
        );
    }
}
