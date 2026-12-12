//! Port of REF formats `vacation`: a trip-planning doc of ranked destinations (tolerant parse, mutators, sort).

use serde::Serialize;
use serde_json::Value;

use super::travel::{
    CustomField, is_iso_date, maps_link_of, new_id, non_empty, parse_custom, patch_custom,
    ser_opt_num, text,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DestinationStatus {
    Idea,
    Shortlist,
    Booked,
    Dropped,
}

impl DestinationStatus {
    pub const ALL: [DestinationStatus; 4] = [
        DestinationStatus::Idea,
        DestinationStatus::Shortlist,
        DestinationStatus::Booked,
        DestinationStatus::Dropped,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idea => "idea",
            Self::Shortlist => "shortlist",
            Self::Booked => "booked",
            Self::Dropped => "dropped",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.as_str() == s)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Destination {
    pub id: String,
    pub name: String,
    pub status: DestinationStatus,
    pub custom: Vec<CustomField>,
    /// Integer 1-5.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rating: Option<u8>,
    #[serde(
        serialize_with = "ser_opt_num",
        skip_serializing_if = "Option::is_none"
    )]
    pub price: Option<f64>,
    /// Free text, e.g. "5 nights".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub website: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    #[serde(rename = "mapsUrl", skip_serializing_if = "Option::is_none")]
    pub maps_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

/// Field order as the TS parser builds the object (`from`..`notes` after `destinations`).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct VacationDoc {
    pub version: u8,
    pub title: String,
    pub currency: String,
    pub custom: Vec<CustomField>,
    pub destinations: Vec<Destination>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    #[serde(
        serialize_with = "ser_opt_num",
        skip_serializing_if = "Option::is_none"
    )]
    pub budget: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub travelers: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

pub fn empty_vacation(title: &str) -> VacationDoc {
    VacationDoc {
        version: 1,
        title: title.into(),
        currency: "EUR".into(),
        custom: vec![],
        destinations: vec![],
        from: None,
        to: None,
        budget: None,
        travelers: None,
        notes: None,
    }
}

pub fn empty_destination() -> Destination {
    Destination {
        id: new_id(),
        name: String::new(),
        status: DestinationStatus::Idea,
        custom: vec![],
        rating: None,
        price: None,
        duration: None,
        website: None,
        address: None,
        maps_url: None,
        notes: None,
    }
}

/// A finite number >= 0.
fn amount(v: Option<&Value>) -> Option<f64> {
    v.and_then(Value::as_f64)
        .filter(|n| n.is_finite() && *n >= 0.0)
}

/// A JSON number with no fraction (JS `Number.isInteger`).
fn integer(v: Option<&Value>) -> Option<i64> {
    let n = v?.as_f64()?;
    (n.is_finite() && n.fract() == 0.0 && n.abs() < 9e15).then_some(n as i64)
}

fn parse_destination(raw: &Value) -> Option<Destination> {
    raw.as_object()?;
    let name = non_empty(raw, "name")?;
    let mut d = empty_destination();
    d.id = non_empty(raw, "id").unwrap_or_else(new_id);
    d.name = name;
    d.status = raw
        .get("status")
        .and_then(Value::as_str)
        .and_then(DestinationStatus::parse)
        .unwrap_or(DestinationStatus::Idea);
    d.custom = parse_custom(raw.get("custom"));
    d.rating = integer(raw.get("rating"))
        .filter(|r| (1..=5).contains(r))
        .map(|r| r as u8);
    d.price = amount(raw.get("price"));
    d.duration = text(raw, "duration");
    d.website = text(raw, "website");
    d.address = text(raw, "address");
    d.maps_url = text(raw, "mapsUrl");
    d.notes = text(raw, "notes");
    Some(d)
}

