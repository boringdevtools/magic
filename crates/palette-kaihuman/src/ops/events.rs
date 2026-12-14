//! Use cases `events`: list, upcoming, add and remove rows of `*.events.csv`.

use jiff::civil::Date;
use serde_json::{Value, json};

use super::{Ctx, Outcome};
use crate::error::KhError;
use crate::formats::dates::local_date;
use crate::formats::events::{
    EventEntry, EventsData, get_upcoming_events, parse_events, serialize_events,
};

pub const SUFFIX: &str = ".events.csv";

fn read_data(cx: &Ctx, path: &str) -> Result<EventsData, KhError> {
    match cx.store.read(path)? {
        Some(f) => Ok(parse_events(f.text()?)),
        None => Err(KhError::NotFound(format!("{path}: no such file"))),
    }
}

fn entry_json(path: &str, e: &EventEntry) -> serde_json::Map<String, Value> {
    let mut m = serde_json::Map::new();
    m.insert("kind".into(), "event".into());
    m.insert("path".into(), path.into());
    m.insert("id".into(), format!("{}@{}", e.name, e.start_date).into());
    m.insert("name".into(), e.name.clone().into());
    m.insert("type".into(), e.r#type.clone().into());
    m.insert("start".into(), e.start_date.clone().into());
    m.insert("end".into(), e.end_date.clone().into());
    m
}

/// Events of `file`, or of every `*.events.csv`. With `upcoming`: only those still to come
/// (`days_until`, `label`), nearest first, at most that many.
pub fn list(cx: &Ctx, file: Option<&str>, upcoming: Option<usize>) -> Result<Vec<Value>, KhError> {
    let paths: Vec<String> = match file {
        Some(f) => vec![f.to_string()],
        None => cx
            .store
            .tree()?
            .into_iter()
            .map(|e| e.path)
            .filter(|p| p.ends_with(SUFFIX))
            .collect(),
    };
    let mut rows: Vec<(String, EventEntry)> = Vec::new();
    for p in &paths {
        rows.extend(
            read_data(cx, p)?
                .entries
                .into_iter()
                .map(|e| (p.clone(), e)),
        );
    }
    let Some(limit) = upcoming else {
        return Ok(rows
            .iter()
            .map(|(p, e)| Value::Object(entry_json(p, e)))
            .collect());
    };
    let mut all: Vec<(String, crate::formats::events::UpcomingEvent)> = Vec::new();
    for (p, e) in rows {
        let data = EventsData { entries: vec![e] };
        all.extend(
            get_upcoming_events(&data, usize::MAX, cx.today())
                .into_iter()
                .map(|u| (p.clone(), u)),
        );
    }
    all.sort_by_key(|(_, u)| u.days_until);
    all.truncate(limit);
    Ok(all
        .into_iter()
        .map(|(p, u)| {
            let mut m = entry_json(&p, &u.entry);
            m.insert("date".into(), local_date(u.date).into());
            m.insert("days_until".into(), u.days_until.into());
            m.insert("label".into(), u.duration_label.into());
            Value::Object(m)
        })
        .collect())
}

pub struct NewEvent<'a> {
    pub name: &'a str,
    pub start: &'a str,
    pub end: Option<&'a str>,
    pub r#type: Option<&'a str>,
}

fn iso(s: &str) -> Result<String, KhError> {
    s.parse::<Date>()
        .map(local_date)
        .map_err(|_| KhError::Invalid(format!("{s}: not a date (YYYY-MM-DD)")))
}

fn field(what: &str, s: &str) -> Result<String, KhError> {
    let s = s.trim();
    if s.is_empty() || s.contains([';', '\n', '\r']) {
        return Err(KhError::Invalid(format!(
            "{what}: must be non-empty and free of `;` and line breaks"
        )));
    }
    Ok(s.to_string())
}

/// Appends a row; the file is created when missing.
pub fn add(cx: &Ctx, path: &str, ev: &NewEvent) -> Result<Outcome, KhError> {
    let name = field("name", ev.name)?;
    let kind = field("type", ev.r#type.unwrap_or("general"))?.to_lowercase();
    let start = iso(ev.start)?;
    let end = match ev.end {
        Some(e) => iso(e)?,
        None => start.clone(),
    };
    if end < start {
        return Err(KhError::Invalid(format!(
            "end {end} is before start {start}"
        )));
    }
    let entry = EventEntry {
        name: name.clone(),
        r#type: kind,
        start_date: start.clone(),
        end_date: end,
    };
    let msg = cx.message(format!("kh: event add {name}"));
    let commit = cx.store.edit(path, &msg, &|old| {
        let mut data = match old {
            Some(b) => parse_events(
                std::str::from_utf8(b)
                    .map_err(|_| KhError::Invalid("file is not UTF-8 text".into()))?,
            ),
            None => EventsData::default(),
        };
        data.entries.push(entry.clone());
        Ok(serialize_events(&data).into_bytes())
    })?;
    Ok(Outcome::new("event.add")
        .committed(&commit)
        .path(path)
        .id(format!("{name}@{start}"))
        .with("event", json!(entry_json(path, &entry))))
}

/// Removes the rows named `name` (with `start` when several share the name).
pub fn rm(cx: &Ctx, path: &str, name: &str, start: Option<&str>) -> Result<Outcome, KhError> {
    let start = start.map(iso).transpose()?;
    let hit = |e: &EventEntry| e.name == name && start.as_ref().is_none_or(|s| *s == e.start_date);
    let data = read_data(cx, path)?;
    let n = data.entries.iter().filter(|e| hit(e)).count();
    match n {
        0 => return Err(KhError::NotFound(format!("{path}: no event {name}"))),
        1 => {}
        _ => {
            return Err(KhError::Usage(format!(
                "{n} events are named {name}: pass --start <date>"
            )));
        }
    }
    let msg = cx.message(format!("kh: event rm {name}"));
    let commit = cx.store.edit(path, &msg, &|old| {
        let mut data = parse_events(
            std::str::from_utf8(old.unwrap_or_default())
                .map_err(|_| KhError::Invalid("file is not UTF-8 text".into()))?,
        );
        let before = data.entries.len();
        data.entries.retain(|e| !hit(e));
        if data.entries.len() == before {
            return Err(KhError::NotFound(format!("{path}: no event {name}")));
        }
        Ok(serialize_events(&data).into_bytes())
    })?;
    Ok(Outcome::new("event.rm")
        .committed(&commit)
        .path(path)
        .id(name))
}
