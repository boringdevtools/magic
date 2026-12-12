//! Use cases `timezones`: list, add, rm and now for `*.timezones.json`.

use serde_json::{Value, json};

use super::{Ctx, Outcome};
use crate::error::KhError;
use crate::formats::timezones::{
    TimezoneData, TimezoneEntry, available, current_time_in_zone, format_offset, parse_timezones,
    parse_timezones_strict, serialize_timezones, zone,
};

pub const SUFFIX: &str = ".timezones.json";

fn text(bytes: &[u8]) -> Result<String, KhError> {
    String::from_utf8(bytes.to_vec()).map_err(|_| KhError::Invalid("file is not UTF-8 text".into()))
}

fn load(cx: &Ctx, path: &str) -> Result<TimezoneData, KhError> {
    match cx.store.read(path)? {
        Some(f) => Ok(parse_timezones(&text(&f.bytes)?)),
        None => Err(KhError::NotFound(format!("{path}: no such file"))),
    }
}

fn uuid() -> String {
    let mut b = [0u8; 16];
    let _ = getrandom::fill(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

fn item(path: &str, e: &TimezoneEntry) -> Value {
    json!({
        "kind": "timezone",
        "path": path,
        "id": e.id,
        "name": e.name,
        "offset": e.offset,
        "cities": e.cities,
        "createdAt": e.created_at,
    })
}

/// The zones of a file.
pub fn list(cx: &Ctx, path: &str) -> Result<Vec<Value>, KhError> {
    Ok(load(cx, path)?
        .timezones
        .iter()
        .map(|e| item(path, e))
        .collect())
}

/// The time now in each zone of the file (`zones` empty), or in the given zones.
pub fn now(cx: &Ctx, path: Option<&str>, zones: &[String]) -> Result<Vec<Value>, KhError> {
    let mut names: Vec<(String, String, Vec<String>)> = Vec::new();
    for z in zones {
        names.push((String::new(), z.clone(), Vec::new()));
    }
    if let Some(p) = path {
        for e in load(cx, p)?.timezones {
            names.push((e.id, e.name, e.cities));
        }
    }
    let ts = cx.now.timestamp();
    let mut out = Vec::new();
    for (id, name, cities) in names {
        let t = current_time_in_zone(&name, ts)
            .ok_or_else(|| KhError::Invalid(format!("{name}: unknown time zone")))?;
        out.push(json!({
            "kind": "timezone", "path": path, "id": id, "name": name, "cities": cities,
            "time": t.time, "date": t.date, "offset": t.offset, "week": t.week,
        }));
    }
    Ok(out)
}

/// Adds an IANA zone; a zone already in the file is not added twice (`added: false`).
/// `label` becomes the city list (default: the curated cities of the zone).
pub fn add(cx: &Ctx, path: &str, name: &str, label: Option<&str>) -> Result<Outcome, KhError> {
    let known = available(name);
    let canonical = known.map_or(name, |k| k.name).to_string();
    let tz = zone(&canonical)
        .ok_or_else(|| KhError::Invalid(format!("{name}: unknown time zone (IANA name)")))?;
    let ms = cx.now.timestamp().as_millisecond();
    let offset = format_offset(tz.to_offset(cx.now.timestamp()).seconds());
    let cities: Vec<String> = match label {
        Some(l) if !l.trim().is_empty() => vec![l.trim().to_string()],
        _ => known
            .map(|k| k.cities.iter().map(|c| (*c).to_string()).collect())
            .unwrap_or_default(),
    };
    let id = uuid();
    let existing = std::cell::RefCell::new(None::<String>);
    let msg = cx.message(format!("kh: tz add {canonical}"));
    let commit = cx.store.edit(path, &msg, &|old| {
        let old = match old {
            Some(b) => text(b)?,
            None => String::new(),
        };
        let mut data = parse_timezones_strict(&old).map_err(KhError::Invalid)?;
        if let Some(e) = data.timezones.iter().find(|e| e.name == canonical) {
            *existing.borrow_mut() = Some(e.id.clone());
            return Ok(old.into_bytes());
        }
        data.timezones.push(TimezoneEntry {
            id: id.clone(),
            name: canonical.clone(),
            offset: offset.clone(),
            cities: cities.clone(),
            created_at: ms,
            updated_at: ms,
            extra: Default::default(),
        });
        Ok(serialize_timezones(&data).into_bytes())
    })?;
    let dup = existing.borrow().clone();
    Ok(Outcome::new("tz.add")
        .committed(&commit)
        .path(path)
        .id(dup.clone().unwrap_or(id))
        .with("name", canonical)
        .with("added", dup.is_none()))
}

/// Removes a zone by id or name.
pub fn rm(cx: &Ctx, path: &str, key: &str) -> Result<Outcome, KhError> {
    let removed = std::cell::RefCell::new(String::new());
    let msg = cx.message(format!("kh: tz rm {key}"));
    let commit = cx.store.edit(path, &msg, &|old| {
        let Some(old) = old else {
            return Err(KhError::NotFound(format!("{path}: no such file")));
        };
        let mut data = parse_timezones_strict(&text(old)?).map_err(KhError::Invalid)?;
        let Some(i) = data
            .timezones
            .iter()
            .position(|e| e.id == key || e.name.eq_ignore_ascii_case(key))
        else {
            return Err(KhError::NotFound(format!("{key}: not in {path}")));
        };
        *removed.borrow_mut() = data.timezones.remove(i).id;
        Ok(serialize_timezones(&data).into_bytes())
    })?;
    Ok(Outcome::new("tz.rm")
        .committed(&commit)
        .path(path)
        .id(removed.borrow().clone()))
}
