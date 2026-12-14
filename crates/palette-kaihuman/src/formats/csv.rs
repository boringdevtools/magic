//! Generic CSV: RFC 4180 parser and the table logic (filter, sort, page) of the CSV views.
//!
//! Port of REF `formats/csv.ts`.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use serde_json::Value;

/// Rows shown per page by the CSV table views.
pub const CSV_PAGE_SIZE: usize = 50;

/// RFC 4180-ish: quoted fields, `""` escapes, CRLF, newlines inside quotes; a trailing newline
/// adds no row.
pub fn parse_csv(text: &str, delimiter: char) -> Vec<Vec<String>> {
    let chars: Vec<char> = text.chars().collect();
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut touched = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if quoted {
            if c == '"' {
                if chars.get(i + 1) == Some(&'"') {
                    field.push('"');
                    i += 1;
                } else {
                    quoted = false;
                }
            } else {
                field.push(c);
            }
        } else if c == '"' {
            quoted = true;
            touched = true;
        } else if c == delimiter {
            row.push(std::mem::take(&mut field));
            touched = true;
        } else if c == '\n' || c == '\r' {
            if c == '\r' && chars.get(i + 1) == Some(&'\n') {
                i += 1;
            }
            row.push(std::mem::take(&mut field));
            rows.push(std::mem::take(&mut row));
            touched = false;
        } else {
            field.push(c);
            touched = true;
        }
        i += 1;
    }
    if touched || !field.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

