//! JSON Lines files (REF formats/business/jsonl.ts). Ported: `parse_jsonl`. Not ported (no caller
//! in the capture closure; they back logTime and the issue flow): `appendJsonl`,
//! `replaceJsonlLines`.
//!
//! Owner: T4.5 (docs/plans/palette-3-plan.md).

use serde_json::Value;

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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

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
