//! Port of REF formats `travel`: trips with typed steps (tolerant parse, serialize, mutators, costs).

use serde::{Serialize, Serializer};
use serde_json::Value;

pub const DEFAULT_CURRENCY: &str = "EUR";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CustomField {
    pub key: String,
    pub value: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StepType {
    General,
    Car,
    Rental,
    Flight,
    Train,
    Hotel,
}

impl StepType {
    pub const ALL: [StepType; 6] = [
        StepType::General,
        StepType::Car,
        StepType::Rental,
        StepType::Flight,
        StepType::Train,
        StepType::Hotel,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Car => "car",
            Self::Rental => "rental",
            Self::Flight => "flight",
            Self::Train => "train",
            Self::Hotel => "hotel",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.as_str() == s)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Car => "Car",
            Self::Rental => "Rental",
            Self::Flight => "Flight",
            Self::Train => "Train",
            Self::Hotel => "Hotel",
        }
    }

    /// Required string fields, in file order.
    fn required(self) -> &'static [&'static str] {
        match self {
            Self::General => &["title"],
            Self::Car => &["tollStart", "tollEnd"],
            Self::Rental | Self::Flight | Self::Train => &["from", "to", "start", "end", "ref"],
            Self::Hotel => &["from", "to", "ref"],
        }
    }

    fn optional(self) -> &'static [&'static str] {
        match self {
            Self::General => &["description"],
            Self::Car => &["tollRef"],
            _ => &[],
        }
    }

    pub fn has_cost(self) -> bool {
        self != Self::General
    }
}

/// A JS-style number: integral values without a fraction (`100`, not `100.0`).
pub(crate) fn ser_num<S: Serializer>(v: &f64, s: S) -> Result<S::Ok, S::Error> {
    if v.fract() == 0.0 && v.abs() < 9e15 {
        s.serialize_i64(*v as i64)
    } else {
        s.serialize_f64(*v)
    }
}

pub(crate) fn ser_opt_num<S: Serializer>(v: &Option<f64>, s: S) -> Result<S::Ok, S::Error> {
    match v {
        Some(v) => ser_num(v, s),
        None => s.serialize_none(),
    }
}

/// One step; fields that do not belong to the step's type stay `None` and are not written.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TravelStep {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: StepType,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(rename = "tollStart", skip_serializing_if = "Option::is_none")]
    pub toll_start: Option<String>,
    #[serde(rename = "tollEnd", skip_serializing_if = "Option::is_none")]
    pub toll_end: Option<String>,
    #[serde(rename = "tollRef", skip_serializing_if = "Option::is_none")]
    pub toll_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end: Option<String>,
    #[serde(rename = "ref", skip_serializing_if = "Option::is_none")]
    pub r#ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub website: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    #[serde(rename = "mapsUrl", skip_serializing_if = "Option::is_none")]
    pub maps_url: Option<String>,
    pub custom: Vec<CustomField>,
    #[serde(
        serialize_with = "ser_opt_num",
        skip_serializing_if = "Option::is_none"
    )]
    pub cost: Option<f64>,
}

impl TravelStep {
    fn field_mut(&mut self, key: &str) -> Option<&mut Option<String>> {
        Some(match key {
            "title" => &mut self.title,
            "description" => &mut self.description,
            "tollStart" => &mut self.toll_start,
            "tollEnd" => &mut self.toll_end,
            "tollRef" => &mut self.toll_ref,
            "from" => &mut self.from,
            "to" => &mut self.to,
            "start" => &mut self.start,
            "end" => &mut self.end,
            "ref" => &mut self.r#ref,
            "website" => &mut self.website,
            "address" => &mut self.address,
            "mapsUrl" => &mut self.maps_url,
            _ => return None,
        })
    }

