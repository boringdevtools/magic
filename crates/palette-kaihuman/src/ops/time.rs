//! Use cases `time`: show, start, stop, pause and status of `*.timetracking.csv`.

use jiff::Zoned;
use serde_json::{Value, json};

use super::{Ctx, Outcome};
use crate::error::KhError;
use crate::formats::dates::local_date;
use crate::formats::time_tracking::{
    DayEntry, TimeTrackingData, add_pause, calculate_duration_minutes, format_duration, hm,
    is_running, parse_time_tracking, serialize_time_tracking, toggle_start_stop,
};

pub const SUFFIX: &str = ".timetracking.csv";

fn now_hm(now: &Zoned) -> String {
    hm(i64::from(now.hour()) * 60 + i64::from(now.minute()))
}

fn parse_bytes(b: &[u8]) -> Result<TimeTrackingData, KhError> {
    std::str::from_utf8(b)
        .map(parse_time_tracking)
        .map_err(|_| KhError::Invalid("file is not UTF-8 text".into()))
}

fn read_data(cx: &Ctx, path: &str) -> Result<TimeTrackingData, KhError> {
    match cx.store.read(path)? {
        Some(f) => parse_bytes(&f.bytes),
        None => Err(KhError::NotFound(format!("{path}: no such file"))),
    }
}

fn day_json(path: &str, e: &DayEntry, today: &str, now: &str) -> Value {
    let minutes = calculate_duration_minutes(e, today, now);
    let intervals: Vec<Value> = e
        .intervals
        .iter()
        .map(|i| json!({"start": i.start, "end": i.end}))
        .collect();
    json!({
        "kind": "time", "path": path, "id": e.date, "date": e.date,
        "intervals": intervals, "minutes": minutes, "duration": format_duration(minutes),
        "running": e.date == today && e.intervals.last().is_some_and(|l| l.end.is_none()),
    })
}

/// The days of the file, newest first. `week`: only the Monday-to-Sunday week of today, then
/// one `kind: "week"` object with the total.
pub fn show(cx: &Ctx, path: &str, week: bool) -> Result<Vec<Value>, KhError> {
    let data = read_data(cx, path)?;
    let today = local_date(cx.today());
    let now = now_hm(&cx.now);
    let monday = cx.today().saturating_sub(
        jiff::Span::new().days(i64::from(cx.today().weekday().to_monday_zero_offset())),
    );
    let sunday = monday.saturating_add(jiff::Span::new().days(6));
    let (from, to) = (local_date(monday), local_date(sunday));
    let days: Vec<&DayEntry> = data
        .entries
        .iter()
        .filter(|e| !week || (e.date >= from && e.date <= to))
        .collect();
    let mut out: Vec<Value> = days
        .iter()
        .map(|e| day_json(path, e, &today, &now))
        .collect();
    if week {
        let total: i64 = days
            .iter()
            .map(|e| calculate_duration_minutes(e, &today, &now))
            .sum();
        out.push(json!({
            "kind": "week", "path": path, "id": from, "from": from, "to": to,
            "days": days.len(), "minutes": total, "duration": format_duration(total),
        }));
    }
    Ok(out)
}

/// Whether a timer runs today and what today has worked so far.
pub fn status(cx: &Ctx, path: &str) -> Result<Value, KhError> {
    let data = read_data(cx, path)?;
    let today = local_date(cx.today());
    let now = now_hm(&cx.now);
    let entry = data.entries.iter().find(|e| e.date == today);
    let minutes = entry.map_or(0, |e| calculate_duration_minutes(e, &today, &now));
    let since = entry
        .filter(|_| is_running(&data, &today))
        .and_then(|e| e.intervals.last())
        .map(|i| i.start.clone());
    Ok(json!({
        "kind": "time", "path": path, "id": today, "date": today,
        "running": since.is_some(), "since": since,
        "minutes": minutes, "duration": format_duration(minutes),
    }))
}

fn toggle(cx: &Ctx, path: &str, start: bool) -> Result<Outcome, KhError> {
    let today = local_date(cx.today());
    let at = now_hm(&cx.now);
    let verb = if start { "start" } else { "stop" };
    let msg = cx.message(format!("kh: time {verb} {path}"));
    let commit = cx.store.edit(path, &msg, &|old| {
        let data = match old {
            Some(b) => parse_bytes(b)?,
            None if start => TimeTrackingData::default(),
            None => return Err(KhError::NotFound(format!("{path}: no such file"))),
        };
        if is_running(&data, &today) == start {
            return Err(KhError::Invalid(if start {
                format!("a timer is already running ({today})")
            } else {
                format!("no timer is running ({today})")
            }));
        }
        Ok(serialize_time_tracking(&toggle_start_stop(&data, &today, &at)).into_bytes())
    })?;
    Ok(Outcome::new(format!("time.{verb}"))
        .committed(&commit)
        .path(path)
        .id(today)
        .with("at", at))
}

/// Starts a timer for today (the file is created when missing).
pub fn start(cx: &Ctx, path: &str) -> Result<Outcome, KhError> {
    toggle(cx, path, true)
}

/// Stops today's running timer.
pub fn stop(cx: &Ctx, path: &str) -> Result<Outcome, KhError> {
    toggle(cx, path, false)
}

/// Cuts `minutes` of pause out of today's latest finished interval that is longer.
pub fn pause(cx: &Ctx, path: &str, minutes: i64) -> Result<Outcome, KhError> {
    if minutes < 1 {
        return Err(KhError::Usage("pause: minutes must be at least 1".into()));
    }
    let today = local_date(cx.today());
    let msg = cx.message(format!("kh: time pause {path} {minutes}"));
    let commit = cx.store.edit(path, &msg, &|old| {
        let data =
            parse_bytes(old.ok_or_else(|| KhError::NotFound(format!("{path}: no such file")))?)?;
        let new = add_pause(&data, &today, minutes).ok_or_else(|| {
            KhError::Invalid(format!(
                "no finished interval of {today} is longer than {minutes} min"
            ))
        })?;
        Ok(serialize_time_tracking(&new).into_bytes())
    })?;
    Ok(Outcome::new("time.pause")
        .committed(&commit)
        .path(path)
        .id(today)
        .with("minutes", minutes))
}