/// One row as a line (no line end): a cell is quoted when it holds the delimiter, a quote or a
/// line break.
pub fn serialize_row(cells: &[String], delimiter: char) -> String {
    cells
        .iter()
        .map(|c| {
            if c.contains([delimiter, '"', '\n', '\r']) {
                format!("\"{}\"", c.replace('"', "\"\""))
            } else {
                c.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(&delimiter.to_string())
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CsvTableData {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Asc,
    Desc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CsvSort {
    pub key: usize,
    pub direction: Direction,
}

/// Column index -> case-insensitive substring; empty filters are absent.
pub type CsvFilters = BTreeMap<usize, String>;

/// True for cells holding structured data (shown as JSON and expandable).
pub fn is_complex_cell(v: &Value) -> bool {
    v.is_object() || v.is_array()
}

/// What a cell shows in a table: structured values as clipped JSON, everything else as text.
pub fn csv_cell_text(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Object(_) | Value::Array(_) => {
            let s = v.to_string();
            if s.chars().count() > 60 {
                format!("{}…", s.chars().take(60).collect::<String>())
            } else {
                s
            }
        }
        other => other.to_string(),
    }
}

fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

/// Splits on `separator` outside `[...]`, so `[title:X;unit:Y]` stays whole.
fn split_header(line: &str, separator: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut cur = String::new();
    for c in line.chars() {
        if c == '[' {
            depth += 1;
        } else if c == ']' && depth > 0 {
            depth -= 1;
        }
        if c == separator && depth == 0 {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out
}

/// `ColName[title:X;unit:Y]` -> `ColName`.
pub fn strip_header_meta(header: &str) -> String {
    let trimmed = js_trim(header);
    match trimmed.find('[') {
        Some(i) if i > 0 => js_trim(&trimmed[..i]).to_string(),
        _ => trimmed.to_string(),
    }
}

/// `line` without its `[...]` spans.
fn without_brackets(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(i) = rest.find('[') {
        match rest[i..].find(']') {
            Some(j) => {
                out.push_str(&rest[..i]);
                rest = &rest[i + j + 1..];
            }
            None => break,
        }
    }
    out.push_str(rest);
    out
}

/// The separator of a CSV: `;` or `,`, detected on the header with bracket metadata ignored.
pub fn detect_separator(content: &str) -> char {
    let first = content
        .split('\n')
        .map(js_trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    if without_brackets(first).contains(';') {
        ';'
    } else {
        ','
    }
}

/// Parses widget/generic CSV text for table display. The separator is `;` or `,` unless
/// `delimiter` is given; header metadata is stripped.
pub fn parse_csv_table(content: &str, delimiter: Option<char>) -> CsvTableData {
    let lines: Vec<&str> = content
        .split('\n')
        .map(js_trim)
        .filter(|l| !l.is_empty())
        .collect();
    let Some(first) = lines.first() else {
        return CsvTableData::default();
    };
    let separator = delimiter.unwrap_or_else(|| detect_separator(content));
    let headers = split_header(first, separator)
        .iter()
        .map(|h| strip_header_meta(h))
        .collect();
    let rows = parse_csv(&lines[1..].join("\n"), separator)
        .into_iter()
        .map(|r| r.iter().map(|c| js_trim(c).to_string()).collect())
        .collect();
    CsvTableData { headers, rows }
}

pub fn filter_csv_rows(rows: &[Vec<String>], filters: &CsvFilters) -> Vec<Vec<String>> {
    let active: Vec<(&usize, String)> = filters
        .iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, v)| (k, v.to_lowercase()))
        .collect();
    rows.iter()
        .filter(|row| {
            active.iter().all(|(col, value)| {
                row.get(**col)
                    .map(|c| c.to_lowercase())
                    .unwrap_or_default()
                    .contains(value.as_str())
            })
        })
        .cloned()
        .collect()
}

/// `parseFloat`: the longest numeric prefix, `None` for NaN.
fn parse_float(s: &str) -> Option<f64> {
    let s = js_trim(s);
    let b = s.as_bytes();
    let mut i = 0;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        i += 1;
    }
    let digits_from = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    let mut digits = i - digits_from;
    if i < b.len() && b[i] == b'.' {
        let mut j = i + 1;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        digits += j - i - 1;
        if digits > 0 {
            i = j;
        }
    }
    if digits == 0 {
        return None;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let mut j = i + 1;
        if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
            j += 1;
        }
        let from = j;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        if j > from {
            i = j;
        }
    }
    s[..i].parse().ok()
}

/// A stand-in for `localeCompare`: case-insensitive order, lower case before upper on ties.
fn locale_compare(a: &str, b: &str) -> Ordering {
    a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| {
        for (x, y) in a.chars().zip(b.chars()) {
            if x != y {
                return match (x.is_lowercase(), y.is_lowercase()) {
                    (true, false) => Ordering::Less,
                    (false, true) => Ordering::Greater,
                    _ => x.cmp(&y),
                };
            }
        }
        Ordering::Equal
    })
}

/// Numeric when both cells parse as numbers, otherwise locale string order. Stable; input
/// untouched.
pub fn sort_csv_rows(rows: &[Vec<String>], sort: Option<CsvSort>) -> Vec<Vec<String>> {
    let mut out = rows.to_vec();
    let Some(sort) = sort else {
        return out;
    };
    let cell = |r: &Vec<String>| r.get(sort.key).cloned().unwrap_or_default();
    out.sort_by(|a, b| {
        let (x, y) = (cell(a), cell(b));
        let ord = match (parse_float(&x), parse_float(&y)) {
            (Some(nx), Some(ny)) => nx.partial_cmp(&ny).unwrap_or(Ordering::Equal),
            _ => locale_compare(&x, &y),
        };
        if sort.direction == Direction::Asc {
            ord
        } else {
            ord.reverse()
        }
    });
    out
}

/// Header tap: a new column sorts ascending, the same column flips direction.
pub fn next_csv_sort(current: Option<CsvSort>, key: usize) -> CsvSort {
    let flip = current.is_some_and(|c| c.key == key && c.direction == Direction::Asc);
    CsvSort {
        key,
        direction: if flip {
            Direction::Desc
        } else {
            Direction::Asc
        },
    }
}

/// Sets or (for an empty value) removes one column's filter.
pub fn set_csv_filter(filters: &CsvFilters, key: usize, value: &str) -> CsvFilters {
    let mut next = filters.clone();
    if value.is_empty() {
        next.remove(&key);
    } else {
        next.insert(key, value.to_string());
    }
    next
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsvPage {
    pub rows: Vec<Vec<String>>,
    /// Zero-based, clamped to the valid range.
    pub page: usize,
    pub total_pages: usize,
}

pub fn page_csv_rows(rows: &[Vec<String>], page: usize, size: usize) -> CsvPage {
    let size = size.max(1);
    let total_pages = rows.len().div_ceil(size).max(1);
    let safe = page.min(total_pages - 1);
    let from = (safe * size).min(rows.len());
    let to = ((safe + 1) * size).min(rows.len());
    CsvPage {
        rows: rows[from..to].to_vec(),
        page: safe,
        total_pages,
    }
}

/// Filter, then sort: the order the table applies them.
pub fn csv_table_rows(
    rows: &[Vec<String>],
    filters: &CsvFilters,
    sort: Option<CsvSort>,
) -> Vec<Vec<String>> {
    sort_csv_rows(&filter_csv_rows(rows, filters), sort)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn s(rows: &[&[&str]]) -> Vec<Vec<String>> {
        rows.iter()
            .map(|r| r.iter().map(|c| c.to_string()).collect())
            .collect()
    }

    fn sample() -> Vec<Vec<String>> {
        s(&[&["b", "10"], &["a", "9"], &["c", "100"]])
    }

    fn col(rows: &[Vec<String>], n: usize) -> Vec<&str> {
        rows.iter().map(|r| r[n].as_str()).collect()
    }

    #[test]
    fn strips_header_metadata_and_detects_separator() {
        assert_eq!(
            parse_csv_table("Name[title:X;unit:Y],Qty\na,1\n\nb,2", None),
            CsvTableData {
                headers: vec!["Name".into(), "Qty".into()],
                rows: s(&[&["a", "1"], &["b", "2"]]),
            }
        );
        assert_eq!(
            parse_csv_table("A;B\n1,5;2", None).rows,
            s(&[&["1,5", "2"]])
        );
        assert_eq!(
            parse_csv_table("a\tb\n1\t2", Some('\t')).headers,
            vec!["a", "b"]
        );
        assert_eq!(parse_csv_table("", None), CsvTableData::default());
    }

    #[test]
    fn sorts_numerically_when_possible_and_flips_direction() {
        let asc = |key| {
            Some(CsvSort {
                key,
                direction: Direction::Asc,
            })
        };
        assert_eq!(
            col(&sort_csv_rows(&sample(), asc(1)), 1),
            vec!["9", "10", "100"]
        );
        let desc = Some(CsvSort {
            key: 0,
            direction: Direction::Desc,
        });
        assert_eq!(col(&sort_csv_rows(&sample(), desc), 0), vec!["c", "b", "a"]);
        assert_eq!(sort_csv_rows(&sample(), None), sample());
        let first = next_csv_sort(None, 0);
        assert_eq!(first, asc(0).unwrap());
        let second = next_csv_sort(Some(first), 0);
        assert_eq!(second.direction, Direction::Desc);
        assert_eq!(next_csv_sort(Some(second), 0).direction, Direction::Asc);
        assert_eq!(next_csv_sort(Some(first), 1), asc(1).unwrap());
    }

    #[test]
    fn filters_case_insensitively_and_clears_empty_filters() {
        let f = |pairs: &[(usize, &str)]| -> CsvFilters {
            pairs.iter().map(|(k, v)| (*k, v.to_string())).collect()
        };
        assert_eq!(
            filter_csv_rows(&sample(), &f(&[(0, "A")])),
            s(&[&["a", "9"]])
        );
        assert!(filter_csv_rows(&sample(), &f(&[(0, "a"), (1, "1")])).is_empty());
        assert_eq!(set_csv_filter(&f(&[(0, "x")]), 0, ""), f(&[]));
        assert_eq!(set_csv_filter(&f(&[]), 1, "y"), f(&[(1, "y")]));
    }

    #[test]
    fn pages_by_50_and_clamps() {
        let many: Vec<Vec<String>> = (0..120).map(|i| vec![i.to_string()]).collect();
        assert_eq!(page_csv_rows(&many, 0, CSV_PAGE_SIZE).rows.len(), 50);
        assert_eq!(page_csv_rows(&many, 2, CSV_PAGE_SIZE).rows.len(), 20);
        let p = page_csv_rows(&many, 9, CSV_PAGE_SIZE);
        assert_eq!((p.page, p.total_pages), (2, 3));
        let p = page_csv_rows(&[], 3, CSV_PAGE_SIZE);
        assert_eq!((p.page, p.total_pages), (0, 1));
    }

    #[test]
    fn shows_complex_cells_as_clipped_json() {
        assert_eq!(csv_cell_text(&json!({"a": 1})), r#"{"a":1}"#);
        assert_eq!(csv_cell_text(&Value::Null), "");
        assert_eq!(
            csv_cell_text(&json!({"k": "x".repeat(100)}))
                .chars()
                .count(),
            61
        );
        assert!(is_complex_cell(&json!([1])));
        assert!(!is_complex_cell(&json!("x")));
    }

    #[test]
    fn parses_plain_rows_and_ignores_a_trailing_newline() {
        assert_eq!(parse_csv("a,b\n1,2\n", ','), s(&[&["a", "b"], &["1", "2"]]));
    }

    #[test]
    fn handles_quotes_escapes_crlf_and_newlines_in_quotes() {
        assert_eq!(
            parse_csv("a,\"b,\"\"c\"\"\"\r\n\"x\ny\",\r\n", ','),
            s(&[&["a", "b,\"c\""], &["x\ny", ""]])
        );
    }

    #[test]
    fn supports_other_delimiters_and_empty_input() {
        assert_eq!(parse_csv("a\tb", '\t'), s(&[&["a", "b"]]));
        assert!(parse_csv("", ',').is_empty());
    }

    #[test]
    fn keeps_empty_trailing_fields_and_blank_lines_as_single_empty_rows() {
        assert_eq!(parse_csv("a,\n\nb", ','), s(&[&["a", ""], &[""], &["b"]]));
    }

    #[test]
    fn serializes_rows_with_quoting() {
        let row = vec!["a,b".to_string(), "q\"x".into(), "plain".into()];
        assert_eq!(serialize_row(&row, ','), "\"a,b\",\"q\"\"x\",plain");
        assert_eq!(parse_csv(&serialize_row(&row, ','), ','), vec![row]);
        assert_eq!(serialize_row(&["a,b".into()], ';'), "a,b");
    }
}
