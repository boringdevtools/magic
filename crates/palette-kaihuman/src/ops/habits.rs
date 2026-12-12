//! Use cases `habits`: list, show, check and uncheck days of `*.habit.csv`.

use std::cell::RefCell;

use jiff::civil::Date;
use serde_json::{Value, json};

use super::{Ctx, Outcome};
use crate::error::KhError;
use crate::formats::dates::local_date;
use crate::formats::habits::{
    HabitStats, calculate_stats, check_in, is_checked_in, parse_habit_data, uncheck,
};

pub const SUFFIX: &str = ".habit.csv";

fn text(bytes: &[u8]) -> Result<String, KhError> {
    String::from_utf8(bytes.to_vec()).map_err(|_| KhError::Invalid("file is not UTF-8 text".into()))
}

fn read_text(cx: &Ctx, path: &str) -> Result<String, KhError> {
    match cx.store.read(path)? {
        Some(f) => text(&f.bytes),
        None => Err(KhError::NotFound(format!("{path}: no such file"))),
    }
}

fn stats_json(content: &str, today: Date) -> serde_json::Map<String, Value> {
    let data = parse_habit_data(content);
    let HabitStats {
        current_streak,
        total_count,
        week_streak,
    } = calculate_stats(&data, today);
    let mut reached: Vec<&str> = data
        .entries
        .iter()
        .filter(|e| e.reached)
        .map(|e| e.date.as_str())
        .collect();
    reached.sort_unstable();
    let mut m = serde_json::Map::new();
    m.insert("current_streak".into(), current_streak.into());
    m.insert("week_streak".into(), week_streak.into());
    m.insert("total".into(), total_count.into());
    m.insert(
        "checked_today".into(),
        is_checked_in(content, &local_date(today)).into(),
    );
    m.insert(
        "last".into(),
        reached.last().map(|d| json!(d)).unwrap_or(Value::Null),
    );
    m
}

fn item(path: &str, content: &str, today: Date) -> Value {
    let name = path.rsplit('/').next().unwrap_or(path);
    let mut m = serde_json::Map::new();
    m.insert("kind".into(), "habit".into());
    m.insert("path".into(), path.into());
    m.insert(
        "id".into(),
        name.strip_suffix(SUFFIX).unwrap_or(name).into(),
    );
    m.extend(stats_json(content, today));
    Value::Object(m)
}

/// Every `*.habit.csv` with its statistics.
pub fn list(cx: &Ctx) -> Result<Vec<Value>, KhError> {
    let mut out = Vec::new();
    for e in cx.store.tree()? {
        if e.path.ends_with(SUFFIX) {
            let content = read_text(cx, &e.path)?;
            out.push(item(&e.path, &content, cx.today()));
        }
    }
    Ok(out)
}

/// One habit: statistics and the reached days.
pub fn show(cx: &Ctx, path: &str) -> Result<Value, KhError> {
    let content = read_text(cx, path)?;
    let mut v = item(path, &content, cx.today());
    let mut dates: Vec<String> = parse_habit_data(&content)
        .entries
        .into_iter()
        .filter(|e| e.reached)
        .map(|e| e.date)
        .collect();
    dates.sort();
    v["dates"] = json!(dates);
    Ok(v)
}

/// `date` as `YYYY-MM-DD`, or today.
fn day(cx: &Ctx, date: Option<&str>) -> Result<String, KhError> {
    match date {
        None => Ok(local_date(cx.today())),
        Some(s) => s
            .parse::<Date>()
            .map(local_date)
            .map_err(|_| KhError::Usage(format!("{s}: not a date (YYYY-MM-DD)"))),
    }
}

fn change(
    cx: &Ctx,
    path: &str,
    date: Option<&str>,
    verb: &str,
    create: bool,
    apply: fn(&str, &str) -> String,
) -> Result<Outcome, KhError> {
    let date = day(cx, date)?;
    let last = RefCell::new(String::new());
    let msg = cx.message(format!("kh: habit {verb} {path} {date}"));
    let commit = cx.store.edit(path, &msg, &|old| {
        let old = match old {
            Some(b) => text(b)?,
            None if create => String::new(),
            None => return Err(KhError::NotFound(format!("{path}: no such file"))),
        };
        let new = apply(&old, &date);
        *last.borrow_mut() = new.clone();
        Ok(new.into_bytes())
    })?;
    let mut o = Outcome::new(format!("habit.{verb}"))
        .committed(&commit)
        .path(path)
        .id(date.clone())
        .with("date", date.clone())
        .with("changed", commit.sha.is_some() || !commit.paths.is_empty());
    for (k, v) in stats_json(&last.borrow(), cx.today()) {
        o = o.with(&k, v);
    }
    Ok(o)
}

/// Marks `date` (default today) reached; the file is created when missing.
pub fn check(cx: &Ctx, path: &str, date: Option<&str>) -> Result<Outcome, KhError> {
    change(cx, path, date, "check", true, check_in)
}

/// Removes `date` (default today).
pub fn uncheck_day(cx: &Ctx, path: &str, date: Option<&str>) -> Result<Outcome, KhError> {
    change(cx, path, date, "uncheck", false, uncheck)
}
