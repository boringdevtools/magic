//! Use cases `travel`: trips and steps of `*.travel.json` (list, show, next, cost, trip and step
//! edits). Pure `old -> new` closures through `Store::edit`, so a conflict re-applies them.

use serde_json::{Value, json};

use crate::error::KhError;
use crate::formats::travel::{
    self as t, CustomField, StepPatch, StepType, TravelDoc, TravelStep, Trip, TripPatch,
};
use crate::formats::vacation::is_unreadable_vacation;
use crate::ops::{Ctx, Outcome};
use crate::store::Commit;

pub const SUFFIX: &str = ".travel.json";

/// A trip to add.
#[derive(Clone, Debug, Default)]
pub struct TripInput {
    pub title: String,
    pub start: Option<String>,
    pub end: Option<String>,
    pub destination: Option<String>,
    pub notes: Option<String>,
    pub custom: Vec<CustomField>,
}

pub(crate) fn check_path(path: &str, suffix: &str) -> Result<(), KhError> {
    if path.ends_with(suffix) {
        Ok(())
    } else {
        Err(KhError::Usage(format!("{path}: expected a *{suffix} file")))
    }
}

pub(crate) fn utf8(b: &[u8], path: &str) -> Result<String, KhError> {
    String::from_utf8(b.to_vec()).map_err(|_| KhError::Invalid(format!("{path}: not UTF-8")))
}

/// A real calendar date `YYYY-MM-DD`.
pub(crate) fn check_date(what: &str, v: &str) -> Result<(), KhError> {
    if v.is_empty() {
        return Ok(());
    }
    if t::is_iso_date(v) && v.parse::<jiff::civil::Date>().is_ok() {
        Ok(())
    } else {
        Err(KhError::Invalid(format!(
            "{what}: {v:?} is not a date (YYYY-MM-DD)"
        )))
    }
}

/// `id` exactly, else a unique id prefix, else (when `by_name`) a unique name, case-insensitive.
pub(crate) fn resolve(
    items: &[(&str, &str)],
    key: &str,
    what: &str,
    by_name: bool,
) -> Result<String, KhError> {
    if let Some((id, _)) = items.iter().find(|(id, _)| *id == key) {
        return Ok((*id).to_string());
    }
    let pick = |hits: Vec<&str>, how: &str| match hits.as_slice() {
        [] => Ok(None),
        [one] => Ok(Some((*one).to_string())),
        many => Err(KhError::Usage(format!(
            "{what} {key:?} is ambiguous ({how}): {}",
            many.join(", ")
        ))),
    };
    if !key.is_empty() {
        let hits = items
            .iter()
            .filter(|(id, _)| id.starts_with(key))
            .map(|(id, _)| *id)
            .collect();
        if let Some(id) = pick(hits, "id prefix")? {
            return Ok(id);
        }
    }
    if by_name {
        let lower = key.to_lowercase();
        let hits = items
            .iter()
            .filter(|(_, n)| n.to_lowercase() == lower)
            .map(|(id, _)| *id)
            .collect();
        if let Some(id) = pick(hits, "name")? {
            return Ok(id);
        }
    }
    Err(KhError::NotFound(format!("{what} {key:?} not found")))
}

fn trip_id(doc: &TravelDoc, key: &str) -> Result<String, KhError> {
    let items: Vec<(&str, &str)> = doc
        .trips
        .iter()
        .map(|t| (t.id.as_str(), t.title.as_str()))
        .collect();
    resolve(&items, key, "trip", true)
}

fn step_id(trip: &Trip, key: &str) -> Result<String, KhError> {
    let items: Vec<(&str, &str)> = trip.steps.iter().map(|s| (s.id.as_str(), "")).collect();
    resolve(&items, key, "step", false)
}

fn find_trip<'a>(doc: &'a TravelDoc, key: &str) -> Result<&'a Trip, KhError> {
    let id = trip_id(doc, key)?;
    doc.trips
        .iter()
        .find(|t| t.id == id)
        .ok_or_else(|| KhError::NotFound(format!("trip {key:?} not found")))
}

