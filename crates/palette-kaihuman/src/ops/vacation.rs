//! Use cases `vacation`: ranked destinations of `*.vacation.json` (list, show, add, update, rm, move).

use serde_json::{Value, json};

use crate::error::KhError;
use crate::formats::vacation::{
    self as v, Destination, DestinationPatch, DestinationStatus, SortBy, VacationDoc,
};
use crate::ops::travel::{check_path, resolve, utf8};
use crate::ops::{Ctx, Outcome};
use crate::store::Commit;

pub const SUFFIX: &str = ".vacation.json";

fn load(cx: &Ctx, path: &str) -> Result<VacationDoc, KhError> {
    check_path(path, SUFFIX)?;
    let f = cx
        .store
        .read(path)?
        .ok_or_else(|| KhError::NotFound(format!("{path}: no such file")))?;
    Ok(v::parse_vacation(f.text()?))
}

fn dest_id(doc: &VacationDoc, key: &str) -> Result<String, KhError> {
    let items: Vec<(&str, &str)> = doc
        .destinations
        .iter()
        .map(|d| (d.id.as_str(), d.name.as_str()))
        .collect();
    resolve(&items, key, "destination", true)
}

fn item(path: &str, n: usize, d: &Destination) -> Value {
    let mut o = serde_json::to_value(d).unwrap_or(Value::Null);
    o["kind"] = json!("destination");
    o["path"] = json!(path);
    o["n"] = json!(n);
    if let Some(l) = v::destination_maps_link(d) {
        o["mapsLink"] = json!(l);
    }
    o
}

/// Destinations in file order (position `n`), filtered by `status`, then sorted by `sort`.
pub fn list(
    cx: &Ctx,
    path: &str,
    status: Option<DestinationStatus>,
    sort: Option<SortBy>,
) -> Result<Vec<Value>, KhError> {
    let doc = load(cx, path)?;
    let numbered: Vec<(usize, Destination)> =
        doc.destinations.iter().cloned().enumerate().collect();
    let mut kept: Vec<(usize, Destination)> = numbered
        .into_iter()
        .filter(|(_, d)| status.is_none_or(|s| d.status == s))
        .collect();
    if let Some(by) = sort {
        let order =
            v::sort_destinations(&kept.iter().map(|(_, d)| d.clone()).collect::<Vec<_>>(), by);
        kept = order
            .into_iter()
            .filter_map(|d| kept.iter().find(|(_, k)| k.id == d.id).cloned())
            .collect();
    }
    Ok(kept.iter().map(|(i, d)| item(path, i + 1, d)).collect())
}

/// The header of the file: title, dates, budget, and the sum of the non-dropped prices.
pub fn show(cx: &Ctx, path: &str) -> Result<Value, KhError> {
    let doc = load(cx, path)?;
    let total: f64 = doc
        .destinations
        .iter()
        .filter(|d| d.status != DestinationStatus::Dropped)
        .filter_map(|d| d.price)
        .sum();
    let mut o = serde_json::to_value(&doc).unwrap_or(Value::Null);
    if let Some(m) = o.as_object_mut() {
        m.remove("destinations");
    }
    o["kind"] = json!("vacation");
    o["path"] = json!(path);
    o["destinations"] = json!(doc.destinations.len());
    o["priceTotal"] = json!(total);
    Ok(o)
}

fn check_patch(p: &DestinationPatch) -> Result<(), KhError> {
    if let Some(r) = p.rating
        && !(1..=5).contains(&r)
    {
        return Err(KhError::Invalid(format!("rating {r}: expected 1 to 5")));
    }
    if let Some(x) = p.price
        && !(x.is_finite() && x >= 0.0)
    {
        return Err(KhError::Invalid(format!(
            "price {x}: expected a number >= 0"
        )));
    }
    Ok(())
}