/// Tolerant: never fails; keeps every valid destination and drops garbage fields.
pub fn parse_vacation(content: &str) -> VacationDoc {
    let Ok(raw) = serde_json::from_str::<Value>(content) else {
        return empty_vacation("");
    };
    if !raw.is_object() {
        return empty_vacation("");
    }
    let mut doc = empty_vacation(&text(&raw, "title").unwrap_or_default());
    doc.currency = non_empty(&raw, "currency").unwrap_or_else(|| "EUR".into());
    doc.from = text(&raw, "from").filter(|v| is_iso_date(v));
    doc.to = text(&raw, "to").filter(|v| is_iso_date(v));
    doc.budget = amount(raw.get("budget"));
    doc.travelers = integer(raw.get("travelers"))
        .filter(|n| *n >= 1)
        .and_then(|n| u32::try_from(n).ok());
    doc.notes = text(&raw, "notes");
    doc.custom = parse_custom(raw.get("custom"));
    if let Some(a) = raw.get("destinations").and_then(Value::as_array) {
        doc.destinations = a.iter().filter_map(parse_destination).collect();
    }
    doc
}

/// Form text to a non-negative amount; empty or invalid text is `None`.
pub fn to_amount(v: &str) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.parse::<f64>().ok().filter(|n| n.is_finite() && *n >= 0.0)
}

/// Non-blank text that is not JSON parses to an empty doc, so a save would overwrite it.
pub fn is_unreadable_vacation(content: &str) -> bool {
    !content.trim().is_empty()
        && !matches!(serde_json::from_str::<Value>(content), Ok(Value::Object(_)))
}

/// No trailing newline (as the TS `JSON.stringify(doc, null, 2)`).
pub fn serialize_vacation(doc: &VacationDoc) -> String {
    serde_json::to_string_pretty(doc).unwrap_or_default()
}

pub fn add_destination(mut doc: VacationDoc, d: Destination) -> VacationDoc {
    doc.destinations.extend([d]);
    doc
}

/// Changes to a destination. `Some("")` on an optional text clears it.
#[derive(Clone, Debug, Default)]
pub struct DestinationPatch {
    pub name: Option<String>,
    pub status: Option<DestinationStatus>,
    /// 1-5; `Some(None)` is not expressible: use `clear_rating`.
    pub rating: Option<u8>,
    pub clear_rating: bool,
    pub price: Option<f64>,
    pub clear_price: bool,
    pub duration: Option<String>,
    pub website: Option<String>,
    pub address: Option<String>,
    pub maps_url: Option<String>,
    pub notes: Option<String>,
    pub custom_set: Vec<CustomField>,
    pub custom_rm: Vec<String>,
}

fn opt(v: &Option<String>, cur: &mut Option<String>) {
    if let Some(v) = v {
        *cur = (!v.is_empty()).then(|| v.clone());
    }
}

pub fn update_destination(mut doc: VacationDoc, id: &str, p: &DestinationPatch) -> VacationDoc {
    if let Some(d) = doc.destinations.iter_mut().find(|d| d.id == id) {
        if let Some(v) = &p.name {
            d.name = v.clone();
        }
        if let Some(v) = p.status {
            d.status = v;
        }
        if p.clear_rating {
            d.rating = None;
        }
        if p.rating.is_some() {
            d.rating = p.rating;
        }
        if p.clear_price {
            d.price = None;
        }
        if p.price.is_some() {
            d.price = p.price;
        }
        opt(&p.duration, &mut d.duration);
        opt(&p.website, &mut d.website);
        opt(&p.address, &mut d.address);
        opt(&p.maps_url, &mut d.maps_url);
        opt(&p.notes, &mut d.notes);
        patch_custom(&mut d.custom, &p.custom_set, &p.custom_rm);
    }
    doc
}

pub fn delete_destination(mut doc: VacationDoc, id: &str) -> VacationDoc {
    doc.destinations.retain(|d| d.id != id);
    doc
}

/// Moves by `delta` places, clamped to the list; unknown id or no movement = unchanged.
pub fn move_destination(mut doc: VacationDoc, id: &str, delta: i64) -> VacationDoc {
    let Some(from) = doc.destinations.iter().position(|d| d.id == id) else {
        return doc;
    };
    let last = doc.destinations.len() as i64 - 1;
    let to = (from as i64).saturating_add(delta).clamp(0, last) as usize;
    if to != from {
        let item = doc.destinations.remove(from);
        doc.destinations.insert(to, item);
    }
    doc
}