fn load(cx: &Ctx, path: &str) -> Result<TravelDoc, KhError> {
    check_path(path, SUFFIX)?;
    let f = cx
        .store
        .read(path)?
        .ok_or_else(|| KhError::NotFound(format!("{path}: no such file")))?;
    Ok(t::parse_travel(f.text()?))
}

fn trip_summary(path: &str, tr: &Trip) -> Value {
    json!({
        "kind": "trip", "path": path, "id": tr.id, "title": tr.title,
        "start": tr.start, "end": tr.end, "destination": tr.destination,
        "steps": tr.steps.len(), "cost": t::trip_cost(tr),
    })
}

/// Trips of one file (or of every `*.travel.json` without `path`), by start date, undated last.
pub fn list(cx: &Ctx, path: Option<&str>) -> Result<Vec<Value>, KhError> {
    let paths = match path {
        Some(p) => vec![p.to_string()],
        None => cx
            .store
            .tree()?
            .into_iter()
            .map(|e| e.path)
            .filter(|p| p.ends_with(SUFFIX))
            .collect(),
    };
    let mut out = vec![];
    for p in paths {
        let doc = load(cx, &p)?;
        out.extend(
            t::sort_trips(&doc.trips)
                .iter()
                .map(|tr| trip_summary(&p, tr)),
        );
    }
    Ok(out)
}

/// One trip with its steps (each with `mapsLink` when it has an address) and its cost.
pub fn show(cx: &Ctx, path: &str, trip: &str) -> Result<Value, KhError> {
    let doc = load(cx, path)?;
    let tr = find_trip(&doc, trip)?;
    let mut v = serde_json::to_value(tr).unwrap_or(Value::Null);
    if let (Some(steps), Some(out)) = (v["steps"].as_array_mut(), Some(&tr.steps)) {
        for (n, (s, st)) in steps.iter_mut().zip(out).enumerate() {
            s["n"] = json!(n + 1);
            if let Some(l) = t::maps_link(st) {
                s["mapsLink"] = json!(l);
            }
        }
    }
    v["kind"] = json!("trip");
    v["path"] = json!(path);
    v["currency"] = json!(doc.currency);
    v["cost"] = json!(t::trip_cost(tr));
    Ok(v)
}

/// The trip running today, else the next one to start; `None` if there is none.
pub fn next(cx: &Ctx, path: &str) -> Result<Option<Value>, KhError> {
    let doc = load(cx, path)?;
    let today = crate::formats::dates::local_date(cx.today());
    Ok(t::next_trip(&doc, &today).map(|tr| {
        let mut v = trip_summary(path, &tr);
        v["running"] = json!(tr.start.as_deref().unwrap_or("") <= today.as_str());
        v["currency"] = json!(doc.currency);
        v
    }))
}

/// Cost of one trip, or of every trip plus the total.
pub fn cost(cx: &Ctx, path: &str, trip: Option<&str>) -> Result<Value, KhError> {
    let doc = load(cx, path)?;
    let trips: Vec<&Trip> = match trip {
        Some(k) => vec![find_trip(&doc, k)?],
        None => doc.trips.iter().collect(),
    };
    let total: f64 = trips.iter().map(|tr| t::trip_cost(tr)).sum();
    Ok(json!({
        "kind": "cost", "path": path, "currency": doc.currency, "total": total,
        "text": t::money(total, &doc.currency),
        "trips": trips.iter().map(|tr| json!({"id": tr.id, "title": tr.title, "cost": t::trip_cost(tr)})).collect::<Vec<_>>(),
    }))
}

/// Re-reads, applies `f` to the parsed doc, writes. A missing file is created empty when
/// `create`; a non-JSON file is never overwritten.
fn mutate(
    cx: &Ctx,
    path: &str,
    create: bool,
    message: String,
    f: &dyn Fn(TravelDoc) -> Result<TravelDoc, KhError>,
) -> Result<Commit, KhError> {
    check_path(path, SUFFIX)?;
    cx.store.edit(path, &message, &|old| {
        let doc = match old {
            Some(b) => {
                let text = utf8(b, path)?;
                if is_unreadable_vacation(&text) {
                    return Err(KhError::Invalid(format!(
                        "{path}: not valid JSON, not overwritten"
                    )));
                }
                t::parse_travel(&text)
            }
            None if create => t::parse_travel(""),
            None => return Err(KhError::NotFound(format!("{path}: no such file"))),
        };
        Ok(t::serialize_travel(&f(doc)?).into_bytes())
    })
}

