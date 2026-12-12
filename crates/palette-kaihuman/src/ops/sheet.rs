//! Use cases `sheet`: one fn per UI action, `(&Ctx, input) -> Result<Outcome, KhError>`. Owner: E3 (docs/plans/kh-cli-plan.md section 7).
//! Files are `*.sheet.csv` with an optional `*.sheet.json` sidecar (column/cell formats).

use serde_json::{Value, json};

use super::{Ctx, Outcome};
use crate::error::KhError;
use crate::formats::sheet::addr::{
    CellAddr, MAX_COLS, MAX_ROWS, col_to_letters, letters_to_col, parse_a1, to_a1,
};
use crate::formats::sheet::meta::parse_sheet_meta;
use crate::formats::sheet::model::Sheet;
use crate::formats::sheet::types::{CellFormat, CellValue, ColumnFormat, ColumnMeta};
use crate::store::{Edits, File};

const SUFFIX: &str = ".sheet.csv";

/// The sidecar of `name.sheet.csv`.
pub fn meta_path(path: &str) -> String {
    format!("{}.json", path.strip_suffix(".csv").unwrap_or(path))
}

fn check(path: &str) -> Result<(), KhError> {
    if path.ends_with(SUFFIX) {
        Ok(())
    } else {
        Err(KhError::Usage(format!("{path}: not a *{SUFFIX} file")))
    }
}

fn text(f: &Option<File>) -> Result<String, KhError> {
    match f {
        Some(f) => Ok(f.text()?.to_string()),
        None => Ok(String::new()),
    }
}

fn load(files: &[Option<File>], locale: &str) -> Result<Sheet, KhError> {
    let meta = match &files[1] {
        Some(f) => Some(parse_sheet_meta(Some(f.text()?))),
        None => None,
    };
    Ok(Sheet::new(&text(&files[0])?, meta, locale))
}

fn cell_arg(s: &str) -> Result<CellAddr, KhError> {
    parse_a1(&s.to_ascii_uppercase())
        .ok_or_else(|| KhError::Usage(format!("{s}: not a cell address (A1)")))
}

fn col_arg(s: &str) -> Result<usize, KhError> {
    if s.is_empty() || s.len() > 3 || !s.chars().all(|c| c.is_ascii_alphabetic()) {
        return Err(KhError::Usage(format!("{s}: not a column (A, B, AA)")));
    }
    let c = letters_to_col(&s.to_ascii_uppercase());
    if c >= MAX_COLS {
        return Err(KhError::Usage(format!("{s}: past the last column")));
    }
    Ok(c)
}

fn range_arg(s: &str) -> Result<(CellAddr, CellAddr), KhError> {
    let (a, b) = s.split_once(':').unwrap_or((s, s));
    let (a, b) = (cell_arg(a)?, cell_arg(b)?);
    Ok((
        CellAddr {
            row: a.row.min(b.row),
            col: a.col.min(b.col),
        },
        CellAddr {
            row: a.row.max(b.row),
            col: a.col.max(b.col),
        },
    ))
}

fn value_json(v: &CellValue) -> Value {
    match v {
        CellValue::Empty => Value::Null,
        CellValue::Number(n) => json!(n),
        CellValue::String(s) => json!(s),
        CellValue::Boolean(b) => json!(b),
        CellValue::Error(e) => json!(e.as_str()),
    }
}