    /// The keys `set_field` accepts for this step's type.
    pub fn settable(&self) -> Vec<&'static str> {
        let mut v: Vec<&'static str> = self.kind.required().to_vec();
        v.extend(self.kind.optional());
        v.extend(["website", "address", "mapsUrl"]);
        v
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Trip {
    pub id: String,
    pub title: String,
    pub custom: Vec<CustomField>,
    pub steps: Vec<TravelStep>,
    /// ISO date `YYYY-MM-DD`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub destination: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

impl Trip {
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Trip {
            id: id.into(),
            title: title.into(),
            custom: vec![],
            steps: vec![],
            start: None,
            end: None,
            destination: None,
            notes: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TravelDoc {
    pub version: u8,
    pub currency: String,
    pub trips: Vec<Trip>,
}

/// A random v4 UUID (`crypto.randomUUID()`).
pub fn new_id() -> String {
    let mut b = [0u8; 16];
    if getrandom::fill(&mut b).is_err() {
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        b.copy_from_slice(&n.to_le_bytes());
    }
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

/// `YYYY-MM-DD` shape (as the TS regex; calendar validity is the caller's concern).
pub fn is_iso_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b.iter().enumerate().all(|(i, c)| {
            if i == 4 || i == 7 {
                *c == b'-'
            } else {
                c.is_ascii_digit()
            }
        })
}

pub(crate) fn parse_custom(raw: Option<&Value>) -> Vec<CustomField> {
    raw.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|c| {
                    let key = c.as_object()?.get("key")?.as_str()?.to_string();
                    let value = c
                        .get("value")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    Some(CustomField { key, value })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn text(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(str::to_string)
}

pub(crate) fn non_empty(v: &Value, k: &str) -> Option<String> {
    text(v, k).filter(|x| !x.is_empty())
}

fn parse_step(raw: &Value) -> Option<TravelStep> {
    raw.as_object()?;
    let kind = StepType::parse(raw.get("type")?.as_str()?)?;
    let mut step = empty_step(kind, &non_empty(raw, "id").unwrap_or_else(new_id));
    for key in kind.required() {
        *step.field_mut(key)? = Some(text(raw, key)?);
    }
    for key in kind.optional().iter().chain(&["website"]) {
        if let Some(v) = text(raw, key) {
            *step.field_mut(key)? = Some(v);
        }
    }
    step.address = non_empty(raw, "address");
    step.maps_url = non_empty(raw, "mapsUrl");
    step.custom = parse_custom(raw.get("custom"));
    step.cost = kind.has_cost().then(|| {
        raw.get("cost")
            .and_then(Value::as_f64)
            .filter(|c| c.is_finite())
            .unwrap_or(0.0)
    });
    Some(step)
}

fn parse_trip(raw: &Value) -> Option<Trip> {
    raw.as_object()?;
    let mut t = Trip::new(
        non_empty(raw, "id").unwrap_or_else(new_id),
        text(raw, "title").unwrap_or_default(),
    );
    t.start = text(raw, "start").filter(|v| is_iso_date(v));
    t.end = text(raw, "end").filter(|v| is_iso_date(v));
    t.destination = text(raw, "destination");
    t.notes = text(raw, "notes");
    t.custom = parse_custom(raw.get("custom"));
    if let Some(a) = raw.get("steps").and_then(Value::as_array) {
        t.steps = a.iter().filter_map(parse_step).collect();
    }
    Some(t)
}

fn empty_doc() -> TravelDoc {
    TravelDoc {
        version: 1,
        currency: DEFAULT_CURRENCY.into(),
        trips: vec![],
    }
}

/// Tolerant: empty or invalid input yields an empty doc, bad steps are dropped.
pub fn parse_travel(content: &str) -> TravelDoc {
    let Ok(raw) = serde_json::from_str::<Value>(content) else {
        return empty_doc();
    };
    if !raw.is_object() {
        return empty_doc();
    }
    TravelDoc {
        version: 1,
        currency: non_empty(&raw, "currency").unwrap_or_else(|| DEFAULT_CURRENCY.into()),
        trips: raw
            .get("trips")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(parse_trip).collect())
            .unwrap_or_default(),
    }
}

pub fn serialize_travel(doc: &TravelDoc) -> String {
    let mut out = serde_json::to_string_pretty(doc).unwrap_or_default();
    out.push('\n');
    out
}

pub fn empty_step(kind: StepType, id: &str) -> TravelStep {
    let mut st = TravelStep {
        id: id.to_string(),
        kind,
        title: None,
        description: None,
        toll_start: None,
        toll_end: None,
        toll_ref: None,
        from: None,
        to: None,
        start: None,
        end: None,
        r#ref: None,
        website: None,
        address: None,
        maps_url: None,
        custom: vec![],
        cost: kind.has_cost().then_some(0.0),
    };
    for key in kind.required() {
        if let Some(f) = st.field_mut(key) {
            *f = Some(String::new());
        }
    }
    st
}

fn map_trip(mut doc: TravelDoc, trip_id: &str, f: impl FnOnce(&mut Trip)) -> TravelDoc {
    if let Some(t) = doc.trips.iter_mut().find(|t| t.id == trip_id) {
        f(t);
    }
    doc
}

pub fn add_trip(mut doc: TravelDoc, trip: Trip) -> TravelDoc {
    doc.trips.push(trip);
    doc
}

/// Changes to a trip. `Some("")` on an optional field clears it.
#[derive(Clone, Debug, Default)]
pub struct TripPatch {
    pub title: Option<String>,
    pub start: Option<String>,
    pub end: Option<String>,
    pub destination: Option<String>,
    pub notes: Option<String>,
    /// Upserted by key.
    pub custom_set: Vec<CustomField>,
    /// Removed by key.
    pub custom_rm: Vec<String>,
}

fn opt(v: &str) -> Option<String> {
    (!v.is_empty()).then(|| v.to_string())
}

pub(crate) fn patch_custom(list: &mut Vec<CustomField>, set: &[CustomField], rm: &[String]) {
    for c in set {
        match list.iter_mut().find(|x| x.key == c.key) {
            Some(x) => x.value = c.value.clone(),
            None => list.push(c.clone()),
        }
    }
    list.retain(|c| !rm.contains(&c.key));
}

pub fn update_trip(doc: TravelDoc, trip_id: &str, p: &TripPatch) -> TravelDoc {
    map_trip(doc, trip_id, |t| {
        if let Some(v) = &p.title {
            t.title = v.clone();
        }
        if let Some(v) = &p.start {
            t.start = opt(v);
        }
        if let Some(v) = &p.end {
            t.end = opt(v);
        }
        if let Some(v) = &p.destination {
            t.destination = opt(v);
        }
        if let Some(v) = &p.notes {
            t.notes = opt(v);
        }
        patch_custom(&mut t.custom, &p.custom_set, &p.custom_rm);
    })
}

pub fn delete_trip(mut doc: TravelDoc, trip_id: &str) -> TravelDoc {
    doc.trips.retain(|t| t.id != trip_id);
    doc
}

pub fn add_step(doc: TravelDoc, trip_id: &str, step: TravelStep) -> TravelDoc {
    map_trip(doc, trip_id, |t| t.steps.extend([step]))
}

/// Changes to a step. `set` holds `(key, text)` pairs; `id` and `type` are fixed and ignored.
#[derive(Clone, Debug, Default)]
pub struct StepPatch {
    pub set: Vec<(String, String)>,
    pub cost: Option<f64>,
    pub custom_set: Vec<CustomField>,
    pub custom_rm: Vec<String>,
}

/// Sets one text field of a step; an empty text clears an optional field. A key the step's
/// type does not have is an error.
pub fn set_field(step: &mut TravelStep, key: &str, value: &str) -> Result<(), String> {
    let required = step.kind.required().contains(&key);
    if !step.settable().contains(&key) {
        return Err(format!(
            "{key}: not a field of a {} step (fields: {})",
            step.kind.as_str(),
            step.settable().join(", ")
        ));
    }
    let slot = step.field_mut(key).ok_or_else(|| key.to_string())?;
    *slot = if required {
        Some(value.to_string())
    } else {
        opt(value)
    };
    Ok(())
}

pub fn update_step(doc: TravelDoc, trip_id: &str, step_id: &str, p: &StepPatch) -> TravelDoc {
    map_trip(doc, trip_id, |t| {
        if let Some(st) = t.steps.iter_mut().find(|s| s.id == step_id) {
            for (k, v) in &p.set {
                // id and type are fixed; keys the type lacks are skipped (ops validate first).
                let _ = set_field(st, k, v);
            }
            if st.kind.has_cost() && p.cost.is_some() {
                st.cost = p.cost;
            }
            patch_custom(&mut st.custom, &p.custom_set, &p.custom_rm);
        }
    })
}

pub fn delete_step(doc: TravelDoc, trip_id: &str, step_id: &str) -> TravelDoc {
    map_trip(doc, trip_id, |t| t.steps.retain(|s| s.id != step_id))
}

/// Swaps the step with its neighbour (`dir` -1 up, 1 down); at an edge nothing changes.
pub fn move_step(doc: TravelDoc, trip_id: &str, step_id: &str, dir: i32) -> TravelDoc {
    map_trip(doc, trip_id, |t| {
        let Some(i) = t.steps.iter().position(|s| s.id == step_id) else {
            return;
        };
        let j = i as i64 + i64::from(dir);
        if j < 0 || j >= t.steps.len() as i64 {
            return;
        }
        t.steps.swap(i, j as usize);
    })
}

pub fn trip_cost(trip: &Trip) -> f64 {
    trip.steps.iter().map(|s| s.cost.unwrap_or(0.0)).sum()
}

pub fn total_cost(doc: &TravelDoc) -> f64 {
    doc.trips.iter().map(trip_cost).sum()
}

/// By start ascending, undated last; stable.
pub fn sort_trips(trips: &[Trip]) -> Vec<Trip> {
    let mut v = trips.to_vec();
    v.sort_by(|a, b| match (&a.start, &b.start) {
        (None, None) => std::cmp::Ordering::Equal,
        (None, _) => std::cmp::Ordering::Greater,
        (_, None) => std::cmp::Ordering::Less,
        (Some(x), Some(y)) => x.cmp(y),
    });
    v
}

/// The trip running today, else the earliest one starting later. Undated trips never match.
pub fn next_trip(doc: &TravelDoc, today: &str) -> Option<Trip> {
    let dated: Vec<Trip> = sort_trips(&doc.trips)
        .into_iter()
        .filter(|t| t.start.is_some())
        .collect();
    let running = |t: &&Trip| {
        let start = t.start.as_deref().unwrap_or("");
        start <= today && today <= t.end.as_deref().unwrap_or(start)
    };
    dated
        .iter()
        .find(running)
        .or_else(|| {
            dated
                .iter()
                .find(|t| t.start.as_deref().unwrap_or("") > today)
        })
        .cloned()
}

/// `encodeURIComponent`.
fn encode_component(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Explicit mapsUrl wins; otherwise a Google Maps search for the address.
pub fn maps_link_of(maps_url: Option<&str>, address: Option<&str>) -> Option<String> {
    if let Some(u) = maps_url.filter(|u| !u.is_empty()) {
        return Some(u.to_string());
    }
    address.filter(|a| !a.is_empty()).map(|a| {
        format!(
            "https://www.google.com/maps/search/?api=1&query={}",
            encode_component(a)
        )
    })
}

pub fn maps_link(step: &TravelStep) -> Option<String> {
    maps_link_of(step.maps_url.as_deref(), step.address.as_deref())
}

/// `(key, label, "date" | "text")`: the editable text fields per step type.
pub fn step_fields(kind: StepType) -> &'static [(&'static str, &'static str, &'static str)] {
    match kind {
        StepType::General => &[
            ("title", "Title", "text"),
            ("description", "Description", "text"),
        ],
        StepType::Car => &[
            ("tollStart", "Toll from", "date"),
            ("tollEnd", "Toll until", "date"),
            ("tollRef", "Toll ref", "text"),
        ],
        StepType::Rental | StepType::Flight | StepType::Train => &[
            ("from", "From", "text"),
            ("to", "To", "text"),
            ("start", "Start", "text"),
            ("end", "End", "text"),
            ("ref", "Ref", "text"),
        ],
        StepType::Hotel => &[
            ("from", "Check-in", "date"),
            ("to", "Check-out", "date"),
            ("ref", "Ref", "text"),
        ],
    }
}

pub fn money(amount: f64, currency: &str) -> String {
    format!("{amount:.2} {currency}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn empty() -> TravelDoc {
        TravelDoc {
            version: 1,
            currency: "EUR".into(),
            trips: vec![],
        }
    }
    fn trip(id: &str, title: &str) -> Trip {
        Trip::new(id, title)
    }
    fn dated(id: &str, start: Option<&str>, end: Option<&str>) -> Trip {
        let mut t = Trip::new(id, id);
        t.start = start.map(Into::into);
        t.end = end.map(Into::into);
        t
    }
    fn step_ids(d: &TravelDoc) -> Vec<String> {
        d.trips[0].steps.iter().map(|s| s.id.clone()).collect()
    }
    fn parse_step(step: serde_json::Value) -> Option<TravelStep> {
        let doc =
            parse_travel(&json!({"trips":[{"id":"t","title":"T","steps":[step]}]}).to_string());
        doc.trips[0].steps.first().cloned()
    }
    fn hotel() -> serde_json::Value {
        json!({"id":"h","type":"hotel","from":"a","to":"b","ref":"r"})
    }
    fn with(mut v: serde_json::Value, k: &str, x: serde_json::Value) -> serde_json::Value {
        v[k] = x;
        v
    }

    #[test]
    fn parse_empty_or_invalid_gives_empty_doc() {
        assert_eq!(parse_travel(""), empty());
        assert_eq!(parse_travel("{bad"), empty());
        assert_eq!(parse_travel("[]"), empty());
    }

    #[test]
    fn parse_drops_bad_steps_coerces_cost_keeps_website() {
        let doc = parse_travel(
            &json!({"version":1,"currency":"USD","trips":[{"id":"t","title":"T","steps":[
                {"id":"a","type":"boat"},
                {"id":"b","type":"flight","to":"X","start":"","end":"","ref":""},
                {"id":"c","type":"hotel","from":"a","to":"b","ref":"r","website":"w"}]}]})
            .to_string(),
        );
        assert_eq!(doc.currency, "USD");
        let mut want = empty_step(StepType::Hotel, "c");
        want.from = Some("a".into());
        want.to = Some("b".into());
        want.r#ref = Some("r".into());
        want.website = Some("w".into());
        assert_eq!(doc.trips[0].steps, vec![want]);
    }

    #[test]
    fn round_trips_and_serializes_two_spaces_trailing_newline() {
        let mut t = trip("t1", "Rome");
        t.start = Some("2026-05-01".into());
        t.destination = Some("IT".into());
        let doc = add_trip(empty(), t);
        let mut car = empty_step(StepType::Car, "s1");
        car.toll_ref = Some("x".into());
        let doc = add_step(doc, "t1", car);
        let text = serialize_travel(&doc);
        assert!(text.ends_with('\n'));
        assert!(text.contains("\n  \"version\": 1"));
        assert_eq!(parse_travel(&text), doc);
    }

    #[test]
    fn serialize_is_byte_exact() {
        let doc = add_step(add_trip(empty(), trip("t", "T")), "t", {
            let mut s = empty_step(StepType::Hotel, "h");
            s.cost = Some(100.0);
            s
        });
        let want = "{\n  \"version\": 1,\n  \"currency\": \"EUR\",\n  \"trips\": [\n    {\n      \"id\": \"t\",\n      \"title\": \"T\",\n      \"custom\": [],\n      \"steps\": [\n        {\n          \"id\": \"h\",\n          \"type\": \"hotel\",\n          \"from\": \"\",\n          \"to\": \"\",\n          \"ref\": \"\",\n          \"custom\": [],\n          \"cost\": 100\n        }\n      ]\n    }\n  ]\n}\n";
        assert_eq!(serialize_travel(&doc), want);
    }

    #[test]
    fn empty_step_per_type() {
        for (ty, keys) in [
            (StepType::General, vec!["title"]),
            (StepType::Car, vec!["tollStart", "tollEnd", "cost"]),
            (
                StepType::Rental,
                vec!["from", "to", "start", "end", "ref", "cost"],
            ),
            (
                StepType::Flight,
                vec!["from", "to", "start", "end", "ref", "cost"],
            ),
            (
                StepType::Train,
                vec!["from", "to", "start", "end", "ref", "cost"],
            ),
            (StepType::Hotel, vec!["from", "to", "ref", "cost"]),
        ] {
            let v = serde_json::to_value(empty_step(ty, "s1")).unwrap();
            let mut got: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
            got.sort();
            let mut want = vec!["id", "type", "custom"];
            want.extend(keys.iter().copied());
            want.sort();
            assert_eq!(got, want, "{ty:?}");
            assert_eq!(v["id"], "s1");
            assert_eq!(v["type"], ty.as_str());
            assert_eq!(v["custom"], json!([]));
        }
    }

    #[test]
    fn trips_add_update_delete() {
        let base = add_trip(add_trip(empty(), trip("a", "A")), trip("b", "B"));
        let ids = |d: &TravelDoc| d.trips.iter().map(|t| t.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&base), ["a", "b"]);
        let up = update_trip(
            base.clone(),
            "a",
            &TripPatch {
                title: Some("A2".into()),
                custom_set: vec![CustomField {
                    key: "k".into(),
                    value: "v".into(),
                }],
                ..TripPatch::default()
            },
        );
        assert_eq!(up.trips[0].title, "A2");
        assert_eq!(up.trips[0].custom.len(), 1);
        assert_eq!(base.trips[0].title, "A");
        assert_eq!(ids(&delete_trip(base, "a")), ["b"]);
    }

    #[test]
    fn steps_add_update_delete_move() {
        let base = add_trip(empty(), trip("a", "A"));
        let doc = add_step(base, "a", empty_step(StepType::Flight, "s1"));
        let doc = add_step(doc, "a", empty_step(StepType::Hotel, "s2"));
        let doc = update_step(
            doc,
            "a",
            "s1",
            &StepPatch {
                cost: Some(50.0),
                set: vec![("type".into(), "hotel".into()), ("id".into(), "zz".into())],
                ..StepPatch::default()
            },
        );
        let s = &doc.trips[0].steps[0];
        assert_eq!(
            (s.id.as_str(), s.kind, s.cost),
            ("s1", StepType::Flight, Some(50.0))
        );
        assert_eq!(
            step_ids(&move_step(doc.clone(), "a", "s1", -1)),
            ["s1", "s2"]
        );
        assert_eq!(
            step_ids(&move_step(doc.clone(), "a", "s2", 1)),
            ["s1", "s2"]
        );
        assert_eq!(
            step_ids(&move_step(doc.clone(), "a", "s1", 1)),
            ["s2", "s1"]
        );
        assert_eq!(step_ids(&delete_step(doc, "a", "s1")), ["s2"]);
    }

    #[test]
    fn costs_sum_per_trip_and_doc() {
        let mut doc = add_trip(add_trip(empty(), trip("a", "A")), trip("b", "B"));
        doc = add_step(doc, "a", empty_step(StepType::General, "g"));
        let mut h = empty_step(StepType::Hotel, "h");
        h.cost = Some(100.0);
        doc = add_step(doc, "a", h);
        let mut t = empty_step(StepType::Train, "t");
        t.cost = Some(25.5);
        doc = add_step(doc, "b", t);
        assert_eq!(trip_cost(&doc.trips[0]), 100.0);
        assert_eq!(total_cost(&doc), 125.5);
    }

    fn next_doc() -> TravelDoc {
        let mut d = empty();
        for t in [
            dated("none", None, None),
            dated("later", Some("2026-08-01"), Some("2026-08-05")),
            dated("soon", Some("2026-06-01"), None),
            dated("now", Some("2026-05-08"), Some("2026-05-12")),
            dated("past", Some("2026-01-01"), Some("2026-01-05")),
        ] {
            d = add_trip(d, t);
        }
        d
    }

    #[test]
    fn next_trip_prefers_current_else_earliest_future() {
        let d = next_doc();
        assert_eq!(next_trip(&d, "2026-05-10").unwrap().id, "now");
        assert_eq!(next_trip(&d, "2026-05-20").unwrap().id, "soon");
        assert!(next_trip(&d, "2026-09-01").is_none());
        assert!(next_trip(&add_trip(empty(), trip("x", "x")), "2026-01-01").is_none());
    }

    #[test]
    fn sort_trips_undated_last() {
        let ids: Vec<String> = sort_trips(&next_doc().trips)
            .into_iter()
            .map(|t| t.id)
            .collect();
        assert_eq!(ids, ["past", "now", "soon", "later", "none"]);
    }

    #[test]
    fn custom_defaults_and_filters() {
        assert!(parse_step(hotel()).unwrap().custom.is_empty());
        assert!(
            parse_step(with(hotel(), "custom", json!("x")))
                .unwrap()
                .custom
                .is_empty()
        );
        let s = parse_step(with(
            hotel(),
            "custom",
            json!([{"key":"Seat","value":"1A"},{"value":"no key"},5]),
        ))
        .unwrap();
        assert_eq!(
            s.custom,
            vec![CustomField {
                key: "Seat".into(),
                value: "1A".into()
            }]
        );
    }

    #[test]
    fn address_and_maps_url_only_when_non_empty_strings() {
        let s = parse_step(with(
            with(hotel(), "address", json!("Via 1")),
            "mapsUrl",
            json!("https://m"),
        ))
        .unwrap();
        assert_eq!(s.address.as_deref(), Some("Via 1"));
        assert_eq!(s.maps_url.as_deref(), Some("https://m"));
        let s = parse_step(with(
            with(hotel(), "address", json!("")),
            "mapsUrl",
            json!(3),
        ))
        .unwrap();
        assert_eq!((s.address, s.maps_url), (None, None));
    }

    #[test]
    fn v2_fields_round_trip() {
        let mut s = empty_step(StepType::Hotel, "s1");
        s.address = Some("Via 1".into());
        s.maps_url = Some("https://m".into());
        s.custom = vec![CustomField {
            key: "k".into(),
            value: "v".into(),
        }];
        let doc = add_step(add_trip(empty(), trip("t1", "R")), "t1", s);
        assert_eq!(parse_travel(&serialize_travel(&doc)), doc);
    }

    #[test]
    fn update_step_patches_address_maps_custom_not_id_type() {
        let doc = add_step(
            add_trip(empty(), trip("t1", "R")),
            "t1",
            empty_step(StepType::Hotel, "s1"),
        );
        let doc = update_step(
            doc,
            "t1",
            "s1",
            &StepPatch {
                set: vec![
                    ("address".into(), "A".into()),
                    ("mapsUrl".into(), "U".into()),
                    ("id".into(), "x".into()),
                    ("type".into(), "car".into()),
                ],
                custom_set: vec![CustomField {
                    key: "k".into(),
                    value: "v".into(),
                }],
                ..StepPatch::default()
            },
        );
        let s = &doc.trips[0].steps[0];
        assert_eq!((s.id.as_str(), s.kind), ("s1", StepType::Hotel));
        assert_eq!(s.address.as_deref(), Some("A"));
        assert_eq!(s.maps_url.as_deref(), Some("U"));
        assert_eq!(s.custom.len(), 1);
    }

    #[test]
    fn maps_link_cases() {
        let mut s = empty_step(StepType::Hotel, "s");
        assert_eq!(maps_link(&s), None);
        s.address = Some("Via Roma 1, Rome".into());
        assert_eq!(
            maps_link(&s).unwrap(),
            "https://www.google.com/maps/search/?api=1&query=Via%20Roma%201%2C%20Rome"
        );
        s.maps_url = Some("https://m".into());
        assert_eq!(maps_link(&s).unwrap(), "https://m");
    }

    #[test]
    fn step_metadata() {
        for ty in StepType::ALL {
            let v = serde_json::to_value(empty_step(ty, "x")).unwrap();
            for (key, _, _) in step_fields(ty) {
                if *key == "tollRef" || *key == "description" {
                    continue;
                }
                assert!(v.get(*key).is_some(), "{ty:?}.{key}");
            }
            assert!(!ty.label().is_empty());
        }
        assert_eq!(money(12.5, "EUR"), "12.50 EUR");
    }

    #[test]
    fn set_field_rejects_unknown_key() {
        let mut s = empty_step(StepType::Car, "s");
        assert!(set_field(&mut s, "tollStart", "2026-01-01").is_ok());
        assert_eq!(s.toll_start.as_deref(), Some("2026-01-01"));
        assert!(set_field(&mut s, "from", "x").is_err());
    }
}