fn check_trip_dates(start: Option<&str>, end: Option<&str>) -> Result<(), KhError> {
    check_date("start", start.unwrap_or(""))?;
    check_date("end", end.unwrap_or(""))?;
    match (start, end) {
        (Some(s), Some(e)) if !s.is_empty() && !e.is_empty() && e < s => {
            Err(KhError::Invalid(format!("end {e} is before start {s}")))
        }
        _ => Ok(()),
    }
}

pub fn trip_add(cx: &Ctx, path: &str, input: &TripInput) -> Result<Outcome, KhError> {
    if input.title.trim().is_empty() {
        return Err(KhError::Usage("trip title is empty".into()));
    }
    check_trip_dates(input.start.as_deref(), input.end.as_deref())?;
    let id = t::new_id();
    let msg = cx.message(format!("kh: travel trip add {}", input.title));
    let c = mutate(cx, path, true, msg, &|doc| {
        let mut tr = Trip::new(&id, &input.title);
        tr.start = input.start.clone().filter(|v| !v.is_empty());
        tr.end = input.end.clone().filter(|v| !v.is_empty());
        tr.destination = input.destination.clone().filter(|v| !v.is_empty());
        tr.notes = input.notes.clone().filter(|v| !v.is_empty());
        tr.custom = input.custom.clone();
        Ok(t::add_trip(doc, tr))
    })?;
    Ok(Outcome::new("travel.trip.add")
        .committed(&c)
        .path(path)
        .id(id)
        .with("title", input.title.clone()))
}

pub fn trip_update(cx: &Ctx, path: &str, trip: &str, p: &TripPatch) -> Result<Outcome, KhError> {
    for (what, v) in [("start", &p.start), ("end", &p.end)] {
        check_date(what, v.as_deref().unwrap_or(""))?;
    }
    let msg = cx.message(format!("kh: travel trip update {trip}"));
    let found = std::cell::RefCell::new(String::new());
    let c = mutate(cx, path, false, msg, &|doc| {
        let id = trip_id(&doc, trip)?;
        let cur = find_trip(&doc, &id)?;
        let s = p.start.clone().or_else(|| cur.start.clone());
        let e = p.end.clone().or_else(|| cur.end.clone());
        check_trip_dates(s.as_deref(), e.as_deref())?;
        *found.borrow_mut() = id.clone();
        Ok(t::update_trip(doc, &id, p))
    })?;
    Ok(Outcome::new("travel.trip.update")
        .committed(&c)
        .path(path)
        .id(found.into_inner()))
}

pub fn trip_rm(cx: &Ctx, path: &str, trip: &str) -> Result<Outcome, KhError> {
    let msg = cx.message(format!("kh: travel trip rm {trip}"));
    let found = std::cell::RefCell::new(String::new());
    let c = mutate(cx, path, false, msg, &|doc| {
        let id = trip_id(&doc, trip)?;
        *found.borrow_mut() = id.clone();
        Ok(t::delete_trip(doc, &id))
    })?;
    Ok(Outcome::new("travel.trip.rm")
        .committed(&c)
        .path(path)
        .id(found.into_inner()))
}

fn apply_patch(step: &mut TravelStep, p: &StepPatch) -> Result<(), KhError> {
    for (k, v) in &p.set {
        t::set_field(step, k, v).map_err(KhError::Usage)?;
    }
    if let Some(c) = p.cost {
        if !step.kind.has_cost() {
            return Err(KhError::Usage("a general step has no cost".into()));
        }
        if !c.is_finite() || c < 0.0 {
            return Err(KhError::Invalid(format!(
                "cost {c}: expected a number >= 0"
            )));
        }
    }
    Ok(())
}

