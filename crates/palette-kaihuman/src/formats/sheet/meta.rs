//! `name.sheet.json` sidecar (port of `sheet/meta.ts`). Key order of the file is preserved for
//! columns, cells and top-level extras; output matches `JSON.stringify(x, null, 2)` plus `\n`.

use super::types::{
    CellFormat, ColumnFormat, ColumnMeta, Freeze, OrderedMap, SheetMeta, ordered_set,
};
use serde::de::{Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Number, Value};
use std::fmt;

/// JSON value that keeps object key order (`serde_json::Value` sorts without `preserve_order`).
#[derive(Debug, Clone)]
enum Jv {
    Null,
    Bool(bool),
    Num(Number),
    Str(String),
    Arr(Vec<Jv>),
    Obj(Vec<(String, Jv)>),
}

impl<'de> Deserialize<'de> for Jv {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Jv;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("any JSON value")
            }
            fn visit_unit<E>(self) -> Result<Jv, E> {
                Ok(Jv::Null)
            }
            fn visit_bool<E>(self, v: bool) -> Result<Jv, E> {
                Ok(Jv::Bool(v))
            }
            fn visit_i64<E>(self, v: i64) -> Result<Jv, E> {
                Ok(Jv::Num(v.into()))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Jv, E> {
                Ok(Jv::Num(v.into()))
            }
            fn visit_f64<E>(self, v: f64) -> Result<Jv, E> {
                Ok(Number::from_f64(v).map_or(Jv::Null, Jv::Num))
            }
            fn visit_str<E>(self, v: &str) -> Result<Jv, E> {
                Ok(Jv::Str(v.to_string()))
            }
            fn visit_string<E>(self, v: String) -> Result<Jv, E> {
                Ok(Jv::Str(v))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Jv, A::Error> {
                let mut out = Vec::new();
                while let Some(x) = a.next_element()? {
                    out.push(x);
                }
                Ok(Jv::Arr(out))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Jv, A::Error> {
                let mut out: Vec<(String, Jv)> = Vec::new();
                while let Some((k, v)) = a.next_entry::<String, Jv>()? {
                    // JS semantics: a duplicate key keeps its first position, last value.
                    match out.iter_mut().find(|(ek, _)| *ek == k) {
                        Some(slot) => slot.1 = v,
                        None => out.push((k, v)),
                    }
                }
                Ok(Jv::Obj(out))
            }
        }
        d.deserialize_any(V)
    }
}

