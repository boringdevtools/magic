//! Use cases `csv`: show (filter, sort, page) and add rows of any `*.csv`.

use serde_json::{Map, Value, json};

use super::{Ctx, Outcome};
use crate::error::KhError;
use crate::formats::csv::{
    CSV_PAGE_SIZE, CsvFilters, CsvSort, Direction, csv_table_rows, detect_separator, page_csv_rows,
    parse_csv_table, serialize_row,
};

/// What `kh csv show` asks for. Columns are 1-based numbers or header names.
#[derive(Debug, Default, Clone)]
pub struct ShowInput {
    /// `COLUMN=TEXT`: the cell contains TEXT, case-insensitive.
    pub filters: Vec<String>,
    /// `COLUMN` or `COLUMN:desc` / `COLUMN:asc`.
    pub sort: Option<String>,
    /// 1-based, clamped.
    pub page: Option<usize>,
}

fn column(headers: &[String], spec: &str) -> Result<usize, KhError> {
    if let Some(i) = headers.iter().position(|h| h.eq_ignore_ascii_case(spec)) {
        return Ok(i);
    }
    match spec.parse::<usize>() {
        Ok(n) if (1..=headers.len()).contains(&n) => Ok(n - 1),
        _ => Err(KhError::Usage(format!(
            "{spec}: no such column (headers: {})",
            headers.join(", ")
        ))),
    }
}

fn read_text(cx: &Ctx, path: &str) -> Result<String, KhError> {
    match cx.store.read(path)? {
        Some(f) => Ok(f.text()?.to_string()),
        None => Err(KhError::NotFound(format!("{path}: no such file"))),
    }
}

/// The rows of one page as objects (`row` = 1-based position in the file, `values` by header).
pub fn show(cx: &Ctx, path: &str, input: &ShowInput) -> Result<Vec<Value>, KhError> {
    let content = read_text(cx, path)?;
    let table = parse_csv_table(&content, None);
    let mut filters = CsvFilters::new();
    for f in &input.filters {
        let (col, text) = f
            .split_once('=')
            .ok_or_else(|| KhError::Usage(format!("{f}: filter is COLUMN=TEXT")))?;
        filters.insert(column(&table.headers, col)?, text.to_string());
    }
    let sort = match &input.sort {
        None => None,
        Some(s) => {
            let (col, dir) = s.rsplit_once(':').unwrap_or((s, "asc"));
            let direction = match dir {
                "asc" => Direction::Asc,
                "desc" => Direction::Desc,
                _ => return Err(KhError::Usage(format!("{s}: direction is asc or desc"))),
            };
            Some(CsvSort {
                key: column(&table.headers, col)?,
                direction,
            })
        }
    };
    // Keep the file position through filter and sort.
    let indexed: Vec<Vec<String>> = table
        .rows
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let mut r = r.clone();
            r.push((i + 1).to_string());
            r
        })
        .collect();
    let width = table.headers.len();
    let rows = csv_table_rows(&indexed, &filters, sort);
    let total = rows.len();
    let page = page_csv_rows(
        &rows,
        input.page.unwrap_or(1).saturating_sub(1),
        CSV_PAGE_SIZE,
    );
    Ok(page
        .rows
        .iter()
        .map(|r| {
            let row_no = r.last().cloned().unwrap_or_default();
            let cells = &r[..r.len() - 1];
            let mut values = Map::new();
            for (i, h) in table.headers.iter().enumerate() {
                values
                    .entry(h.clone())
                    .or_insert_with(|| json!(cells.get(i).cloned().unwrap_or_default()));
            }
            let mut m = Map::new();
            m.insert("kind".into(), "csv".into());
            m.insert("path".into(), path.into());
            m.insert(
                "id".into(),
                cells.first().cloned().unwrap_or_default().into(),
            );
            m.insert("row".into(), row_no.parse::<u64>().unwrap_or(0).into());
            m.insert("values".into(), Value::Object(values));
            if cells.len() > width {
                m.insert("extra".into(), json!(cells[width..]));
            }
            m.insert("page".into(), (page.page + 1).into());
            m.insert("pages".into(), page.total_pages.into());
            m.insert("total".into(), total.into());
            Value::Object(m)
        })
        .collect())
}

/// Appends one row; the file (with its header) must exist. Other lines stay byte for byte.
pub fn add(cx: &Ctx, path: &str, cells: &[String]) -> Result<Outcome, KhError> {
    let msg = cx.message(format!("kh: csv add {path}"));
    let commit = cx.store.edit(path, &msg, &|old| {
        let old = old.ok_or_else(|| KhError::NotFound(format!("{path}: no such file")))?;
        let text = std::str::from_utf8(old)
            .map_err(|_| KhError::Invalid("file is not UTF-8 text".into()))?;
        let table = parse_csv_table(text, None);
        if table.headers.is_empty() {
            return Err(KhError::Invalid(format!("{path}: no header line")));
        }
        if cells.len() > table.headers.len() {
            return Err(KhError::Invalid(format!(
                "{} cells for {} columns",
                cells.len(),
                table.headers.len()
            )));
        }
        let mut cells = cells.to_vec();
        cells.resize(table.headers.len(), String::new());
        let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let mut new = text.to_string();
        if !new.ends_with('\n') {
            new.push_str(eol);
        }
        new.push_str(&serialize_row(&cells, detect_separator(text)));
        new.push_str(eol);
        Ok(new.into_bytes())
    })?;
    Ok(Outcome::new("csv.add")
        .committed(&commit)
        .path(path)
        .with("cells", json!(cells)))
}