pub fn step_add(
    cx: &Ctx,
    path: &str,
    trip: &str,
    kind: StepType,
    p: &StepPatch,
) -> Result<Outcome, KhError> {
    let id = t::new_id();
    let msg = cx.message(format!("kh: travel step add {} {trip}", kind.as_str()));
    let tid = std::cell::RefCell::new(String::new());
    let c = mutate(cx, path, false, msg, &|doc| {
        let trip_id = trip_id(&doc, trip)?;
        let mut st = t::empty_step(kind, &id);
        apply_patch(&mut st, p)?;
        let doc = t::add_step(doc, &trip_id, st);
        // Custom fields and cost go through the same patch as an update.
        let doc = t::update_step(
            doc,
            &trip_id,
            &id,
            &StepPatch {
                set: vec![],
                ..p.clone()
            },
        );
        *tid.borrow_mut() = trip_id;
        Ok(doc)
    })?;
    Ok(Outcome::new("travel.step.add")
        .committed(&c)
        .path(path)
        .id(id)
        .with("trip", tid.into_inner())
        .with("type", kind.as_str()))
}

pub fn step_update(
    cx: &Ctx,
    path: &str,
    trip: &str,
    step: &str,
    p: &StepPatch,
) -> Result<Outcome, KhError> {
    let msg = cx.message(format!("kh: travel step update {step}"));
    let ids = std::cell::RefCell::new((String::new(), String::new()));
    let c = mutate(cx, path, false, msg, &|doc| {
        let tid = trip_id(&doc, trip)?;
        let tr = find_trip(&doc, &tid)?;
        let sid = step_id(tr, step)?;
        let mut probe = tr
            .steps
            .iter()
            .find(|s| s.id == sid)
            .cloned()
            .ok_or_else(|| KhError::NotFound(format!("step {step:?} not found")))?;
        apply_patch(&mut probe, p)?;
        *ids.borrow_mut() = (tid.clone(), sid.clone());
        Ok(t::update_step(doc, &tid, &sid, p))
    })?;
    let (tid, sid) = ids.into_inner();
    Ok(Outcome::new("travel.step.update")
        .committed(&c)
        .path(path)
        .id(sid)
        .with("trip", tid))
}

pub fn step_rm(cx: &Ctx, path: &str, trip: &str, step: &str) -> Result<Outcome, KhError> {
    let msg = cx.message(format!("kh: travel step rm {step}"));
    let ids = std::cell::RefCell::new((String::new(), String::new()));
    let c = mutate(cx, path, false, msg, &|doc| {
        let tid = trip_id(&doc, trip)?;
        let sid = step_id(find_trip(&doc, &tid)?, step)?;
        *ids.borrow_mut() = (tid.clone(), sid.clone());
        Ok(t::delete_step(doc, &tid, &sid))
    })?;
    let (tid, sid) = ids.into_inner();
    Ok(Outcome::new("travel.step.rm")
        .committed(&c)
        .path(path)
        .id(sid)
        .with("trip", tid))
}

/// Swaps a step with its neighbour: `dir` -1 = earlier, 1 = later. At the edge: no change, no commit.
pub fn step_move(
    cx: &Ctx,
    path: &str,
    trip: &str,
    step: &str,
    dir: i32,
) -> Result<Outcome, KhError> {
    let msg = cx.message(format!("kh: travel step move {step}"));
    let ids = std::cell::RefCell::new((String::new(), String::new(), 0usize));
    let c = mutate(cx, path, false, msg, &|doc| {
        let tid = trip_id(&doc, trip)?;
        let tr = find_trip(&doc, &tid)?;
        let sid = step_id(tr, step)?;
        let doc = t::move_step(doc, &tid, &sid, dir);
        let pos = find_trip(&doc, &tid)?
            .steps
            .iter()
            .position(|s| s.id == sid)
            .unwrap_or(0);
        *ids.borrow_mut() = (tid, sid, pos + 1);
        Ok(doc)
    })?;
    let (tid, sid, pos) = ids.into_inner();
    Ok(Outcome::new("travel.step.move")
        .committed(&c)
        .path(path)
        .id(sid)
        .with("trip", tid)
        .with("position", pos))
}