pub fn filter_destinations(
    list: &[Destination],
    status: Option<DestinationStatus>,
) -> Vec<Destination> {
    list.iter()
        .filter(|d| status.is_none_or(|s| d.status == s))
        .cloned()
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortBy {
    Price,
    Rating,
    Name,
}

/// Price ascending, rating descending, name alphabetical (case-insensitive); missing values
/// last; stable.
pub fn sort_destinations(list: &[Destination], by: SortBy) -> Vec<Destination> {
    use std::cmp::Ordering;
    let mut out = list.to_vec();
    match by {
        SortBy::Name => out.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.name.cmp(&b.name))
        }),
        SortBy::Price | SortBy::Rating => {
            let key = |d: &Destination| match by {
                SortBy::Price => d.price,
                _ => d.rating.map(f64::from),
            };
            let dir = if by == SortBy::Price { 1.0 } else { -1.0 };
            out.sort_by(|a, b| match (key(a), key(b)) {
                (Some(x), Some(y)) => ((x - y) * dir).partial_cmp(&0.0).unwrap_or(Ordering::Equal),
                (None, None) => Ordering::Equal,
                (None, _) => Ordering::Greater,
                (_, None) => Ordering::Less,
            });
        }
    }
    out
}

pub fn destination_maps_link(d: &Destination) -> Option<String> {
    maps_link_of(d.maps_url.as_deref(), d.address.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn dest(id: &str, name: &str) -> Destination {
        let mut d = empty_destination();
        d.id = id.into();
        d.name = name.into();
        d
    }
    fn parse_one(d: serde_json::Value) -> Vec<Destination> {
        parse_vacation(&json!({"version":1,"destinations":[d]}).to_string()).destinations
    }
    fn ids(d: &VacationDoc) -> Vec<String> {
        d.destinations.iter().map(|x| x.id.clone()).collect()
    }
    fn abc() -> VacationDoc {
        let mut a = dest("a", "B");
        a.price = Some(300.0);
        a.rating = Some(3);
        let mut b = dest("b", "A");
        b.price = Some(100.0);
        b.status = DestinationStatus::Dropped;
        let mut c = dest("c", "C");
        c.rating = Some(5);
        let mut doc = empty_vacation("");
        doc.destinations = vec![a, b, c];
        doc
    }

    #[test]
    fn empty_for_empty_invalid_or_non_object() {
        for s in ["", "nope", "[]", "3", "null"] {
            assert_eq!(parse_vacation(s), empty_vacation(""), "{s}");
        }
    }

    #[test]
    fn defaults_currency_and_status() {
        assert_eq!(parse_vacation("{}").currency, "EUR");
        assert_eq!(
            parse_one(json!({"name":"A","status":"weird"}))[0].status,
            DestinationStatus::Idea
        );
    }

    #[test]
    fn drops_invalid_rating_and_price() {
        for r in [json!(0), json!(6), json!(2.5), json!("3")] {
            assert_eq!(parse_one(json!({"name":"A","rating":r}))[0].rating, None);
        }
        for p in [json!(-1), json!("5"), json!(null)] {
            assert_eq!(parse_one(json!({"name":"A","price":p}))[0].price, None);
        }
        let d = &parse_one(json!({"name":"A","rating":4,"price":0}))[0];
        assert_eq!((d.rating, d.price), (Some(4), Some(0.0)));
    }

    #[test]
    fn drops_nameless_generates_ids() {
        assert!(parse_one(json!({"name":""})).is_empty());
        let doc = parse_vacation(&json!({"destinations":[{"x":1},{"name":"Rome"},5]}).to_string());
        assert_eq!(doc.destinations.len(), 1);
        assert!(!doc.destinations[0].id.is_empty());
    }

    #[test]
    fn drops_invalid_iso_from_to() {
        let doc = parse_vacation(&json!({"from":"2027-07-01","to":"tomorrow"}).to_string());
        assert_eq!(doc.from.as_deref(), Some("2027-07-01"));
        assert_eq!(doc.to, None);
    }

    #[test]
    fn round_trips() {
        let mut doc = empty_vacation("Summer");
        doc.from = Some("2027-07-01".into());
        doc.budget = Some(2000.0);
        doc.travelers = Some(2);
        doc.notes = Some("n".into());
        doc.custom = vec![CustomField {
            key: "k".into(),
            value: "v".into(),
        }];
        let mut d = dest("d1", "Rome");
        d.rating = Some(5);
        d.price = Some(900.0);
        d.status = DestinationStatus::Shortlist;
        d.maps_url = Some("u".into());
        doc = add_destination(doc, d);
        assert_eq!(parse_vacation(&serialize_vacation(&doc)), doc);
    }

    #[test]
    fn serialize_is_byte_exact_without_trailing_newline() {
        let mut d = dest("a", "Rome");
        d.price = Some(900.0);
        let doc = add_destination(empty_vacation("Summer"), d);
        let want = "{\n  \"version\": 1,\n  \"title\": \"Summer\",\n  \"currency\": \"EUR\",\n  \"custom\": [],\n  \"destinations\": [\n    {\n      \"id\": \"a\",\n      \"name\": \"Rome\",\n      \"status\": \"idea\",\n      \"custom\": [],\n      \"price\": 900\n    }\n  ]\n}";
        assert_eq!(serialize_vacation(&doc), want);
    }

    #[test]
    fn statuses() {
        let all: Vec<&str> = DestinationStatus::ALL.iter().map(|s| s.as_str()).collect();
        assert_eq!(all, ["idea", "shortlist", "booked", "dropped"]);
    }

    #[test]
    fn immutable_add_update_delete() {
        let doc = abc();
        let d2 = update_destination(
            doc.clone(),
            "a",
            &DestinationPatch {
                name: Some("Z".into()),
                ..DestinationPatch::default()
            },
        );
        assert_eq!(d2.destinations[0].name, "Z");
        assert_eq!(doc.destinations[0].name, "B");
        assert_eq!(ids(&delete_destination(doc.clone(), "a")), ["b", "c"]);
        assert_eq!(add_destination(doc, dest("d", "D")).destinations.len(), 4);
    }

    #[test]
    fn moves_and_clamps() {
        let doc = abc();
        assert_eq!(ids(&move_destination(doc.clone(), "a", 1)), ["b", "a", "c"]);
        assert_eq!(move_destination(doc.clone(), "a", -1), doc);
        assert_eq!(ids(&move_destination(doc.clone(), "c", 5)), ["a", "b", "c"]);
        assert_eq!(ids(&move_destination(doc.clone(), "a", 9)), ["b", "c", "a"]);
    }

    #[test]
    fn filters() {
        let doc = abc();
        assert_eq!(filter_destinations(&doc.destinations, None).len(), 3);
        assert_eq!(
            filter_destinations(&doc.destinations, Some(DestinationStatus::Dropped)),
            vec![doc.destinations[1].clone()]
        );
    }

    #[test]
    fn sorts() {
        let doc = abc();
        let by = |s| {
            ids(&VacationDoc {
                destinations: sort_destinations(&doc.destinations, s),
                ..doc.clone()
            })
        };
        assert_eq!(by(SortBy::Price), ["b", "a", "c"]);
        assert_eq!(by(SortBy::Rating), ["c", "a", "b"]);
        assert_eq!(by(SortBy::Name), ["b", "a", "c"]);
    }

    #[test]
    fn maps_link() {
        let mut d = dest("x", "x");
        assert_eq!(destination_maps_link(&d), None);
        d.address = Some("a b".into());
        assert_eq!(
            destination_maps_link(&d).unwrap(),
            "https://www.google.com/maps/search/?api=1&query=a%20b"
        );
        d.maps_url = Some("u".into());
        assert_eq!(destination_maps_link(&d).unwrap(), "u");
    }

    #[test]
    fn travelers_only_integer_at_least_one() {
        let t = |v| parse_vacation(&json!({"travelers": v}).to_string()).travelers;
        for v in [json!(0), json!(1.5), json!(-1), json!("2")] {
            assert_eq!(t(v), None);
        }
        assert_eq!(t(json!(3)), Some(3));
    }

    #[test]
    fn to_amount_rejects_empty_negative_non_numeric() {
        assert_eq!(["", "-1", "x"].map(to_amount), [None, None, None]);
        assert_eq!([to_amount("0"), to_amount("12.5")], [Some(0.0), Some(12.5)]);
    }

    #[test]
    fn unreadable_flags_non_blank_invalid_json() {
        assert!(is_unreadable_vacation("{oops"));
        for s in ["", "  \n", "{}", &serialize_vacation(&empty_vacation(""))] {
            assert!(!is_unreadable_vacation(s), "{s:?}");
        }
    }
}
