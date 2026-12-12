//! The sheet model (port of `sheet/model.ts`): lossless CSV rows, lazy literal parsing, a
//! dependency graph with incremental recalculation, structure edits and the sidecar meta.

use super::addr::{
    CellAddr, MAX_COLS, MAX_ROWS, RangeRef, cell_key, col_to_letters, key_to_addr, letters_to_col,
};
use super::csv_io::{RowRec, emit_csv, parse_csv_doc};
use super::eval::evaluate;
use super::graph::DepGraph;
use super::locale::format_value;
use super::meta::{default_meta, serialize_sheet_meta};
use super::parse::{Expr, formula_refs, parse_formula};
use super::shift::{Axis, StructureKind, StructureOp, map_index, rewrite_for_structure};
use super::types::{
    CellFormat, CellValue, CellView, ColumnFormat, ColumnMeta, SheetErrorCode, SheetMeta,
    SheetModel, SheetSize, ordered_get, ordered_remove, ordered_set,
};
use super::values::{EMPTY, date_to_serial, err, parse_literal};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

struct FormulaCell {
    expr: Expr,
    value: CellValue,
}

const MAX_RANGE_COLS: usize = 1024;

fn is_iso_date(s: &str) -> bool {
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

fn today_serial() -> f64 {
    let d = jiff::Zoned::now().date();
    date_to_serial(
        i64::from(d.year()),
        i64::from(d.month()),
        i64::from(d.day()),
    )
    .unwrap_or(0) as f64
}

fn empty_row() -> RowRec {
    RowRec {
        cells: Vec::new(),
        raw: None,
        eol: String::new(),
        vals: None,
    }
}

/// An editable sheet. Reads use interior caches (`RefCell`/`Cell`), so `get` takes `&self`.
pub struct Sheet {
    rows: RefCell<Vec<RowRec>>,
    trailing_newline: bool,
    eol: String,
    meta: SheetMeta,
    locale: String,
    graph: DepGraph,
    formulas: HashMap<usize, FormulaCell>,
    today: Option<f64>,
    used_rows: Cell<usize>,
    used_cols: Cell<usize>,
    size_dirty: Cell<bool>,
    #[cfg(test)]
    recalcs: Cell<usize>,
}

impl Sheet {
    pub fn new(csv: &str, meta: Option<SheetMeta>, locale: &str) -> Sheet {
        let doc = parse_csv_doc(csv);
        let mut s = Sheet {
            rows: RefCell::new(doc.rows),
            trailing_newline: doc.trailing_newline,
            eol: doc.eol,
            meta: meta.unwrap_or_else(default_meta),
            locale: locale.to_string(),
            graph: DepGraph::new(),
            formulas: HashMap::new(),
            today: None,
            used_rows: Cell::new(0),
            used_cols: Cell::new(0),
            size_dirty: Cell::new(true),
            #[cfg(test)]
            recalcs: Cell::new(0),
        };
        s.rebuild();
        s
    }

    /// Fixes the value of `TODAY()` (a Sheets date serial) and recalculates; for tests.
    pub fn with_today(mut self, serial: f64) -> Sheet {
        self.today = Some(serial);
        self.rebuild();
        self
    }

    fn recompute_size(&self) {
        let rows = self.rows.borrow();
        let (mut ur, mut uc) = (0, 0);
        for (i, r) in rows.iter().enumerate().rev() {
            if let Some(last) = r.cells.iter().rposition(|c| !c.is_empty()) {
                if ur == 0 {
                    ur = i + 1;
                }
                uc = uc.max(last + 1);
            }
        }
        self.used_rows.set(ur);
        self.used_cols.set(uc);
        self.size_dirty.set(false);
    }

    fn ensure_size(&self) {
        if self.size_dirty.get() {
            self.recompute_size();
        }
    }

    fn read_cell(&self, a: CellAddr) -> CellValue {
        if let Some(f) = self.formulas.get(&cell_key(a)) {
            return f.value.clone();
        }
        let mut rows = self.rows.borrow_mut();
        let Some(row) = rows.get_mut(a.row) else {
            return EMPTY;
        };
        let Some(input) = row.cells.get(a.col) else {
            return EMPTY;
        };
        if input.is_empty() {
            return EMPTY;
        }
        if let Some(Some(v)) = row.vals.as_ref().and_then(|c| c.get(a.col)) {
            return v.clone();
        }
        let v = parse_literal(input);
        let cache = row.vals.get_or_insert_with(Vec::new);
        if cache.len() <= a.col {
            cache.resize(a.col + 1, None);
        }
        cache[a.col] = Some(v.clone());
        v
    }

    fn read_range(&self, r: RangeRef) -> Vec<Vec<CellValue>> {
        self.ensure_size();
        let used = self.used_rows.get() as i64;
        let r1 = (r.from.row as i64).max((r.to.row as i64).min(used - 1)) as usize;
        let c1 = r.to.col.min(r.from.col + MAX_RANGE_COLS - 1);
        (r.from.row..=r1)
            .map(|y| {
                (r.from.col..=c1)
                    .map(|x| self.read_cell(CellAddr { row: y, col: x }))
                    .collect()
            })
            .collect()
    }

    fn register(&mut self, key: usize, input: &str) {
        let expr = parse_formula(&input[1..]);
        self.graph.set_deps(key, &formula_refs(&expr));
        self.formulas
            .insert(key, FormulaCell { expr, value: EMPTY });
    }

    fn unregister(&mut self, key: usize) {
        if self.formulas.remove(&key).is_some() {
            self.graph.clear(key);
        }
    }

    fn recalc(&mut self, seeds: &[usize]) -> Vec<CellAddr> {
        #[cfg(test)]
        self.recalcs.set(self.recalcs.get() + 1);
        let order = self.graph.dependents_of(seeds);
        let seed_set: HashSet<usize> = seeds.iter().copied().collect();
        let today = self.today;
        let ctx = move || today.unwrap_or_else(today_serial);
        let mut changed = Vec::new();
        for n in order {
            let is_seed = seed_set.contains(&n);
            let Some(f) = self.formulas.get(&n) else {
                if is_seed {
                    changed.push(key_to_addr(n));
                }
                continue;
            };
            let next = if self.graph.cyclic(n) {
                err(SheetErrorCode::Cycle)
            } else {
                evaluate(
                    &f.expr,
                    &|a| self.read_cell(a),
                    &|r| self.read_range(r),
                    &ctx,
                )
            };
            let Some(f) = self.formulas.get_mut(&n) else {
                continue;
            };
            let prev = std::mem::replace(&mut f.value, next);
            if is_seed || prev != f.value {
                changed.push(key_to_addr(n));
            }
        }
        changed
    }

    fn rebuild(&mut self) {
        self.formulas.clear();
        self.graph = DepGraph::new();
        let mut found: Vec<(usize, String)> = Vec::new();
        for (r, row) in self.rows.get_mut().iter().enumerate() {
            for (c, input) in row.cells.iter().enumerate() {
                if input.starts_with('=') {
                    found.push((cell_key(CellAddr { row: r, col: c }), input.clone()));
                }
            }
        }
        let keys: Vec<usize> = found.iter().map(|(k, _)| *k).collect();
        for (k, input) in &found {
            self.register(*k, input);
        }
        self.size_dirty.set(true);
        self.recalc(&keys);
    }

    /// Writes one cell without recalculating; returns its graph key (`None` when out of range).
    fn write(&mut self, addr: CellAddr, input: &str) -> Option<usize> {
        if addr.col >= MAX_COLS || addr.row >= MAX_ROWS {
            return None;
        }
        let key = cell_key(addr);
        let rows = self.rows.get_mut();
        if addr.row >= rows.len() {
            if input.is_empty() {
                return Some(key);
            }
            rows.resize_with(addr.row + 1, empty_row);
        }
        let row = &mut rows[addr.row];
        if row.cells.get(addr.col).map_or("", String::as_str) == input {
            return Some(key);
        }
        if row.cells.len() <= addr.col {
            row.cells.resize(addr.col + 1, String::new());
        }
        row.cells[addr.col] = input.to_string();
        row.raw = None;
        if let Some(v) = row.vals.as_mut().and_then(|v| v.get_mut(addr.col)) {
            *v = None;
        }
        if input.starts_with('=') {
            self.register(key, input);
        } else {
            self.unregister(key);
        }
        if !self.size_dirty.get() {
            if !input.is_empty() {
                self.used_rows.set(self.used_rows.get().max(addr.row + 1));
                self.used_cols.set(self.used_cols.get().max(addr.col + 1));
            } else if addr.row + 1 == self.used_rows.get() || addr.col + 1 == self.used_cols.get() {
                self.size_dirty.set(true);
            }
        }
        Some(key)
    }

    fn cell_key_of(a: CellAddr) -> String {
        format!("{}{}", col_to_letters(a.col), a.row + 1)
    }

    /// Cell formats follow their cells; those on deleted rows/columns are dropped.
    fn shift_cell_formats(&mut self, op: &StructureOp) {
        let Some(cells) = &self.meta.cells else {
            return;
        };
        let mut out: Vec<(String, CellFormat)> = Vec::new();
        for (k, v) in cells {
            let split = k.find(|c: char| !c.is_ascii_uppercase()).unwrap_or(k.len());
            let (letters, digits) = k.split_at(split);
            if letters.is_empty()
                || digits.is_empty()
                || !digits.bytes().all(|b| b.is_ascii_digit())
            {
                continue;
            }
            let Ok(num) = digits.parse::<usize>() else {
                continue;
            };
            if num == 0 {
                continue;
            }
            let (row, col) = (num - 1, letters_to_col(letters));
            let Some(n) = map_index(op, if op.axis == Axis::Row { row } else { col }) else {
                continue;
            };
            let key = if op.axis == Axis::Row {
                format!("{letters}{}", n + 1)
            } else {
                format!("{}{digits}", col_to_letters(n))
            };
            ordered_set(&mut out, &key, v.clone());
        }
        self.meta.cells = Some(out);
    }

    fn apply_structure(&mut self, op: StructureOp) {
        if op.count == 0 {
            return;
        }
        let insert = op.kind == StructureKind::Insert;
        let rows = self.rows.get_mut();
        if op.axis == Axis::Row {
            if op.at < rows.len() {
                if insert {
                    rows.splice(op.at..op.at, (0..op.count).map(|_| empty_row()));
                } else {
                    rows.drain(op.at..(op.at + op.count).min(rows.len()));
                }
            }
        } else {
            for row in rows.iter_mut() {
                if row.cells.len() <= op.at {
                    continue;
                }
                if insert {
                    row.cells
                        .splice(op.at..op.at, std::iter::repeat_n(String::new(), op.count));
                } else {
                    row.cells
                        .drain(op.at..(op.at + op.count).min(row.cells.len()));
                }
                row.raw = None;
                row.vals = None;
            }
            let mut columns = Vec::new();
            for (k, v) in &self.meta.columns {
                let i = letters_to_col(k);
                let m = if insert {
                    Some(if i >= op.at { i + op.count } else { i })
                } else if i < op.at {
                    Some(i)
                } else if i >= op.at + op.count {
                    Some(i - op.count)
                } else {
                    None
                };
                if let Some(m) = m {
                    ordered_set(&mut columns, &col_to_letters(m), v.clone());
                }
            }
            self.meta.columns = columns;
        }
        self.shift_cell_formats(&op);
        for row in self.rows.get_mut().iter_mut() {
            for c in 0..row.cells.len() {
                if !row.cells[c].starts_with('=') {
                    continue;
                }
                let next = rewrite_for_structure(&row.cells[c], &op);
                if next != row.cells[c] {
                    row.cells[c] = next;
                    row.raw = None;
                }
            }
        }
        self.rebuild();
    }

    pub fn size(&self) -> SheetSize {
        self.ensure_size();
        SheetSize {
            rows: self.used_rows.get(),
            cols: self.used_cols.get(),
        }
    }

    pub fn get(&self, addr: CellAddr) -> CellView {
        let input = self
            .rows
            .borrow()
            .get(addr.row)
            .and_then(|r| r.cells.get(addr.col))
            .cloned()
            .unwrap_or_default();
        let value = self.read_cell(addr);
        let cf = self
            .meta
            .cells
            .as_ref()
            .and_then(|c| ordered_get(c, &Self::cell_key_of(addr)));
        let mut cm: Option<ColumnMeta> = match cf {
            Some(cf) if cf.format.is_some() => Some(ColumnMeta {
                width: None,
                format: cf.format,
                currency: cf.currency.clone(),
            }),
            _ => ordered_get(&self.meta.columns, &col_to_letters(addr.col)).cloned(),
        };
        if cm.as_ref().is_none_or(|m| m.format.is_none())
            && matches!(value, CellValue::Number(_))
            && is_iso_date(&input)
        {
            cm.get_or_insert_with(ColumnMeta::default).format = Some(ColumnFormat::Date);
        }
        let display = format_value(&value, cm.as_ref(), &self.locale);
        CellView {
            input,
            value,
            display,
        }
    }

    /// Sets canonical input; returns every address whose value changed (incl. `addr`).
    /// Addresses outside the grid are ignored (the TS threw a `RangeError`).
    pub fn set(&mut self, addr: CellAddr, input: &str) -> Vec<CellAddr> {
        let seeds: Vec<usize> = self.write(addr, input).into_iter().collect();
        self.recalc(&seeds)
    }

    pub fn set_many(&mut self, cells: &[(CellAddr, String)]) -> Vec<CellAddr> {
        let seeds: Vec<usize> = cells
            .iter()
            .filter_map(|(a, i)| self.write(*a, i))
            .collect();
        self.recalc(&seeds)
    }

    fn structure(&mut self, axis: Axis, kind: StructureKind, at: usize, count: usize) {
        self.apply_structure(StructureOp {
            axis,
            at,
            count,
            kind,
        });
    }

    pub fn insert_rows(&mut self, at: usize, count: usize) {
        self.structure(Axis::Row, StructureKind::Insert, at, count);
    }

    pub fn delete_rows(&mut self, at: usize, count: usize) {
        self.structure(Axis::Row, StructureKind::Delete, at, count);
    }

    pub fn insert_cols(&mut self, at: usize, count: usize) {
        self.structure(Axis::Col, StructureKind::Insert, at, count);
    }

    pub fn delete_cols(&mut self, at: usize, count: usize) {
        self.structure(Axis::Col, StructureKind::Delete, at, count);
    }

    pub fn meta(&self) -> &SheetMeta {
        &self.meta
    }

    pub fn set_column_meta(&mut self, col: usize, m: Option<ColumnMeta>) {
        let key = col_to_letters(col);
        match m {
            Some(m) if m != ColumnMeta::default() => ordered_set(&mut self.meta.columns, &key, m),
            _ => {
                ordered_remove(&mut self.meta.columns, &key);
            }
        }
    }

    /// Sets or (with `None`) clears the cell's own format.
    pub fn set_cell_format(&mut self, addr: CellAddr, f: Option<CellFormat>) {
        let key = Self::cell_key_of(addr);
        let mut cells = self.meta.cells.take().unwrap_or_default();
        match f {
            Some(f) if f != CellFormat::default() => ordered_set(&mut cells, &key, f),
            _ => {
                ordered_remove(&mut cells, &key);
            }
        }
        self.meta.cells = if cells.is_empty() { None } else { Some(cells) };
    }

    pub fn cell_format(&self, addr: CellAddr) -> Option<CellFormat> {
        let cells = self.meta.cells.as_ref()?;
        ordered_get(cells, &Self::cell_key_of(addr)).cloned()
    }

    pub fn to_csv(&self) -> String {
        emit_csv(&self.rows.borrow(), self.trailing_newline, &self.eol)
    }

    pub fn to_meta_json(&self) -> Option<String> {
        serialize_sheet_meta(&self.meta)
    }
}

impl SheetModel for Sheet {
    fn size(&self) -> SheetSize {
        Sheet::size(self)
    }
    fn get(&self, addr: CellAddr) -> CellView {
        Sheet::get(self, addr)
    }
    fn set(&mut self, addr: CellAddr, input: &str) -> Vec<CellAddr> {
        Sheet::set(self, addr, input)
    }
    fn set_many(&mut self, cells: &[(CellAddr, String)]) -> Vec<CellAddr> {
        Sheet::set_many(self, cells)
    }
    fn insert_rows(&mut self, at: usize, count: usize) {
        Sheet::insert_rows(self, at, count);
    }
    fn delete_rows(&mut self, at: usize, count: usize) {
        Sheet::delete_rows(self, at, count);
    }
    fn insert_cols(&mut self, at: usize, count: usize) {
        Sheet::insert_cols(self, at, count);
    }
    fn delete_cols(&mut self, at: usize, count: usize) {
        Sheet::delete_cols(self, at, count);
    }
    fn meta(&self) -> &SheetMeta {
        Sheet::meta(self)
    }
    fn set_column_meta(&mut self, col: usize, meta: Option<ColumnMeta>) {
        Sheet::set_column_meta(self, col, meta);
    }
    fn set_cell_format(&mut self, addr: CellAddr, f: Option<CellFormat>) {
        Sheet::set_cell_format(self, addr, f);
    }
    fn cell_format(&self, addr: CellAddr) -> Option<CellFormat> {
        Sheet::cell_format(self, addr)
    }
    fn to_csv(&self) -> String {
        Sheet::to_csv(self)
    }
    fn to_meta_json(&self) -> Option<String> {
        Sheet::to_meta_json(self)
    }
}

#[cfg(test)]
mod tests {
    use super::super::meta::parse_sheet_meta;
    use super::super::shift::shift_formula;
    use super::*;

    fn a(row: usize, col: usize) -> CellAddr {
        CellAddr { row, col }
    }
    fn sh(csv: &str) -> Sheet {
        Sheet::new(csv, None, "en-US")
    }
    fn disp(s: &Sheet, r: usize, c: usize) -> String {
        s.get(a(r, c)).display
    }
    fn input(s: &Sheet, r: usize, c: usize) -> String {
        s.get(a(r, c)).input
    }
    fn col<'m>(s: &'m Sheet, k: &str) -> Option<&'m ColumnMeta> {
        ordered_get(&s.meta().columns, k)
    }
    fn width(w: f64) -> Option<ColumnMeta> {
        Some(ColumnMeta {
            width: Some(w),
            ..Default::default()
        })
    }
    fn fmt(f: ColumnFormat) -> Option<CellFormat> {
        Some(CellFormat {
            format: Some(f),
            currency: None,
        })
    }

    #[test]
    fn round_trip_fixtures() {
        let fixtures = [
            ("plain", "a,b\n1,2\n"),
            ("no trailing newline", "a,b\n1,2"),
            ("crlf", "a,b\r\n1,2\r\n"),
            ("quoted commas", "\"a,b\",c\n\"x \"\"y\"\" z\",2\n"),
            ("embedded newlines", "\"line1\nline2\",x\n\"c\r\nd\",y\n"),
            ("trailing empties", "a,,\n,,\n1,2,\n"),
            ("blank lines", "a\n\n\nb\n"),
            ("formulas", "1,2,\"=SUM(A1,B1)\"\n"),
            ("mixed", "a\r\nb\nc\r\n"),
            ("empty", ""),
            ("only newline", "\n"),
            ("empty quoted cell", "a,\"\",b\n\"\",\n"),
            ("quoted cell with only quotes", "\"\"\"\",x\n"),
            ("trailing empty cells, no final newline", "a,b,,"),
            ("trailing comma then newline", "a,\n"),
            ("mixed endings, no final newline", "a\r\nb\nc"),
            ("CR only", "a\rb\r"),
            ("quoted embedded CRLF, no final newline", "x,\"p\r\nq\""),
            ("quote in middle of unquoted cell", "a\"b,c\n"),
            ("quoted cell that needs no quotes", "\"plain\",b\n"),
            ("surrounding spaces", " a , b \n"),
            ("blank CRLF lines", "a\r\n\r\n\r\nb\r\n\r\n"),
            ("formula with quoted comma", "\"=SUM(A1,B1)\",1\n"),
        ];
        for (name, text) in fixtures {
            assert_eq!(sh(text).to_csv(), text, "{name}");
        }
    }

    #[test]
    fn unchanged_rows_survive_edits_elsewhere() {
        let mut s = sh("\"a,b\",\"\"\r\n\"x\ny\",\r\nz,,\n");
        s.set(a(2, 0), "q");
        assert_eq!(s.to_csv(), "\"a,b\",\"\"\r\n\"x\ny\",\r\nq\n");
    }

    #[test]
    fn requotes_edited_cells() {
        let mut s = sh("a\r\n");
        s.set(a(0, 1), "he said \"hi\"\nbye");
        assert_eq!(s.to_csv(), "a,\"he said \"\"hi\"\"\nbye\"\r\n");
        assert_eq!(sh(&s.to_csv()).get(a(0, 1)).input, "he said \"hi\"\nbye");
    }

    #[test]
    fn re_emits_only_edited_rows() {
        let mut s = sh("\"a,b\",c\r\n1,2\r\n3,4\r\n");
        s.set(a(1, 0), "9");
        assert_eq!(s.to_csv(), "\"a,b\",c\r\n9,2\r\n3,4\r\n");
    }

    #[test]
    fn quotes_minimally_and_keeps_no_trailing_newline() {
        let mut s = sh("a");
        s.set(a(0, 1), "x,y");
        s.set(a(0, 2), "=SUM(A1,B1)");
        assert_eq!(s.to_csv(), "a,\"x,y\",\"=SUM(A1,B1)\"");
    }

    #[test]
    fn appends_rows_with_dominant_eol() {
        let mut s = sh("a\r\nb\r\n");
        s.set(a(3, 0), "c");
        assert_eq!(s.to_csv(), "a\r\nb\r\n\r\nc\r\n");
    }

    #[test]
    fn trims_trailing_empties_of_edited_rows() {
        let mut s = sh("a,b\n1,2\n");
        s.set(a(1, 1), "");
        s.set(a(1, 0), "");
        assert_eq!(s.to_csv(), "a,b\n");
    }

    #[test]
    fn computes_formulas_and_reports_changed() {
        let mut s = sh("1,2,=A1+B1\n=C1*2\n");
        assert_eq!(s.get(a(0, 2)).value, CellValue::Number(3.0));
        assert_eq!(disp(&s, 1, 0), "6");
        let changed = s.set(a(0, 0), "10");
        for x in [a(0, 0), a(0, 2), a(1, 0)] {
            assert!(changed.contains(&x), "{x:?}");
        }
        assert_eq!(disp(&s, 1, 0), "24");
    }

    #[test]
    fn does_not_report_unchanged_dependents() {
        let mut s = sh("1,=IF(A1>0,1,0)\n");
        assert_eq!(s.set(a(0, 0), "5"), vec![a(0, 0)]);
    }

    #[test]
    fn shows_errors_and_keeps_input() {
        let s = sh("=1/0,=SUM(A1:,=FOO(1)\n");
        assert_eq!(disp(&s, 0, 0), "#DIV/0!");
        assert_eq!(disp(&s, 0, 1), "#VALUE!");
        assert_eq!(disp(&s, 0, 2), "#NAME?");
        assert_eq!(input(&s, 0, 1), "=SUM(A1:");
    }

    #[test]
    fn malformed_formulas_are_replaceable() {
        let mut s = sh("1,2\n");
        for f in [
            "=SUM(A1:", "=FOO(1)", "=1/0", "=(", "=A1+", "=SUM(", "=\"abc", "=)",
        ] {
            s.set(a(0, 2), f);
            let v = s.get(a(0, 2));
            assert_eq!(v.input, f);
            assert!(matches!(v.value, CellValue::Error(_)), "{f}");
            assert!(v.display.starts_with('#'), "{f}");
        }
        s.set(a(0, 2), "=A1+B1");
        assert_eq!(disp(&s, 0, 2), "3");
        assert_eq!(s.to_csv(), "1,2,=A1+B1\n");
    }

    #[test]
    fn errors_propagate_and_clear() {
        let mut s = sh("=1/0,=A1+1,\"=IFERROR(A1,7)\"\n");
        assert_eq!(disp(&s, 0, 1), "#DIV/0!");
        assert_eq!(disp(&s, 0, 2), "7");
        s.set(a(0, 0), "4");
        assert_eq!(disp(&s, 0, 1), "5");
    }

    #[test]
    fn flags_cycles_and_recovers() {
        let mut s = sh("=B1,=A1,=A1+1\n");
        for c in 0..3 {
            assert_eq!(disp(&s, 0, c), "#CYCLE!");
        }
        s.set(a(0, 0), "5");
        assert_eq!(disp(&s, 0, 1), "5");
        assert_eq!(disp(&s, 0, 2), "6");
    }

    #[test]
    fn whole_column_sums_follow_far_edits() {
        let mut s = sh("1,=SUM(A:A)\n2\n");
        assert_eq!(disp(&s, 0, 1), "3");
        s.set(a(499, 0), "10");
        assert_eq!(disp(&s, 0, 1), "13");
        assert_eq!(s.size(), SheetSize { rows: 500, cols: 2 });
    }

    #[test]
    fn size_tracks_edits() {
        let mut s = sh("a,b\nc\n");
        assert_eq!(s.size(), SheetSize { rows: 2, cols: 2 });
        s.set(a(0, 1), "");
        assert_eq!(s.size(), SheetSize { rows: 2, cols: 1 });
        s.set(a(1, 0), "");
        assert_eq!(s.size(), SheetSize { rows: 1, cols: 1 });
    }

    #[test]
    fn escaped_literals_and_dates_display() {
        let s = Sheet::new("'=x,2026-01-05\n", None, "de-DE");
        assert_eq!(disp(&s, 0, 0), "=x");
        assert_eq!(disp(&s, 0, 1), "05.01.2026");
    }

    #[test]
    fn column_formats_and_meta() {
        let mut s = Sheet::new("1234.5\n", None, "de-DE");
        s.set_column_meta(
            0,
            Some(ColumnMeta {
                format: Some(ColumnFormat::Currency),
                currency: Some("EUR".into()),
                ..Default::default()
            }),
        );
        assert_eq!(
            disp(&s, 0, 0).replace(['\u{a0}', '\u{202f}'], " "),
            "1.234,50 €"
        );
        let json: serde_json::Value = serde_json::from_str(&s.to_meta_json().unwrap()).unwrap();
        assert_eq!(json["columns"]["A"]["format"], "currency");
        s.set_column_meta(0, None);
        assert_eq!(s.to_meta_json(), None);
    }

    #[test]
    fn set_many_recalculates_once() {
        let mut s = sh("=SUM(A1:A3)\n");
        let before = s.recalcs.get();
        s.set_many(&[
            (a(0, 0), "1".into()),
            (a(1, 0), "2".into()),
            (a(2, 0), "3".into()),
        ]);
        assert_eq!(s.recalcs.get() - before, 1);
        assert_eq!(disp(&s, 0, 0), "1");
    }

    #[test]
    fn today_is_overridable() {
        let s = sh("=TODAY()\n").with_today(46000.0);
        assert_eq!(s.get(a(0, 0)).value, CellValue::Number(46000.0));
    }

    #[test]
    fn delete_over_referenced_row() {
        let mut s = sh("1,=A2\n2,=SUM(A1:A10)\n3\n4\n5\n6\n");
        s.delete_rows(1, 1);
        assert_eq!(input(&s, 0, 1), "=#REF!");
        assert_eq!(disp(&s, 0, 1), "#REF!");
        let mut t = sh("1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n=SUM(A1:A10)\n");
        t.delete_rows(4, 1);
        assert_eq!(input(&t, 9, 0), "=SUM(A1:A9)");
        assert_eq!(disp(&t, 9, 0), "50");
    }

    #[test]
    fn delete_across_range_end_and_start() {
        let mut s = sh("1\n2\n3\n4\n=SUM(A2:A4)\n");
        s.delete_rows(2, 2);
        assert_eq!(input(&s, 2, 0), "=SUM(A2:A2)");
        assert_eq!(disp(&s, 2, 0), "2");
        let mut s = sh("1\n2\n3\n4\n=SUM(A2:A4)\n");
        s.delete_rows(0, 2);
        assert_eq!(input(&s, 2, 0), "=SUM(A1:A2)");
        assert_eq!(disp(&s, 2, 0), "7");
    }

    #[test]
    fn deleting_a_whole_range_gives_ref() {
        let mut s = sh("1\n2\n3\n=SUM(A1:A2)\n");
        s.delete_rows(0, 2);
        assert_eq!(disp(&s, 1, 0), "#REF!");
        assert_eq!(input(&s, 1, 0), "=SUM(#REF!)");
    }

    #[test]
    fn column_delete_shrinks_or_refs() {
        let mut s = sh("1,2,3,4,=SUM(B1:D1),=SUM(B1:C1)\n");
        s.delete_cols(2, 2);
        assert_eq!(input(&s, 0, 2), "=SUM(B1:B1)");
        assert_eq!(disp(&s, 0, 2), "2");
        assert_eq!(input(&s, 0, 3), "=SUM(B1:B1)");
        s.delete_cols(1, 1);
        assert_eq!(disp(&s, 0, 1), "#REF!");
        assert_eq!(disp(&s, 0, 2), "#REF!");
    }

    #[test]
    fn ref_propagates_and_clears() {
        let mut s = sh("1,=A1,=B1+1\n");
        s.delete_cols(0, 1);
        assert_eq!(disp(&s, 0, 0), "#REF!");
        assert_eq!(disp(&s, 0, 1), "#REF!");
        s.set(a(0, 0), "=1");
        assert_eq!(disp(&s, 0, 1), "2");
    }

    #[test]
    fn insert_rows_shifts_and_expands() {
        let mut s = sh("1\n2\n=SUM(A1:A2)+A2\n");
        s.insert_rows(1, 1);
        assert_eq!(input(&s, 3, 0), "=SUM(A1:A3)+A3");
        assert_eq!(disp(&s, 3, 0), "5");
    }

    #[test]
    fn insert_cols_shifts_formulas_and_sidecar_keys() {
        let mut s = sh("1,2,=C1\n");
        s.set_column_meta(2, width(150.0));
        s.insert_cols(1, 1);
        assert_eq!(input(&s, 0, 3), "=D1");
        assert_eq!(col(&s, "D"), width(150.0).as_ref());
        assert_eq!(col(&s, "C"), None);
    }

    #[test]
    fn delete_cols_removes_keys_and_rewrites() {
        let mut s = sh("1,2,3,=C1\n");
        s.set_column_meta(1, width(99.0));
        s.delete_cols(1, 1);
        assert_eq!(input(&s, 0, 2), "=B1");
        assert!(s.meta().columns.is_empty());
        s.delete_cols(1, 1);
        assert_eq!(disp(&s, 0, 1), "#REF!");
    }

    #[test]
    fn structure_edits_only_dirty_changed_rows() {
        let mut s = sh("1\r\n=A1\r\n3\r\n");
        s.insert_rows(2, 1);
        assert_eq!(s.to_csv(), "1\r\n=A1\r\n\r\n3\r\n");
    }

    #[test]
    fn shift_formula_cases() {
        assert_eq!(shift_formula("=A1+$B$1", 1, 1), "=B2+$B$1");
        assert_eq!(shift_formula("=SUM(A1:B2)", 1, 0), "=SUM(A2:B3)");
        assert_eq!(shift_formula("=A$1+$A1", 2, 2), "=C$1+$A3");
        assert_eq!(shift_formula("=A1", -1, 0), "=#REF!");
        assert_eq!(shift_formula("=B:B", 5, 1), "=C:C");
        assert_eq!(
            shift_formula("=LOG10(A1)&\"A1\"", 1, 0),
            "=LOG10(A2)&\"A1\""
        );
        assert_eq!(shift_formula("text", 1, 1), "text");
        assert_eq!(shift_formula("=A1&\"abc", 1, 1), "=A1&\"abc");
    }

    #[test]
    fn rewrite_for_structure_cases() {
        let op = |axis, at, count, kind| StructureOp {
            axis,
            at,
            count,
            kind,
        };
        let del = op(Axis::Col, 1, 1, StructureKind::Delete);
        assert_eq!(rewrite_for_structure("=A1+B1+C1", &del), "=A1+#REF!+B1");
        assert_eq!(rewrite_for_structure("=B:D", &del), "=B:C");
        let ins = op(Axis::Row, 0, 2, StructureKind::Insert);
        assert_eq!(rewrite_for_structure("=A1", &ins), "=A3");
        assert_eq!(rewrite_for_structure("=B:B", &ins), "=B:B");
    }

    #[test]
    fn cell_format_wins_over_column_format() {
        let mut s = sh("0.5,0.5\n0.5,0.5\n");
        s.set_cell_format(a(0, 0), fmt(ColumnFormat::Percent));
        assert_eq!(s.cell_format(a(0, 0)), fmt(ColumnFormat::Percent));
        let pct = |d: String| {
            let t = d.replace(['\u{a0}', '\u{202f}'], " ");
            t == "50%" || t == "50 %"
        };
        assert!(pct(disp(&s, 0, 0)));
        assert_eq!(disp(&s, 1, 0), "0.5");
        s.set_column_meta(
            1,
            Some(ColumnMeta {
                format: Some(ColumnFormat::Integer),
                ..Default::default()
            }),
        );
        s.set_cell_format(a(0, 1), fmt(ColumnFormat::Percent));
        assert!(pct(disp(&s, 0, 1)));
        assert_eq!(disp(&s, 1, 1), "1");
    }

    #[test]
    fn cell_formats_round_trip_through_sidecar() {
        let mut s = sh("1\n");
        assert_eq!(s.to_meta_json(), None);
        let f = Some(CellFormat {
            format: Some(ColumnFormat::Currency),
            currency: Some("USD".into()),
        });
        s.set_cell_format(a(2, 1), f.clone());
        let json = s.to_meta_json().unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(
            v["cells"],
            serde_json::json!({"B3": {"format": "currency", "currency": "USD"}})
        );
        let mut t = Sheet::new("1\n", Some(parse_sheet_meta(Some(&json))), "en-US");
        assert_eq!(t.cell_format(a(2, 1)), f);
        t.set_cell_format(a(2, 1), None);
        assert_eq!(t.to_meta_json(), None);
    }

    #[test]
    fn invalid_cell_entries_ignored_when_parsing() {
        let m = parse_sheet_meta(Some(
            r#"{"version":1,"columns":{},"cells":{"B3":{"format":"nope"},"x":{"format":"date"},"C1":{"format":"date"}}}"#,
        ));
        assert_eq!(
            m.cells,
            Some(vec![("C1".to_string(), fmt(ColumnFormat::Date).unwrap())])
        );
    }

    #[test]
    fn cell_formats_move_and_drop_with_structure() {
        let mut s = sh("a,b,c\nd,e,f\ng,h,i\n");
        s.set_cell_format(a(1, 1), fmt(ColumnFormat::Percent));
        s.set_cell_format(a(2, 2), fmt(ColumnFormat::Date));
        let cells = |s: &Sheet| s.meta().cells.clone().unwrap_or_default();
        let e = |k: &str, f| (k.to_string(), fmt(f).unwrap());
        s.insert_rows(0, 2);
        assert_eq!(
            cells(&s),
            vec![e("B4", ColumnFormat::Percent), e("C5", ColumnFormat::Date)]
        );
        s.delete_rows(3, 1);
        assert_eq!(cells(&s), vec![e("C4", ColumnFormat::Date)]);
        s.insert_cols(0, 1);
        assert_eq!(cells(&s), vec![e("D4", ColumnFormat::Date)]);
        s.delete_cols(2, 2);
        assert_eq!(s.to_meta_json(), None);
    }

    fn generate(rows: usize, cols: usize) -> String {
        let mut lines: Vec<String> = (0..rows)
            .map(|r| {
                (0..cols)
                    .map(|c| {
                        if c >= 3 && (r * cols + c).is_multiple_of(10) {
                            format!("\"=SUM(A{0}:C{0})\"", r + 1)
                        } else {
                            format!("{}.5", (r * 31 + c * 7) % 1000)
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .collect();
        lines[0] = format!("{},\"=SUM(A:A)\"", lines[0]);
        format!("{}\n", lines.join("\n"))
    }

    #[test]
    fn perf_light_10k_by_26() {
        let csv = generate(10_000, 26);
        let t0 = std::time::Instant::now();
        let mut s = sh(&csv);
        let build = t0.elapsed();
        assert_eq!(s.size().rows, 10_000);
        let t1 = std::time::Instant::now();
        let changed = s.set(a(5000, 0), "12345").len();
        let edit = t1.elapsed();
        eprintln!("build {build:?}, edit {edit:?}, {changed} changed");
        assert!(changed > 1);
        assert!(build.as_secs_f64() < 5.0, "build {build:?}");
        assert!(edit.as_secs_f64() < 1.0, "edit {edit:?}");
        assert_eq!(sh(&csv).to_csv(), csv);
    }
}
