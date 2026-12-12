//! Small field readers shared by the validators (REF formats/business/validate-kit.ts): each
//! pushes to `issues` and returns the value, or `None` when invalid.
//!
//! Records are read from `serde_json::Value` (YAML and JSONL both land there); readers return
//! `Value`s so a validator can assemble the cleaned record and deserialize it.
//!
//! Owner: T4.5 (docs/plans/palette-3-plan.md).

use serde_json::{Map, Value};

use super::ids::{is_slug, is_ulid};
use super::money::parse_decimal;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub path: String,
    pub message: String,
    pub line: Option<usize>,
}

impl Issue {
    pub fn new(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            message: message.into(),
            line: None,
        }
    }
}

/// `{ ok: true, value } | { ok: false, issues }` of the TS original.
pub type Res<T> = Result<T, Vec<Issue>>;

/// What a reader is: raw value, path, issue sink.
pub trait Reader: Fn(&Value, &str, &mut Vec<Issue>) -> Option<Value> {}
impl<F: Fn(&Value, &str, &mut Vec<Issue>) -> Option<Value>> Reader for F {}

/// JS `String.prototype.trim` whitespace (Rust's set, plus U+FEFF, minus U+0085).
pub fn is_js_space(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

/// JS `trim()`.
pub fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

const MAX_SAFE: i64 = 9_007_199_254_740_991;

fn describe(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Array(_) => "a list",
        Value::String(_) => "string",
        Value::Number(_) => "number",
        Value::Bool(_) => "boolean",
        Value::Object(_) => "object",
    }
}

/// The text JS gives a number (`19`, `7.5`).
fn number_text(v: &Value) -> String {
    match v.as_f64() {
        Some(f) if f.fract() == 0.0 && f.abs() < 1e21 && v.as_i64().is_none() => {
            format!("{}", f as i128)
        }
        _ => v.to_string(),
    }
}

pub fn fail(issues: &mut Vec<Issue>, path: &str, message: &str) -> Option<Value> {
    issues.push(Issue::new(path, format!("{path}: {message}")));
    None
}

/// Reports every key outside `known` as `unknown key "<k>"`. Keys are visited alphabetically
/// (serde_json's map order), not in document order.
pub fn obj<'a>(
    raw: &'a Value,
    path: &str,
    known: &[&str],
    issues: &mut Vec<Issue>,
) -> Option<&'a Map<String, Value>> {
    let Some(record) = raw.as_object() else {
        fail(
            issues,
            path,
            &format!("expected a mapping, got {}", describe(raw)),
        );
        return None;
    };
    for key in record.keys() {
        if !known.contains(&key.as_str()) {
            let p = if path.is_empty() {
                key.clone()
            } else {
                format!("{path}.{key}")
            };
            issues.push(Issue::new(p, format!("unknown key \"{key}\"")));
        }
    }
    Some(record)
}

pub fn str_(raw: &Value, path: &str, issues: &mut Vec<Issue>) -> Option<Value> {
    match raw {
        Value::String(s) if !s.is_empty() => Some(raw.clone()),
        Value::Number(_) => fail(
            issues,
            path,
            &format!("quote it, e.g. \"{}\"", number_text(raw)),
        ),
        _ => fail(issues, path, "expected a non-empty string"),
    }
}

pub fn opt_str(raw: &Value, path: &str, issues: &mut Vec<Issue>) -> Option<Value> {
    match raw {
        Value::Null => None,
        Value::String(_) => Some(raw.clone()),
        _ => fail(issues, path, "expected a string"),
    }
}

/// The value as a JS safe integer (a float with no fraction counts, as `2.0` does in JS).
pub fn safe_int(raw: &Value) -> Option<i64> {
    let n = match raw {
        Value::Number(n) => n.as_i64().or_else(|| {
            let f = n.as_f64()?;
            (f.fract() == 0.0 && f.abs() <= MAX_SAFE as f64).then_some(f as i64)
        })?,
        _ => return None,
    };
    (-MAX_SAFE..=MAX_SAFE).contains(&n).then_some(n)
}

