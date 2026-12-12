//! Shared sheet types (port of `sheet/types.ts`): cell addresses, values, formats and the sidecar meta.

use super::addr::CellAddr;

/// Spreadsheet error codes; `as_str` gives the display text (`#REF!` ...).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SheetErrorCode {
    Ref,
    DivZero,
    Value,
    Name,
    NA,
    Cycle,
}

impl SheetErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ref => "#REF!",
            Self::DivZero => "#DIV/0!",
            Self::Value => "#VALUE!",
            Self::Name => "#NAME?",
            Self::NA => "#N/A",
            Self::Cycle => "#CYCLE!",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "#REF!" => Self::Ref,
            "#DIV/0!" => Self::DivZero,
            "#VALUE!" => Self::Value,
            "#NAME?" => Self::Name,
            "#N/A" => Self::NA,
            "#CYCLE!" => Self::Cycle,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum CellValue {
    Empty,
    Number(f64),
    String(String),
    Boolean(bool),
    Error(SheetErrorCode),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ColumnFormat {
    Number,
    Integer,
    Currency,
    Percent,
    Date,
    Text,
}

impl ColumnFormat {
    pub const ALL: [ColumnFormat; 6] = [
        Self::Number,
        Self::Integer,
        Self::Currency,
        Self::Percent,
        Self::Date,
        Self::Text,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Number => "number",
            Self::Integer => "integer",
            Self::Currency => "currency",
            Self::Percent => "percent",
            Self::Date => "date",
            Self::Text => "text",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.as_str() == s)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ColumnMeta {
    pub width: Option<f64>,
    pub format: Option<ColumnFormat>,
    /// ISO 4217, only for `Currency`; default EUR.
    pub currency: Option<String>,
}

/// Per-cell format (wins over the column's); keyed by A1 address in `SheetMeta::cells`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CellFormat {
    pub format: Option<ColumnFormat>,
    pub currency: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Freeze {
    pub rows: Option<f64>,
    pub cols: Option<f64>,
}

/// Insertion-ordered string-keyed map (JS object key order is kept in the sidecar file).
pub type OrderedMap<V> = Vec<(String, V)>;

pub fn ordered_get<'a, V>(m: &'a OrderedMap<V>, key: &str) -> Option<&'a V> {
    m.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

/// Replaces in place (keeping position) or appends.
pub fn ordered_set<V>(m: &mut OrderedMap<V>, key: &str, value: V) {
    match m.iter_mut().find(|(k, _)| k == key) {
        Some(slot) => slot.1 = value,
        None => m.push((key.to_string(), value)),
    }
}

pub fn ordered_remove<V>(m: &mut OrderedMap<V>, key: &str) -> Option<V> {
    let i = m.iter().position(|(k, _)| k == key)?;
    Some(m.remove(i).1)
}

/// Contents of the optional `name.sheet.json` sidecar. Unknown top-level fields are kept in
/// `extra` (in file order; nested objects are `serde_json::Value`).
#[derive(Debug, Clone, PartialEq)]
pub struct SheetMeta {
    pub version: u32,
    /// Keyed by column letters ("A", "B", ... "AA").
    pub columns: OrderedMap<ColumnMeta>,
    /// Per-cell formats keyed by A1 address ("B3"); win over the column format.
    pub cells: Option<OrderedMap<CellFormat>>,
    pub freeze: Option<Freeze>,
    pub extra: Option<OrderedMap<serde_json::Value>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CellView {
    /// Raw input as stored in the file (canonical: `.` decimal, ISO dates, `,` arg separators).
    pub input: String,
    pub value: CellValue,
    /// Display string in the given locale with column format applied.
    pub display: String,
}

/// Used range size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SheetSize {
    pub rows: usize,
    pub cols: usize,
}

pub trait SheetModel {
    /// Used range: rows/cols containing any non-empty input.
    fn size(&self) -> SheetSize;
    fn get(&self, addr: CellAddr) -> CellView;
    /// Sets canonical input; returns every address whose value changed (incl. addr).
    fn set(&mut self, addr: CellAddr, input: &str) -> Vec<CellAddr>;
    /// Batch set (paste, fill) with a single recalculation.
    fn set_many(&mut self, cells: &[(CellAddr, String)]) -> Vec<CellAddr>;
    fn insert_rows(&mut self, at: usize, count: usize);
    fn delete_rows(&mut self, at: usize, count: usize);
    fn insert_cols(&mut self, at: usize, count: usize);
    fn delete_cols(&mut self, at: usize, count: usize);
    fn meta(&self) -> &SheetMeta;
    fn set_column_meta(&mut self, col: usize, meta: Option<ColumnMeta>);
    /// Sets or (with `None`) clears the cell's own format.
    fn set_cell_format(&mut self, addr: CellAddr, f: Option<CellFormat>);
    fn cell_format(&self, addr: CellAddr) -> Option<CellFormat>;
    fn to_csv(&self) -> String;
    /// Sidecar JSON, or `None` when meta is all defaults.
    fn to_meta_json(&self) -> Option<String>;
}

#[derive(Debug, Clone, Default)]
pub struct CreateSheetOptions {
    pub meta: Option<SheetMeta>,
    /// BCP 47 locale for display/input parsing, e.g. "de-DE".
    pub locale: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_codes_round_trip() {
        for c in [
            SheetErrorCode::Ref,
            SheetErrorCode::DivZero,
            SheetErrorCode::Value,
            SheetErrorCode::Name,
            SheetErrorCode::NA,
            SheetErrorCode::Cycle,
        ] {
            assert_eq!(SheetErrorCode::parse(c.as_str()), Some(c));
        }
        assert_eq!(SheetErrorCode::DivZero.as_str(), "#DIV/0!");
        assert_eq!(SheetErrorCode::parse("#X"), None);
    }

    #[test]
    fn formats_round_trip_and_ordered_map() {
        for f in ColumnFormat::ALL {
            assert_eq!(ColumnFormat::parse(f.as_str()), Some(f));
        }
        assert_eq!(ColumnFormat::parse("bogus"), None);
        let mut m: OrderedMap<i32> = vec![];
        ordered_set(&mut m, "B", 1);
        ordered_set(&mut m, "A", 2);
        ordered_set(&mut m, "B", 3);
        assert_eq!(m, vec![("B".into(), 3), ("A".into(), 2)]);
        assert_eq!(ordered_get(&m, "A"), Some(&2));
        assert_eq!(ordered_remove(&mut m, "B"), Some(3));
        assert_eq!(m.len(), 1);
    }
}