fn mutate(
    cx: &Ctx,
    path: &str,
    create: bool,
    message: String,
    f: &dyn Fn(VacationDoc) -> Result<VacationDoc, KhError>,
) -> Result<Commit, KhError> {
    check_path(path, SUFFIX)?;
    cx.store.edit(path, &message, &|old| {
        let doc = match old {
            Some(b) => {
                let text = utf8(b, path)?;
                if v::is_unreadable_vacation(&text) {
                    return Err(KhError::Invalid(format!(
                        "{path}: not valid JSON, not overwritten"
                    )));
                }
                v::parse_vacation(&text)
            }
            None if create => v::empty_vacation("Vacation"),
            None => return Err(KhError::NotFound(format!("{path}: no such file"))),
        };
        Ok(v::serialize_vacation(&f(doc)?).into_bytes())
    })
}

/// Adds a destination (creates the file with title "Vacation" when missing); `p` carries the
/// other fields.
pub fn add(cx: &Ctx, path: &str, name: &str, p: &DestinationPatch) -> Result<Outcome, KhError> {
    if name.trim().is_empty() {
        return Err(KhError::Usage("destination name is empty".into()));
    }
    check_patch(p)?;
    let id = crate::formats::travel::new_id();
    let msg = cx.message(format!("kh: vacation add {name}"));
    let c = mutate(cx, path, true, msg, &|doc| {
        let mut d = v::empty_destination();
        d.id = id.clone();
        let doc = v::add_destination(doc, d);
        let patch = DestinationPatch {
            name: Some(name.to_string()),
            ..p.clone()
        };
        Ok(v::update_destination(doc, &id, &patch))
    })?;
    Ok(Outcome::new("vacation.add")
        .committed(&c)
        .path(path)
        .id(id)
        .with("name", name))
}

pub fn update(cx: &Ctx, path: &str, dest: &str, p: &DestinationPatch) -> Result<Outcome, KhError> {
    check_patch(p)?;
    if p.name.as_deref().is_some_and(|n| n.trim().is_empty()) {
        return Err(KhError::Usage("destination name is empty".into()));
    }
    let msg = cx.message(format!("kh: vacation update {dest}"));
    let found = std::cell::RefCell::new(String::new());
    let c = mutate(cx, path, false, msg, &|doc| {
        let id = dest_id(&doc, dest)?;
        *found.borrow_mut() = id.clone();
        Ok(v::update_destination(doc, &id, p))
    })?;
    Ok(Outcome::new("vacation.update")
        .committed(&c)
        .path(path)
        .id(found.into_inner()))
}

pub fn rm(cx: &Ctx, path: &str, dest: &str) -> Result<Outcome, KhError> {
    let msg = cx.message(format!("kh: vacation rm {dest}"));
    let found = std::cell::RefCell::new(String::new());
    let c = mutate(cx, path, false, msg, &|doc| {
        let id = dest_id(&doc, dest)?;
        *found.borrow_mut() = id.clone();
        Ok(v::delete_destination(doc, &id))
    })?;
    Ok(Outcome::new("vacation.rm")
        .committed(&c)
        .path(path)
        .id(found.into_inner()))
}

/// Moves a destination by `delta` places (clamped to the list).
pub fn move_to(cx: &Ctx, path: &str, dest: &str, delta: i64) -> Result<Outcome, KhError> {
    let msg = cx.message(format!("kh: vacation move {dest}"));
    let found = std::cell::RefCell::new((String::new(), 0usize));
    let c = mutate(cx, path, false, msg, &|doc| {
        let id = dest_id(&doc, dest)?;
        let doc = v::move_destination(doc, &id, delta);
        let pos = doc
            .destinations
            .iter()
            .position(|d| d.id == id)
            .unwrap_or(0);
        *found.borrow_mut() = (id, pos + 1);
        Ok(doc)
    })?;
    let (id, pos) = found.into_inner();
    Ok(Outcome::new("vacation.move")
        .committed(&c)
        .path(path)
        .id(id)
        .with("position", pos))
}
