//! Sheet three-way merges (port of `sheet/merge.ts`): cell-wise CSV and key-level sidecar JSON.

use super::csv_io::{emit_csv, parse_csv_doc};
use super::meta::{parse_sheet_meta, serialize_sheet_meta};
use super::types::{CellFormat, ColumnMeta, Freeze, OrderedMap, SheetMeta, ordered_get};
use crate::formats::merge::StructuralMergeResult;

/// Used rows/cols: the extent holding any non-empty cell.
fn dims(grid: &[Vec<String>]) -> (usize, usize) {
    let (mut rows, mut cols) = (0, 0);
    for (r, row) in grid.iter().enumerate() {
        if let Some(last) = row.iter().rposition(|c| !c.is_empty()) {
            rows = r + 1;
            cols = cols.max(last + 1);
        }
    }
    (rows, cols)
}

/// Cell-wise three-way merge. Different cells merge; the same cell changed differently is a
/// conflict. Any change in row or column count returns `None` so the line-based diff3
/// fallback decides: a positional merge would pair up shifted rows.
pub fn merge_sheet_csv(base: &str, local: &str, remote: &str) -> Option<StructuralMergeResult> {
    if local == remote || remote == base {
        return Some(StructuralMergeResult::Clean(local.to_string()));
    }
    if local == base {
        return Some(StructuralMergeResult::Clean(remote.to_string()));
    }
    // One parser for all three so the compared grids align with the rows of `doc` below.
    let grid = |text: &str| -> Vec<Vec<String>> {
        parse_csv_doc(text)
            .rows
            .into_iter()
            .map(|r| r.cells)
            .collect()
    };
    let (b, l, r) = (grid(base), grid(local), grid(remote));
    let db = dims(&b);
    if dims(&l) != db || dims(&r) != db {
        return None;
    }
    let mut doc = parse_csv_doc(local);
    let cell = |g: &[Vec<String>], y: usize, x: usize| -> String {
        g.get(y)
            .and_then(|row| row.get(x))
            .cloned()
            .unwrap_or_default()
    };
    for y in 0..db.0 {
        for x in 0..db.1 {
            let (cb, cl, cr) = (cell(&b, y, x), cell(&l, y, x), cell(&r, y, x));
            if cl == cr || cr == cb {
                continue;
            }
            if cl != cb {
                return Some(StructuralMergeResult::Conflict);
            }
            let row = doc.rows.get_mut(y)?;
            while row.cells.len() <= x {
                row.cells.push(String::new());
            }
            row.cells[x] = cr;
            row.raw = None;
        }
    }
    Some(StructuralMergeResult::Clean(emit_csv(
        &doc.rows,
        doc.trailing_newline,
        &doc.eol,
    )))
}

const DEFAULT_JSON: &str = "{\n  \"version\": 1,\n  \"columns\": {}\n}\n";

/// `None`: conflict. `Some(v)`: merged value (local unless only remote changed).
fn merge3<T: PartialEq + Clone>(b: &Option<T>, l: &Option<T>, r: &Option<T>) -> Option<Option<T>> {
    if l == r || r == b {
        return Some(l.clone());
    }
    if l == b {
        return Some(r.clone());
    }
    None
}

/// Union of keys in base, local, remote order.
fn union_keys<V>(maps: [Option<&OrderedMap<V>>; 3]) -> Vec<&str> {
    let mut keys: Vec<&str> = Vec::new();
    for m in maps.into_iter().flatten() {
        for (k, _) in m {
            if !keys.contains(&k.as_str()) {
                keys.push(k);
            }
        }
    }
    keys
}