impl Jv {
    fn to_value(&self) -> Value {
        match self {
            Jv::Null => Value::Null,
            Jv::Bool(b) => Value::Bool(*b),
            Jv::Num(n) => Value::Number(n.clone()),
            Jv::Str(s) => Value::String(s.clone()),
            Jv::Arr(a) => Value::Array(a.iter().map(Jv::to_value).collect()),
            Jv::Obj(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), v.to_value())).collect()),
        }
    }

    fn get(&self, key: &str) -> Option<&Jv> {
        match self {
            Jv::Obj(o) => o.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn as_obj(&self) -> Option<&Vec<(String, Jv)>> {
        match self {
            Jv::Obj(o) => Some(o),
            _ => None,
        }
    }

    fn positive(&self) -> Option<f64> {
        match self {
            Jv::Num(n) => n.as_f64().filter(|x| *x > 0.0),
            _ => None,
        }
    }

    fn format(&self) -> Option<ColumnFormat> {
        match self.get("format") {
            Some(Jv::Str(s)) => ColumnFormat::parse(s),
            _ => None,
        }
    }

    fn currency(&self) -> Option<String> {
        match self.get("currency") {
            Some(Jv::Str(s)) => Some(s.clone()),
            _ => None,
        }
    }
}

pub fn default_meta() -> SheetMeta {
    SheetMeta {
        version: 1,
        columns: Vec::new(),
        cells: None,
        freeze: None,
        extra: None,
    }
}

impl Default for SheetMeta {
    fn default() -> Self {
        default_meta()
    }
}

fn valid_col_key(k: &str) -> bool {
    (1..=3).contains(&k.len()) && k.bytes().all(|b| b.is_ascii_uppercase())
}

fn valid_cell_key(k: &str) -> bool {
    let letters = k.bytes().take_while(u8::is_ascii_uppercase).count();
    let rest = &k[letters..];
    (1..=3).contains(&letters)
        && (1..=7).contains(&rest.len())
        && !rest.starts_with('0')
        && rest.bytes().all(|b| b.is_ascii_digit())
}

fn parse_column(raw: &Jv) -> Option<ColumnMeta> {
    raw.as_obj()?;
    let out = ColumnMeta {
        width: raw.get("width").and_then(Jv::positive),
        format: raw.format(),
        currency: raw.currency(),
    };
    (out != ColumnMeta::default()).then_some(out)
}

fn parse_cell(raw: &Jv) -> Option<CellFormat> {
    raw.as_obj()?;
    Some(CellFormat {
        format: Some(raw.format()?),
        currency: raw.currency(),
    })
}

/// Invalid input yields defaults; unknown top-level keys are kept in `extra`.
pub fn parse_sheet_meta(json: Option<&str>) -> SheetMeta {
    let mut meta = default_meta();
    let Some(json) = json.filter(|j| !j.is_empty()) else {
        return meta;
    };
    let Ok(raw) = serde_json::from_str::<Jv>(json) else {
        return meta;
    };
    let Jv::Obj(top) = &raw else {
        return meta;
    };
    if let Some(cols) = raw.get("columns").and_then(Jv::as_obj) {
        for (k, v) in cols {
            if valid_col_key(k)
                && let Some(c) = parse_column(v)
            {
                ordered_set(&mut meta.columns, k, c);
            }
        }
    }
    if let Some(cells) = raw.get("cells").and_then(Jv::as_obj) {
        let mut out: OrderedMap<CellFormat> = Vec::new();
        for (k, v) in cells {
            if valid_cell_key(k)
                && let Some(c) = parse_cell(v)
            {
                ordered_set(&mut out, k, c);
            }
        }
        if !out.is_empty() {
            meta.cells = Some(out);
        }
    }
    if let Some(fr) = raw.get("freeze")
        && fr.as_obj().is_some()
    {
        let f = Freeze {
            rows: fr.get("rows").and_then(Jv::positive),
            cols: fr.get("cols").and_then(Jv::positive),
        };
        if f.rows.is_some() || f.cols.is_some() {
            meta.freeze = Some(f);
        }
    }
    let extra: OrderedMap<Value> = top
        .iter()
        .filter(|(k, _)| !matches!(k.as_str(), "version" | "columns" | "cells" | "freeze"))
        .map(|(k, v)| (k.clone(), v.to_value()))
        .collect();
    if !extra.is_empty() {
        meta.extra = Some(extra);
    }
    meta
}

/// Output tree whose objects keep order.
enum Out {
    Obj(Vec<(String, Out)>),
    Val(Value),
    Num(f64),
    Str(String),
}

fn push_indent(s: &mut String, depth: usize) {
    for _ in 0..depth {
        s.push_str("  ");
    }
}

fn write_number(s: &mut String, n: f64) {
    if n.is_finite() && n.fract() == 0.0 && n.abs() < 1e21 {
        s.push_str(&format!("{}", n as i128));
    } else {
        s.push_str(&super::values::js_number_to_string(n));
    }
}

fn write_value(s: &mut String, v: &Value, depth: usize) {
    match v {
        Value::Null => s.push_str("null"),
        Value::Bool(b) => s.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => match n.as_f64() {
            Some(f) if n.is_f64() => write_number(s, f),
            _ => s.push_str(&n.to_string()),
        },
        Value::String(x) => s.push_str(&serde_json::to_string(x).unwrap_or_default()),
        Value::Array(a) if a.is_empty() => s.push_str("[]"),
        Value::Array(a) => {
            s.push_str("[\n");
            for (i, x) in a.iter().enumerate() {
                push_indent(s, depth + 1);
                write_value(s, x, depth + 1);
                s.push_str(if i + 1 < a.len() { ",\n" } else { "\n" });
            }
            push_indent(s, depth);
            s.push(']');
        }
        Value::Object(o) if o.is_empty() => s.push_str("{}"),
        Value::Object(o) => {
            s.push_str("{\n");
            let n = o.len();
            for (i, (k, x)) in o.iter().enumerate() {
                push_indent(s, depth + 1);
                s.push_str(&serde_json::to_string(k).unwrap_or_default());
                s.push_str(": ");
                write_value(s, x, depth + 1);
                s.push_str(if i + 1 < n { ",\n" } else { "\n" });
            }
            push_indent(s, depth);
            s.push('}');
        }
    }
}

fn write_out(s: &mut String, o: &Out, depth: usize) {
    match o {
        Out::Val(v) => write_value(s, v, depth),
        Out::Num(n) => write_number(s, *n),
        Out::Str(x) => s.push_str(&serde_json::to_string(x).unwrap_or_default()),
        Out::Obj(e) if e.is_empty() => s.push_str("{}"),
        Out::Obj(e) => {
            s.push_str("{\n");
            for (i, (k, x)) in e.iter().enumerate() {
                push_indent(s, depth + 1);
                s.push_str(&serde_json::to_string(k).unwrap_or_default());
                s.push_str(": ");
                write_out(s, x, depth + 1);
                s.push_str(if i + 1 < e.len() { ",\n" } else { "\n" });
            }
            push_indent(s, depth);
            s.push('}');
        }
    }
}

fn format_entries(
    format: Option<ColumnFormat>,
    currency: &Option<String>,
    width: Option<f64>,
) -> Vec<(String, Out)> {
    let mut e = Vec::new();
    if let Some(w) = width {
        e.push(("width".to_string(), Out::Num(w)));
    }
    if let Some(f) = format {
        e.push(("format".to_string(), Out::Str(f.as_str().into())));
    }
    if let Some(c) = currency {
        e.push(("currency".to_string(), Out::Str(c.clone())));
    }
    e
}

/// `None` when everything is default, so no sidecar is written.
pub fn serialize_sheet_meta(m: &SheetMeta) -> Option<String> {
    let columns: Vec<(String, Out)> = m
        .columns
        .iter()
        .filter(|(_, c)| *c != ColumnMeta::default())
        .map(|(k, c)| {
            (
                k.clone(),
                Out::Obj(format_entries(c.format, &c.currency, c.width)),
            )
        })
        .collect();
    let cells: Vec<(String, Out)> = m
        .cells
        .iter()
        .flatten()
        .filter(|(_, c)| *c != CellFormat::default())
        .map(|(k, c)| {
            (
                k.clone(),
                Out::Obj(format_entries(c.format, &c.currency, None)),
            )
        })
        .collect();
    let freeze = m
        .freeze
        .filter(|f| f.rows.is_some_and(|x| x != 0.0) || f.cols.is_some_and(|x| x != 0.0));
    let extra = m.extra.as_ref().filter(|e| !e.is_empty());
    if columns.is_empty() && cells.is_empty() && freeze.is_none() && extra.is_none() {
        return None;
    }
    let mut out = vec![
        ("version".to_string(), Out::Num(1.0)),
        ("columns".to_string(), Out::Obj(columns)),
    ];
    if !cells.is_empty() {
        out.push(("cells".to_string(), Out::Obj(cells)));
    }
    if let Some(f) = freeze {
        let mut fe = Vec::new();
        if let Some(r) = f.rows {
            fe.push(("rows".to_string(), Out::Num(r)));
        }
        if let Some(c) = f.cols {
            fe.push(("cols".to_string(), Out::Num(c)));
        }
        out.push(("freeze".to_string(), Out::Obj(fe)));
    }
    for (k, v) in extra.into_iter().flatten() {
        match out.iter_mut().find(|(ek, _)| ek == k) {
            Some(slot) => slot.1 = Out::Val(v.clone()),
            None => out.push((k.clone(), Out::Val(v.clone()))),
        }
    }
    let mut s = String::new();
    write_out(&mut s, &Out::Obj(out), 0);
    s.push('\n');
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_on_invalid_or_null() {
        assert_eq!(parse_sheet_meta(None), default_meta());
        assert_eq!(parse_sheet_meta(Some("{oops")), default_meta());
        assert_eq!(parse_sheet_meta(Some("[1]")), default_meta());
        assert_eq!(serialize_sheet_meta(&parse_sheet_meta(None)), None);
    }

    #[test]
    fn round_trips_and_keeps_unknown_keys() {
        let json = r#"{"version":1,"columns":{"B":{"width":120,"format":"currency","currency":"USD"}},"freeze":{"rows":1},"future":{"a":1}}"#;
        let m = parse_sheet_meta(Some(json));
        assert_eq!(
            m.extra,
            Some(vec![("future".to_string(), serde_json::json!({"a": 1}))])
        );
        let out = serialize_sheet_meta(&m).expect("meta");
        let a: Value = serde_json::from_str(json).unwrap();
        let b: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn pretty_output_matches_js_stringify() {
        let json = r#"{"future":[1,{"x":[]}],"version":1,"cells":{"B3":{"format":"percent"},"A1":{"format":"currency","currency":"USD"}},"columns":{"Z":{"width":80},"AA":{"format":"date"}},"freeze":{"cols":2,"rows":1.5}}"#;
        let out = serialize_sheet_meta(&parse_sheet_meta(Some(json))).expect("meta");
        let want = "{\n  \"version\": 1,\n  \"columns\": {\n    \"Z\": {\n      \"width\": 80\n    },\n    \"AA\": {\n      \"format\": \"date\"\n    }\n  },\n  \"cells\": {\n    \"B3\": {\n      \"format\": \"percent\"\n    },\n    \"A1\": {\n      \"format\": \"currency\",\n      \"currency\": \"USD\"\n    }\n  },\n  \"freeze\": {\n    \"rows\": 1.5,\n    \"cols\": 2\n  },\n  \"future\": [\n    1,\n    {\n      \"x\": []\n    }\n  ]\n}\n";
        assert_eq!(out, want);
    }

    #[test]
    fn drops_invalid_columns_cells_and_freeze() {
        let m = parse_sheet_meta(Some(
            r#"{"version":1,"columns":{"B":{"format":"bogus"},"c":{"width":5},"D":{"width":-1}},"cells":{"A0":{"format":"number"},"A1":{"format":"x"}},"freeze":{"rows":0}}"#,
        ));
        assert_eq!(m, default_meta());
        assert_eq!(serialize_sheet_meta(&m), None);
    }

    #[test]
    fn empty_columns_with_cells_still_writes() {
        let m = parse_sheet_meta(Some(r#"{"cells":{"C7":{"format":"integer"}}}"#));
        assert_eq!(
            serialize_sheet_meta(&m).unwrap(),
            "{\n  \"version\": 1,\n  \"columns\": {},\n  \"cells\": {\n    \"C7\": {\n      \"format\": \"integer\"\n    }\n  }\n}\n"
        );
    }
}