pub fn int(raw: &Value, path: &str, issues: &mut Vec<Issue>) -> Option<Value> {
    match safe_int(raw) {
        Some(n) => Some(Value::from(n)),
        None => fail(issues, path, "expected an integer"),
    }
}

/// Decimals are strings, so a YAML number is an error rather than a silent float.
pub fn decimal_str(raw: &Value, path: &str, issues: &mut Vec<Issue>) -> Option<Value> {
    if raw.is_number() {
        return fail(
            issues,
            path,
            &format!("quote it, e.g. \"{}\"", number_text(raw)),
        );
    }
    if let Value::String(s) = raw
        && parse_decimal(s).is_some()
    {
        return Some(raw.clone());
    }
    fail(issues, path, "expected a decimal string such as \"7.5\"")
}

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// `YYYY-MM-DD` naming a real calendar day.
pub fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 10
        || b[4] != b'-'
        || b[7] != b'-'
        || !b
            .iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
    {
        return false;
    }
    let (y, m, d) = (
        s[..4].parse::<u32>().unwrap_or(0),
        s[5..7].parse::<u32>().unwrap_or(0),
        s[8..].parse::<u32>().unwrap_or(0),
    );
    (1..=12).contains(&m) && (1..=days_in_month(y, m)).contains(&d)
}

pub fn date(raw: &Value, path: &str, issues: &mut Vec<Issue>) -> Option<Value> {
    if let Value::String(s) = raw
        && is_date(s)
    {
        return Some(raw.clone());
    }
    fail(issues, path, "expected a date as YYYY-MM-DD")
}

/// `one_of(&[...])` as a reader.
pub fn one_of(values: &'static [&'static str]) -> impl Reader {
    move |raw: &Value, path: &str, issues: &mut Vec<Issue>| match raw {
        Value::String(s) if values.contains(&s.as_str()) => Some(raw.clone()),
        _ => fail(
            issues,
            path,
            &format!("expected one of {}", values.join(", ")),
        ),
    }
}

pub fn slug(raw: &Value, path: &str, issues: &mut Vec<Issue>) -> Option<Value> {
    match raw {
        Value::String(s) if is_slug(s) => Some(raw.clone()),
        _ => fail(
            issues,
            path,
            "expected a slug: lowercase letters, digits and dashes, 2-40 characters",
        ),
    }
}

pub fn ulid_field(raw: &Value, path: &str, issues: &mut Vec<Issue>) -> Option<Value> {
    match raw {
        Value::String(s) if is_ulid(s) => Some(raw.clone()),
        _ => fail(issues, path, "expected a ULID"),
    }
}