/// Key-level three-way merge of the sidecar: per column field, per cell field, per freeze
/// field, per unknown key. `None` for invalid JSON.
pub fn merge_sheet_meta(base: &str, local: &str, remote: &str) -> Option<StructuralMergeResult> {
    let conflict = Some(StructuralMergeResult::Conflict);
    let valid = |s: &str| s.is_empty() || serde_json::from_str::<serde_json::Value>(s).is_ok();
    if ![base, local, remote].into_iter().all(valid) {
        return None;
    }
    let parse = |s: &str| parse_sheet_meta(if s.is_empty() { None } else { Some(s) });
    let (b, l, r) = (parse(base), parse(local), parse(remote));
    let mut out = SheetMeta {
        version: 1,
        columns: Vec::new(),
        cells: None,
        freeze: None,
        extra: None,
    };

    for k in union_keys([Some(&b.columns), Some(&l.columns), Some(&r.columns)]) {
        let (cb, cl, cr) = (
            ordered_get(&b.columns, k),
            ordered_get(&l.columns, k),
            ordered_get(&r.columns, k),
        );
        let (Some(width), Some(format), Some(currency)) = (
            merge3(
                &cb.and_then(|c| c.width),
                &cl.and_then(|c| c.width),
                &cr.and_then(|c| c.width),
            ),
            merge3(
                &cb.and_then(|c| c.format),
                &cl.and_then(|c| c.format),
                &cr.and_then(|c| c.format),
            ),
            merge3(
                &cb.and_then(|c| c.currency.clone()),
                &cl.and_then(|c| c.currency.clone()),
                &cr.and_then(|c| c.currency.clone()),
            ),
        ) else {
            return conflict;
        };
        let merged = ColumnMeta {
            width,
            format,
            currency,
        };
        if merged != ColumnMeta::default() {
            out.columns.push((k.to_string(), merged));
        }
    }

    let mut cells: OrderedMap<CellFormat> = Vec::new();
    for k in union_keys([b.cells.as_ref(), l.cells.as_ref(), r.cells.as_ref()]) {
        fn get<'a>(m: &'a SheetMeta, k: &str) -> Option<&'a CellFormat> {
            m.cells.as_ref().and_then(|c| ordered_get(c, k))
        }
        let (cb, cl, cr) = (get(&b, k), get(&l, k), get(&r, k));
        let (Some(format), Some(currency)) = (
            merge3(
                &cb.and_then(|c| c.format),
                &cl.and_then(|c| c.format),
                &cr.and_then(|c| c.format),
            ),
            merge3(
                &cb.and_then(|c| c.currency.clone()),
                &cl.and_then(|c| c.currency.clone()),
                &cr.and_then(|c| c.currency.clone()),
            ),
        ) else {
            return conflict;
        };
        let merged = CellFormat { format, currency };
        if merged != CellFormat::default() {
            cells.push((k.to_string(), merged));
        }
    }
    if !cells.is_empty() {
        out.cells = Some(cells);
    }

    let fz = |m: &SheetMeta| m.freeze.unwrap_or_default();
    let (fb, fl, fr) = (fz(&b), fz(&l), fz(&r));
    let (Some(rows), Some(cols)) = (
        merge3(&fb.rows, &fl.rows, &fr.rows),
        merge3(&fb.cols, &fl.cols, &fr.cols),
    ) else {
        return conflict;
    };
    // JS truthiness: 0 counts as unset.
    let (rows, cols) = (rows.filter(|v| *v != 0.0), cols.filter(|v| *v != 0.0));
    if rows.is_some() || cols.is_some() {
        out.freeze = Some(Freeze { rows, cols });
    }

    let mut extra: OrderedMap<serde_json::Value> = Vec::new();
    for k in union_keys([b.extra.as_ref(), l.extra.as_ref(), r.extra.as_ref()]) {
        let get = |m: &SheetMeta| m.extra.as_ref().and_then(|e| ordered_get(e, k)).cloned();
        let Some(v) = merge3(&get(&b), &get(&l), &get(&r)) else {
            return conflict;
        };
        if let Some(v) = v {
            extra.push((k.to_string(), v));
        }
    }
    if !extra.is_empty() {
        out.extra = Some(extra);
    }

    Some(StructuralMergeResult::Clean(
        serialize_sheet_meta(&out).unwrap_or_else(|| DEFAULT_JSON.to_string()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::merge::{StructuralMergeResult as R, structural_merger};
    use serde_json::{Value, json};

    fn clean(s: &str) -> Option<R> {
        Some(R::Clean(s.to_string()))
    }

    mod csv {
        use super::*;
        const BASE: &str = "1,2,3\n4,5,6\n7,8,9\n";

        #[test]
        fn merges_disjoint_cell_edits_and_keeps_untouched_rows_verbatim() {
            assert_eq!(
                merge_sheet_csv(
                    BASE,
                    "10,2,3\n4,5,6\n7,8,9\n",
                    "1,2,3\n4,5,6\n7,8,\"9,5\"\n"
                ),
                clean("10,2,3\n4,5,6\n7,8,\"9,5\"\n")
            );
        }

        #[test]
        fn takes_the_other_side_when_one_is_unchanged() {
            assert_eq!(
                merge_sheet_csv(BASE, BASE, "1,2,0\n4,5,6\n7,8,9\n"),
                clean("1,2,0\n4,5,6\n7,8,9\n")
            );
        }

        #[test]
        fn conflicts_when_the_same_cell_changed_differently() {
            assert_eq!(
                merge_sheet_csv(BASE, "9,2,3\n4,5,6\n7,8,9\n", "8,2,3\n4,5,6\n7,8,9\n"),
                Some(R::Conflict)
            );
        }

        #[test]
        fn is_clean_when_both_sides_made_the_same_edit() {
            let both = "9,2,3\n4,5,6\n7,8,9\n";
            assert_eq!(merge_sheet_csv(BASE, both, both), clean(both));
        }

        #[test]
        fn defers_to_diff3_when_rows_were_added_or_removed() {
            let plus = |s: &str| format!("{BASE}{s}");
            assert_eq!(
                merge_sheet_csv(BASE, &plus("a,b,c\n"), &plus("d,e,f\n")),
                None
            );
            assert_eq!(
                merge_sheet_csv(BASE, &plus("a,b,c\n"), "1,2,3\n4,5,7\n7,8,9\n"),
                None
            );
            assert_eq!(
                merge_sheet_csv(BASE, "1,2,3,4\n4,5,6\n7,8,9\n", "1,2,0\n4,5,6\n7,8,9\n"),
                None
            );
        }

        #[test]
        fn is_registered_for_sheet_csv_and_sheet_json() {
            let csv = structural_merger(".sheet.csv").expect("csv merger");
            assert_eq!(
                csv(BASE, BASE, "1,2,0\n4,5,6\n7,8,9\n"),
                merge_sheet_csv(BASE, BASE, "1,2,0\n4,5,6\n7,8,9\n")
            );
            let json = structural_merger(".sheet.json").expect("json merger");
            assert_eq!(json("{}", "{oops", "{}"), None);
        }

        #[test]
        fn keeps_grids_aligned_when_a_field_has_a_mid_field_quote() {
            assert_eq!(
                merge_sheet_csv(
                    "x,5\" tall\ny,1\n",
                    "x2,5\" tall\ny,1\n",
                    "x,5\" tall\ny,2\n"
                ),
                clean("x2,5\" tall\ny,2\n")
            );
        }
    }

    mod meta {
        use super::*;

        fn j(columns: Value, extra: Value) -> String {
            let mut v = json!({ "version": 1, "columns": columns });
            if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
                for (k, x) in e {
                    o.insert(k.clone(), x.clone());
                }
            }
            v.to_string()
        }

        fn content(r: Option<R>) -> Value {
            match r {
                Some(R::Clean(s)) => serde_json::from_str(&s).unwrap(),
                other => panic!("expected clean, got {other:?}"),
            }
        }

        #[test]
        fn merges_widths_on_different_columns() {
            let r = merge_sheet_meta(
                &j(json!({}), json!({})),
                &j(json!({"A": {"width": 120}}), json!({})),
                &j(json!({"B": {"width": 80}}), json!({})),
            );
            assert_eq!(
                content(r)["columns"],
                json!({"A": {"width": 120}, "B": {"width": 80}})
            );
        }

        #[test]
        fn merges_different_fields_of_one_column() {
            let r = merge_sheet_meta(
                &j(json!({}), json!({})),
                &j(json!({"A": {"width": 120}}), json!({})),
                &j(json!({"A": {"format": "percent"}}), json!({})),
            );
            assert_eq!(
                content(r)["columns"]["A"],
                json!({"width": 120, "format": "percent"})
            );
        }

        #[test]
        fn conflicts_when_the_same_key_differs() {
            assert_eq!(
                merge_sheet_meta(
                    &j(json!({}), json!({})),
                    &j(json!({"A": {"width": 120}}), json!({})),
                    &j(json!({"A": {"width": 90}}), json!({})),
                ),
                Some(R::Conflict)
            );
        }

        #[test]
        fn treats_missing_sidecar_as_defaults_and_merges_unknown_keys() {
            let v = content(merge_sheet_meta(
                "",
                &j(json!({}), json!({"x": 1})),
                &j(json!({}), json!({"y": 2})),
            ));
            assert_eq!(v["x"], 1);
            assert_eq!(v["y"], 2);
        }

        #[test]
        fn returns_none_for_invalid_json() {
            assert_eq!(merge_sheet_meta("{}", "{oops", "{}"), None);
        }

        fn cells(c: Value) -> String {
            json!({"version": 1, "columns": {}, "cells": c}).to_string()
        }

        #[test]
        fn merges_formats_of_different_cells() {
            let r = merge_sheet_meta(
                &cells(json!({})),
                &cells(json!({"A1": {"format": "percent"}})),
                &cells(json!({"B2": {"format": "date"}})),
            );
            assert_eq!(
                content(r)["cells"],
                json!({"A1": {"format": "percent"}, "B2": {"format": "date"}})
            );
        }

        #[test]
        fn conflicts_when_the_same_cell_differs() {
            assert_eq!(
                merge_sheet_meta(
                    &cells(json!({})),
                    &cells(json!({"A1": {"format": "percent"}})),
                    &cells(json!({"A1": {"format": "date"}})),
                ),
                Some(R::Conflict)
            );
        }
    }
}
