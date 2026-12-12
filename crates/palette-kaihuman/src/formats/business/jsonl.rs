//! JSON Lines files (REF formats/business/jsonl.ts): `parse_jsonl`, `append_jsonl`,
//! `replace_jsonl_lines`. All of jsonl.ts.
//!
//! Owner: kh D1 (docs/plans/kh-cli-plan.md section 7).

use serde_json::{Map, Value};

use super::validate_kit::{Issue, Res, js_trim};

/// Whole floats become integers, as JS has one number type (`1.0` and `1` are the same there).
pub fn normalize_numbers(v: &mut Value) {
    match v {
        Value::Number(n) if n.as_i64().is_none() && n.as_u64().is_none() => {
            if let Some(f) = n.as_f64()
                && f.fract() == 0.0
                && f.abs() <= 9_007_199_254_740_991.0
            {
                *v = Value::from(f as i64);
            }
        }
        Value::Array(a) => a.iter_mut().for_each(normalize_numbers),
        Value::Object(m) => m.values_mut().for_each(normalize_numbers),
        _ => {}
    }
}

/// Entries by 1-based line, and the issues of the lines that did not read.
pub type Parsed<T> = (Vec<(usize, T)>, Vec<Issue>);

/// Tolerates a leading BOM, CRLF, blank lines and a missing final newline; `line` is 1-based.
pub fn parse_jsonl<T>(text: &str, validate: impl Fn(&Value) -> Res<T>) -> Parsed<T> {
    let mut entries = Vec::new();
    let mut issues = Vec::new();
    for (i, raw_line) in text.split('\n').enumerate() {
        let line = i + 1;
        let body = if i == 0 {
            raw_line.strip_prefix('\u{feff}').unwrap_or(raw_line)
        } else {
            raw_line
        };
        let body = body.strip_suffix('\r').unwrap_or(body);
        if js_trim(body).is_empty() {
            continue;
        }
        let mut raw: Value = match serde_json::from_str(body) {
            Ok(v) => v,
            Err(e) => {
                issues.push(Issue {
                    path: format!("line {line}"),
                    message: e.to_string(),
                    line: Some(line),
                });
                continue;
            }
        };
        normalize_numbers(&mut raw);
        match validate(&raw) {
            Ok(value) => entries.push((line, value)),
            Err(found) => issues.extend(found.into_iter().map(|issue| Issue {
                line: issue.line.or(Some(line)),
                ..issue
            })),
        }
    }
    (entries, issues)
}

/// `JSON.stringify` of the entry with `key_order` first, then the other keys sorted.
fn serialize(entry: &Map<String, Value>, key_order: &[&str]) -> String {
    let mut rest: Vec<&String> = entry
        .keys()
        .filter(|k| !key_order.contains(&k.as_str()))
        .collect();
    rest.sort_by_key(|k| k.encode_utf16().collect::<Vec<u16>>());
    let keys = key_order
        .iter()
        .filter(|k| entry.contains_key(**k))
        .map(|k| (*k).to_string())
        .chain(rest.into_iter().cloned());
    let body: Vec<String> = keys
        .map(|k| {
            let mut v = entry[&k].clone();
            normalize_numbers(&mut v);
            format!("{}:{}", Value::String(k), v)
        })
        .collect();
    format!("{{{}}}", body.join(","))
}

/// One entry per line, whatever the file ended with.
pub fn append_jsonl(text: &str, entry: &Map<String, Value>, key_order: &[&str]) -> String {
    let sep = if text.is_empty() || text.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    format!("{text}{sep}{}\n", serialize(entry, key_order))
}