pub fn arr<'a>(raw: &'a Value, path: &str, issues: &mut Vec<Issue>) -> Option<&'a Vec<Value>> {
    match raw {
        Value::Array(a) => Some(a),
        _ => {
            fail(
                issues,
                path,
                &format!("expected a list, got {}", describe(raw)),
            );
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn run(read: impl Reader, raw: Value) -> (Option<Value>, Vec<Issue>) {
        let mut issues = Vec::new();
        let v = read(&raw, "p", &mut issues);
        (v, issues)
    }

    fn msgs(issues: &[Issue]) -> Vec<&str> {
        issues.iter().map(|i| i.message.as_str()).collect()
    }

    #[test]
    fn str_wants_a_non_empty_string_and_asks_to_quote_numbers() {
        assert_eq!(run(str_, json!("x")).0, Some(json!("x")));
        assert_eq!(
            msgs(&run(str_, json!("")).1),
            ["p: expected a non-empty string"]
        );
        assert_eq!(msgs(&run(str_, json!(19)).1), ["p: quote it, e.g. \"19\""]);
        assert_eq!(
            msgs(&run(str_, json!(7.5)).1),
            ["p: quote it, e.g. \"7.5\""]
        );
    }

    #[test]
    fn opt_str_treats_null_as_absent() {
        assert_eq!(run(opt_str, json!(null)), (None, vec![]));
        assert_eq!(run(opt_str, json!("")).0, Some(json!("")));
        assert_eq!(msgs(&run(opt_str, json!(1)).1), ["p: expected a string"]);
    }

    #[test]
    fn int_wants_a_safe_integer() {
        assert_eq!(run(int, json!(5)).0, Some(json!(5)));
        assert_eq!(run(int, json!(2.0)).0, Some(json!(2)));
        for bad in [
            json!(1.5),
            json!("5"),
            json!(9_007_199_254_740_992_i64),
            json!(null),
        ] {
            assert_eq!(msgs(&run(int, bad).1), ["p: expected an integer"]);
        }
    }

    #[test]
    fn decimal_str_wants_a_quoted_decimal() {
        assert_eq!(run(decimal_str, json!("7.5")).0, Some(json!("7.5")));
        assert_eq!(
            msgs(&run(decimal_str, json!(19)).1),
            ["p: quote it, e.g. \"19\""]
        );
        assert_eq!(
            msgs(&run(decimal_str, json!("1e3")).1),
            ["p: expected a decimal string such as \"7.5\""]
        );
    }

    #[test]
    fn date_wants_a_real_calendar_day() {
        for ok in ["2026-10-26", "2024-02-29", "0000-01-01"] {
            assert_eq!(run(date, json!(ok)).0, Some(json!(ok)), "{ok}");
        }
        for bad in [
            "2026-02-30",
            "2025-02-29",
            "2026-13-01",
            "2026-1-01",
            "soon",
            "2026-10-26T00:00",
        ] {
            assert_eq!(
                msgs(&run(date, json!(bad)).1),
                ["p: expected a date as YYYY-MM-DD"],
                "{bad}"
            );
        }
        assert!(run(date, json!(20261026)).0.is_none());
    }

    #[test]
    fn one_of_slug_ulid_and_arr() {
        assert_eq!(run(one_of(&["a", "b"]), json!("a")).0, Some(json!("a")));
        assert_eq!(
            msgs(&run(one_of(&["a", "b"]), json!("c")).1),
            ["p: expected one of a, b"]
        );
        assert!(run(slug, json!("acme")).0.is_some());
        assert_eq!(
            msgs(&run(slug, json!("A")).1),
            ["p: expected a slug: lowercase letters, digits and dashes, 2-40 characters"]
        );
        assert!(
            run(ulid_field, json!("01ARZ3NDEKTSV4RRFFQ69G5FAV"))
                .0
                .is_some()
        );
        assert_eq!(msgs(&run(ulid_field, json!("x")).1), ["p: expected a ULID"]);
        let mut issues = Vec::new();
        assert!(arr(&json!([1]), "p", &mut issues).is_some());
        assert!(arr(&json!(null), "p", &mut issues).is_none());
        assert!(arr(&json!({}), "q", &mut issues).is_none());
        assert_eq!(
            msgs(&issues),
            [
                "p: expected a list, got null",
                "q: expected a list, got object"
            ]
        );
    }

    #[test]
    fn obj_reports_unknown_keys_with_their_path() {
        let mut issues = Vec::new();
        let raw = json!({"a": 1, "zzz": 2});
        assert!(obj(&raw, "", &["a"], &mut issues).is_some());
        assert!(obj(&raw, "n", &["a"], &mut issues).is_some());
        assert!(obj(&json!([1]), "l", &[], &mut issues).is_none());
        let got: Vec<_> = issues
            .iter()
            .map(|i| (i.path.as_str(), i.message.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("zzz", "unknown key \"zzz\""),
                ("n.zzz", "unknown key \"zzz\""),
                ("l", "l: expected a mapping, got a list"),
            ]
        );
    }
}