/// Non-empty cells of the used range (or `range`): `{cell, input}` raw, plus `value`/`display`
/// with `eval`. Read-only.
pub fn show(
    cx: &Ctx,
    path: &str,
    range: Option<&str>,
    eval: bool,
    locale: &str,
) -> Result<Vec<Value>, KhError> {
    check(path)?;
    let files = [cx.store.read(path)?, cx.store.read(&meta_path(path))?];
    if files[0].is_none() {
        return Err(KhError::NotFound(format!("{path}: no such file")));
    }
    let sheet = load(&files, locale)?;
    let size = sheet.size();
    let (from, to) = match range {
        Some(r) => range_arg(r)?,
        None => (
            CellAddr { row: 0, col: 0 },
            CellAddr {
                row: size.rows.saturating_sub(1),
                col: size.cols.saturating_sub(1),
            },
        ),
    };
    let mut out = Vec::new();
    if size.rows == 0 || size.cols == 0 {
        return Ok(out);
    }
    // Cells outside the used range are empty: never walk them.
    let to = CellAddr {
        row: to.row.min(size.rows - 1),
        col: to.col.min(size.cols - 1),
    };
    for row in from.row..=to.row {
        for col in from.col..=to.col {
            let a = CellAddr { row, col };
            let v = sheet.get(a);
            if v.input.is_empty() {
                continue;
            }
            let mut o = json!({ "cell": to_a1(a), "input": v.input });
            if eval {
                o["value"] = value_json(&v.value);
                o["display"] = json!(v.display);
            }
            out.push(o);
        }
    }
    Ok(out)
}

/// Runs `f` on the sheet inside one commit of csv + sidecar.
fn edit_sheet(
    cx: &Ctx,
    path: &str,
    action: &str,
    msg: String,
    create: bool,
    f: &dyn Fn(&mut Sheet) -> Result<(), KhError>,
) -> Result<Outcome, KhError> {
    check(path)?;
    let mp = meta_path(path);
    let c = cx
        .store
        .edit_many(&[path, &mp], &cx.message(msg), &|files| {
            if !create && files[0].is_none() {
                return Err(KhError::NotFound(format!("{path}: no such file")));
            }
            let mut sheet = load(files, "en-US")?;
            f(&mut sheet)?;
            let mut edits: Edits = vec![(path.to_string(), Some(sheet.to_csv().into_bytes()))];
            match (sheet.to_meta_json(), &files[1]) {
                (Some(j), _) => edits.push((mp.clone(), Some(j.into_bytes()))),
                (None, Some(_)) => edits.push((mp.clone(), None)),
                (None, None) => {}
            }
            Ok(edits)
        })?;
    Ok(Outcome::new(action).committed(&c).path(path))
}

pub fn set(cx: &Ctx, path: &str, cell: &str, value: &str) -> Result<Outcome, KhError> {
    let a = cell_arg(cell)?;
    Ok(edit_sheet(
        cx,
        path,
        "sheet.set",
        format!("kh: sheet set {path} {}", to_a1(a)),
        true,
        &|s| {
            s.set(a, value);
            Ok(())
        },
    )?
    .id(to_a1(a))
    .with("input", value))
}

pub fn row_add(cx: &Ctx, path: &str, at: Option<usize>, count: usize) -> Result<Outcome, KhError> {
    if count == 0 || at == Some(0) || count > MAX_ROWS || at.is_some_and(|a| a > MAX_ROWS) {
        return Err(KhError::Usage(
            "--at starts at 1, --count at 1, both within the sheet limit".into(),
        ));
    }
    edit_sheet(
        cx,
        path,
        "sheet.row.add",
        format!("kh: sheet row add {path}"),
        false,
        &|s| {
            let at = at.map_or_else(|| s.size().rows, |r| r - 1);
            if at >= s.size().rows || at + count > MAX_ROWS {
                return Err(KhError::Usage(
                    "--at must be inside the sheet (rows after the last are already empty)".into(),
                ));
            }
            s.insert_rows(at, count);
            Ok(())
        },
    )
}

pub fn row_rm(cx: &Ctx, path: &str, row: usize, count: usize) -> Result<Outcome, KhError> {
    if row == 0 || count == 0 || row > MAX_ROWS || count > MAX_ROWS {
        return Err(KhError::Usage(
            "rows and --count start at 1, within the sheet limit".into(),
        ));
    }
    edit_sheet(
        cx,
        path,
        "sheet.row.rm",
        format!("kh: sheet row rm {path} {row}"),
        false,
        &|s| {
            s.delete_rows(row - 1, count);
            Ok(())
        },
    )
}

