//! `.events.csv`: `name;type;start iso date;end iso date`, no quoting.
//!
//! Port of REF `formats/events.ts`, only `parseEvents` and `serializeEvents` (reached through
//! `addEventEntry`).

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