/// Only lines whose callback returns an object are rewritten; the rest stay byte-for-byte, and a
/// leading BOM is kept in front of line 1.
pub fn replace_jsonl_lines(
    text: &str,
    mut replace: impl FnMut(&Map<String, Value>, usize) -> Option<Map<String, Value>>,
    key_order: &[&str],
) -> String {
    text.split('\n')
        .enumerate()
        .map(|(i, raw_line)| {
            let bom = if i == 0 && raw_line.starts_with('\u{feff}') {
                "\u{feff}"
            } else {
                ""
            };
            let cr = if raw_line.ends_with('\r') { "\r" } else { "" };
            let body =
                &raw_line[bom.len()..raw_line.len() - cr.len().min(raw_line.len() - bom.len())];
            if js_trim(body).is_empty() {
                return raw_line.to_string();
            }
            let Ok(Value::Object(mut raw)) = serde_json::from_str::<Value>(body) else {
                return raw_line.to_string();
            };
            raw.values_mut().for_each(normalize_numbers);
            match replace(&raw, i + 1) {
                Some(next) => format!("{bom}{}{cr}", serialize(&next, key_order)),
                None => raw_line.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn map(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn appends_one_entry_per_line_in_key_order() {
        assert!(
            append_jsonl(TEXT, &map(json!({"id": "c"})), &["id"])
                .ends_with("{\"id\":\"b\"}\n{\"id\":\"c\"}\n")
        );
        assert_eq!(
            append_jsonl("", &map(json!({"b": 1, "id": "c", "a": 2})), &["id"]),
            "{\"id\":\"c\",\"a\":2,\"b\":1}\n"
        );
    }

    #[test]
    fn replaces_only_returned_lines_byte_for_byte() {
        let r = replace_jsonl_lines(
            "{\"id\":\"a\"}\n{\"id\":\"b\"}\n",
            |o, _| {
                (o["id"] == "b").then(|| {
                    let mut n = o.clone();
                    n.insert("invoice".into(), json!("RE-1"));
                    n
                })
            },
            &["id"],
        );
        assert_eq!(r, "{\"id\":\"a\"}\n{\"id\":\"b\",\"invoice\":\"RE-1\"}\n");
        let r = replace_jsonl_lines(
            "{ \"id\": \"a\" }\r\n\r\n{\"id\":\"b\"}",
            |o, _| (o["id"] == "b").then(|| map(json!({"id": "B"}))),
            &["id"],
        );
        assert_eq!(r, "{ \"id\": \"a\" }\r\n\r\n{\"id\":\"B\"}");
    }

    #[test]
    fn replace_keeps_a_leading_bom() {
        let bom = "\u{feff}{\"id\":\"a\"}\n{\"id\":\"b\"}\n";
        let mut seen = vec![];
        let untouched = replace_jsonl_lines(
            bom,
            |o, _| {
                seen.push(o["id"].as_str().unwrap().to_string());
                None
            },
            &["id"],
        );
        assert_eq!(seen, ["a", "b"]);
        assert_eq!(untouched, bom);
        let r = replace_jsonl_lines(
            bom,
            |o, _| (o["id"] == "a").then(|| map(json!({"id": "A"}))),
            &["id"],
        );
        assert_eq!(r, "\u{feff}{\"id\":\"A\"}\n{\"id\":\"b\"}\n");
    }

    fn ok(raw: &Value) -> Res<Value> {
        Ok(raw.clone())
    }

    const TEXT: &str = "{\"id\":\"a\"}\r\n\r\n{\"id\":\"b\"}"; // CRLF, blank line, no final newline

    #[test]
    fn parses_crlf_and_blank_lines_with_correct_line_numbers() {
        let (entries, issues) = parse_jsonl(TEXT, ok);
        assert_eq!(issues, []);
        let got: Vec<_> = entries
            .iter()
            .map(|(l, v)| (*l, v["id"].as_str().unwrap()))
            .collect();
        assert_eq!(got, [(1, "a"), (3, "b")]);
    }

    #[test]
    fn reports_bad_json_with_its_line() {
        let (_, issues) = parse_jsonl("{bad\n", ok);
        assert_eq!(issues[0].line, Some(1));
        assert_eq!(issues[0].path, "line 1");
    }

    #[test]
    fn adds_the_line_to_validator_issues() {
        let (_, issues) =
            parse_jsonl::<Value>("{\"id\":1}\n", |_| Err(vec![Issue::new("id", "no")]));
        assert_eq!((issues[0].path.as_str(), issues[0].line), ("id", Some(1)));
    }

    #[test]
    fn ignores_a_leading_byte_order_mark_on_line_1() {
        let (entries, issues) = parse_jsonl("\u{feff}{\"id\":\"a\"}\n{\"id\":\"b\"}\n", ok);
        assert_eq!(issues, []);
        let got: Vec<_> = entries
            .iter()
            .map(|(l, v)| (*l, v["id"].as_str().unwrap()))
            .collect();
        assert_eq!(got, [(1, "a"), (2, "b")]);
    }

    #[test]
    fn reads_whole_floats_as_integers_like_js() {
        let (entries, _) = parse_jsonl("{\"n\":2.0,\"m\":[1.0,1.5]}\n", ok);
        assert_eq!(entries[0].1, json!({"n": 2, "m": [1, 1.5]}));
    }
}