pub fn col_add(cx: &Ctx, path: &str, at: Option<&str>, count: usize) -> Result<Outcome, KhError> {
    if count == 0 || count > MAX_COLS {
        return Err(KhError::Usage(
            "--count starts at 1, within the sheet limit".into(),
        ));
    }
    let at = at.map(col_arg).transpose()?;
    edit_sheet(
        cx,
        path,
        "sheet.col.add",
        format!("kh: sheet col add {path}"),
        false,
        &|s| {
            let at = at.unwrap_or_else(|| s.size().cols);
            if at >= s.size().cols || at + count > MAX_COLS {
                return Err(KhError::Usage(
                    "--at must be inside the sheet (columns after the last are already empty)"
                        .into(),
                ));
            }
            s.insert_cols(at, count);
            Ok(())
        },
    )
}

pub fn col_rm(cx: &Ctx, path: &str, col: &str, count: usize) -> Result<Outcome, KhError> {
    if count == 0 || count > MAX_COLS {
        return Err(KhError::Usage(
            "--count starts at 1, within the sheet limit".into(),
        ));
    }
    let c = col_arg(col)?;
    edit_sheet(
        cx,
        path,
        "sheet.col.rm",
        format!("kh: sheet col rm {path} {}", col_to_letters(c)),
        false,
        &|s| {
            s.delete_cols(c, count);
            Ok(())
        },
    )
}

/// What `format` changes. `target` = a column (`B`) or a cell (`B3`).
#[derive(Debug, Default, Clone)]
pub struct FormatInput {
    pub format: Option<String>,
    pub currency: Option<String>,
    pub width: Option<f64>,
    pub clear: bool,
}

pub fn format(cx: &Ctx, path: &str, target: &str, i: &FormatInput) -> Result<Outcome, KhError> {
    let fmt = match &i.format {
        Some(f) => Some(ColumnFormat::parse(f).ok_or_else(|| {
            KhError::Usage(format!(
                "{f}: format is one of number, integer, currency, percent, date, text"
            ))
        })?),
        None => None,
    };
    if !i.clear && fmt.is_none() && i.currency.is_none() && i.width.is_none() {
        return Err(KhError::Usage(
            "nothing to change: pass --as, --currency, --width or --clear".into(),
        ));
    }
    if i.width.is_some_and(|w| !w.is_finite() || w <= 0.0) {
        return Err(KhError::Usage("--width must be a positive number".into()));
    }
    if let Some(c) = &i.currency
        && !(c.len() == 3 && c.chars().all(|c| c.is_ascii_uppercase()))
    {
        return Err(KhError::Usage(format!("{c}: not an ISO 4217 code")));
    }
    let up = target.to_ascii_uppercase();
    let cell = parse_a1(&up);
    let col = if cell.is_none() {
        Some(col_arg(target)?)
    } else {
        None
    };
    if cell.is_some() && i.width.is_some() {
        return Err(KhError::Usage("--width only applies to a column".into()));
    }
    edit_sheet(
        cx,
        path,
        "sheet.format",
        format!("kh: sheet format {path} {up}"),
        false,
        &|s| {
            if let Some(a) = cell {
                let next = if i.clear {
                    None
                } else {
                    let mut f: CellFormat = s.cell_format(a).unwrap_or_default();
                    if fmt.is_some() {
                        f.format = fmt;
                    }
                    if i.currency.is_some() {
                        f.currency.clone_from(&i.currency);
                    }
                    Some(f)
                };
                s.set_cell_format(a, next);
            } else if let Some(c) = col {
                let next = if i.clear {
                    None
                } else {
                    let key = col_to_letters(c);
                    let mut m: ColumnMeta = s
                        .meta()
                        .columns
                        .iter()
                        .find(|(k, _)| *k == key)
                        .map(|(_, m)| m.clone())
                        .unwrap_or_default();
                    if fmt.is_some() {
                        m.format = fmt;
                    }
                    if i.currency.is_some() {
                        m.currency.clone_from(&i.currency);
                    }
                    if i.width.is_some() {
                        m.width = i.width;
                    }
                    Some(m)
                };
                s.set_column_meta(c, next);
            }
            Ok(())
        },
    )
    .map(|o| o.id(up))
}
