//! The spreadsheet function table (port of `sheet/functions.ts`).

use super::types::{CellValue, SheetErrorCode};
use super::values::{
    EMPTY, bool as vbool, compare_values, err, is_numeric, js_number_to_string, num, str as vstr,
    to_bool, to_number, to_text,
};
use regex::Regex;
use std::cmp::Ordering;

/// A function argument: a scalar expression result or a (row-major) range of cells.
#[derive(Debug, Clone, PartialEq)]
pub enum FnArg {
    Value(CellValue),
    Range(Vec<Vec<CellValue>>),
}

pub trait EvalCtx {
    /// Today as a Sheets date serial.
    fn today(&self) -> f64;
}

impl<F: Fn() -> f64> EvalCtx for F {
    fn today(&self) -> f64 {
        self()
    }
}

pub type SheetFn = fn(&[FnArg], &dyn EvalCtx) -> CellValue;

fn scalar(a: Option<&FnArg>) -> CellValue {
    match a {
        None => EMPTY,
        Some(FnArg::Value(v)) => v.clone(),
        Some(FnArg::Range(r)) => r
            .first()
            .and_then(|row| row.first())
            .cloned()
            .unwrap_or(EMPTY),
    }
}

fn first_error(args: &[FnArg]) -> Option<CellValue> {
    for a in args {
        match a {
            FnArg::Value(v @ CellValue::Error(_)) => return Some(v.clone()),
            FnArg::Value(_) => {}
            FnArg::Range(rows) => {
                for v in rows.iter().flatten() {
                    if matches!(v, CellValue::Error(_)) {
                        return Some(v.clone());
                    }
                }
            }
        }
    }
    None
}

/// Numbers for aggregation: range cells keep only numbers; direct values coerce.
fn collect_numbers(args: &[FnArg]) -> Result<Vec<f64>, CellValue> {
    let mut out = Vec::new();
    for a in args {
        match a {
            FnArg::Range(rows) => {
                for v in rows.iter().flatten() {
                    match v {
                        CellValue::Error(_) => return Err(v.clone()),
                        CellValue::Number(n) => out.push(*n),
                        _ => {}
                    }
                }
            }
            FnArg::Value(v) => match v {
                CellValue::Error(_) => return Err(v.clone()),
                CellValue::Empty => {}
                _ => match to_number(v) {
                    Ok(n) => out.push(n),
                    Err(c) => return Err(err(c)),
                },
            },
        }
    }
    Ok(out)
}

fn aggregate(args: &[FnArg], f: impl FnOnce(&[f64]) -> CellValue) -> CellValue {
    match collect_numbers(args) {
        Ok(n) => f(&n),
        Err(e) => e,
    }
}

fn sum(n: &[f64]) -> f64 {
    n.iter().fold(0.0, |a, b| a + b)
}

/// JS `Math.round` for non-negative values.
fn js_round(x: f64) -> f64 {
    let f = x.floor();
    if x - f >= 0.5 { f + 1.0 } else { f }
}

/// Decimal rounding through the number's text so `2.345` rounds to `2.35` (half away from zero).
fn round_to(x: f64, digits: f64) -> f64 {
    let d = digits.trunc();
    let abs = x.abs();
    let s = js_number_to_string(abs);
    if s.contains('e') {
        return x;
    }
    let shifted = js_round(
        format!("{s}e{}", js_number_to_string(d))
            .parse::<f64>()
            .unwrap_or(f64::NAN),
    );
    let r = format!(
        "{}e{}",
        js_number_to_string(shifted),
        js_number_to_string(-d)
    )
    .parse::<f64>()
    .unwrap_or(f64::NAN);
    if x < 0.0 { -r } else { r }
}

fn wildcard_re(pattern: &str) -> Option<Regex> {
    let mut re = String::new();
    let mut it = pattern.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '~' if it.peek().is_some() => {
                if let Some(n) = it.next() {
                    re.push_str(&regex::escape(&n.to_string()));
                }
            }
            '*' => re.push_str(".*"),
            '?' => re.push('.'),
            _ => re.push_str(&regex::escape(&c.to_string())),
        }
    }
    Regex::new(&format!("(?is)^{re}$")).ok()
}

fn parse_js_number(s: &str) -> f64 {
    s.trim().parse::<f64>().unwrap_or(f64::NAN)
}

/// COUNTIF/SUMIF-style criterion test (`">5"`, `"<>x"`, `"a*"`, plain value).
pub fn matches_criterion(v: &CellValue, criterion: &CellValue) -> bool {
    let text = match criterion {
        CellValue::Number(c) => return matches!(v, CellValue::Number(n) if n == c),
        CellValue::Boolean(c) => return matches!(v, CellValue::Boolean(b) if b == c),
        CellValue::Empty => return matches!(v, CellValue::Empty),
        CellValue::Error(c) => return matches!(v, CellValue::Error(e) if e == c),
        CellValue::String(s) => s.as_str(),
    };
    let (op, operand) = ["<>", ">=", "<=", ">", "<", "="]
        .iter()
        .find_map(|o| text.strip_prefix(*o).map(|rest| (*o, rest)))
        .unwrap_or(("=", text));
    let eq = || -> bool {
        if operand.is_empty() {
            return matches!(v, CellValue::Empty)
                || matches!(v, CellValue::String(s) if s.is_empty());
        }
        if is_numeric(operand)
            && let CellValue::Number(n) = v
        {
            return *n == parse_js_number(operand);
        }
        let up = operand.to_uppercase();
        if (up == "TRUE" || up == "FALSE")
            && let CellValue::Boolean(b) = v
        {
            return *b == (up == "TRUE");
        }
        if let CellValue::String(s) = v {
            return wildcard_re(operand).is_some_and(|r| r.is_match(s));
        }
        false
    };
    match op {
        "=" => return eq(),
        "<>" => return !eq(),
        _ => {}
    }
    let cmp: Option<Ordering> = if is_numeric(operand) {
        let CellValue::Number(n) = v else {
            return false;
        };
        (n - parse_js_number(operand)).partial_cmp(&0.0)
    } else {
        if !matches!(v, CellValue::String(_)) {
            return false;
        }
        Some(compare_values(v, &vstr(operand)))
    };
    let Some(cmp) = cmp else { return false };
    match op {
        ">" => cmp == Ordering::Greater,
        ">=" => cmp != Ordering::Less,
        "<" => cmp == Ordering::Less,
        _ => cmp != Ordering::Greater,
    }
}

fn range_values(a: Option<&FnArg>) -> Option<Vec<Vec<CellValue>>> {
    match a? {
        FnArg::Range(r) => Some(r.clone()),
        FnArg::Value(v) => Some(vec![vec![v.clone()]]),
    }
}

/// Cells of `range` matching `criterion`, paired with the same offset in `sum_range`.
fn matched_pairs(args: &[FnArg]) -> Result<Vec<(CellValue, CellValue)>, CellValue> {
    let range = range_values(args.first());
    let Some(range) = range.filter(|_| args.len() >= 2) else {
        return Err(err(SheetErrorCode::Value));
    };
    let criterion = scalar(args.get(1));
    if matches!(criterion, CellValue::Error(_)) {
        return Err(criterion);
    }
    let sum_range = range_values(args.get(2)).unwrap_or_else(|| range.clone());
    let mut out = Vec::new();
    for (r, row) in range.iter().enumerate() {
        for (c, v) in row.iter().enumerate() {
            if matches_criterion(v, &criterion) {
                let s = sum_range
                    .get(r)
                    .and_then(|x| x.get(c))
                    .cloned()
                    .unwrap_or(EMPTY);
                out.push((v.clone(), s));
            }
        }
    }
    Ok(out)
}

fn numbers_only(vals: impl Iterator<Item = CellValue>) -> Vec<f64> {
    vals.filter_map(|v| match v {
        CellValue::Number(n) => Some(n),
        _ => None,
    })
    .collect()
}

fn logical_values(args: &[FnArg]) -> Result<Vec<bool>, CellValue> {
    let mut out = Vec::new();
    for a in args {
        match a {
            FnArg::Range(rows) => {
                for v in rows.iter().flatten() {
                    match v {
                        CellValue::Error(_) => return Err(v.clone()),
                        CellValue::Boolean(b) => out.push(*b),
                        CellValue::Number(n) => out.push(*n != 0.0),
                        _ => {}
                    }
                }
            }
            FnArg::Value(v) => match to_bool(v) {
                Ok(b) => out.push(b),
                Err(c) => return Err(err(c)),
            },
        }
    }
    Ok(out)
}

fn vlookup(args: &[FnArg], _ctx: &dyn EvalCtx) -> CellValue {
    let key = scalar(args.first());
    let table = range_values(args.get(1));
    if matches!(key, CellValue::Error(_)) {
        return key;
    }
    let Some(table) = table.filter(|_| args.len() >= 3) else {
        return err(SheetErrorCode::Value);
    };
    let idx = match to_number(&scalar(args.get(2))) {
        Ok(n) => n,
        Err(c) => return err(c),
    };
    let col = idx.trunc() - 1.0;
    if col < 0.0 || col.is_nan() {
        return err(SheetErrorCode::Value);
    }
    let col = col as usize;
    if table.first().map_or(0, Vec::len) <= col {
        return err(SheetErrorCode::Ref);
    }
    let sorted = match args.get(3) {
        Some(a) => match to_bool(&scalar(Some(a))) {
            Ok(b) => b,
            Err(c) => return err(c),
        },
        None => true,
    };
    let same_kind = |v: &CellValue| {
        !matches!(v, CellValue::Empty) && std::mem::discriminant(v) == std::mem::discriminant(&key)
    };
    let cell = |row: &Vec<CellValue>| row.get(col).cloned().unwrap_or(EMPTY);
    if !sorted {
        for row in &table {
            let v = row.first().unwrap_or(&EMPTY);
            if same_kind(v) && compare_values(v, &key) == Ordering::Equal {
                return cell(row);
            }
        }
        return err(SheetErrorCode::NA);
    }
    let mut found: Option<&Vec<CellValue>> = None;
    for row in &table {
        let v = row.first().unwrap_or(&EMPTY);
        if !same_kind(v) {
            continue;
        }
        if compare_values(v, &key) != Ordering::Greater {
            found = Some(row);
        } else {
            break;
        }
    }
    found.map_or(err(SheetErrorCode::NA), cell)
}

fn text_fn(args: &[FnArg], f: impl FnOnce(&str) -> CellValue) -> CellValue {
    let v = scalar(args.first());
    if matches!(v, CellValue::Error(_)) {
        v
    } else {
        f(&to_text(&v))
    }
}

/// Min/max that propagate NaN like `Math.min`/`Math.max`.
fn extreme(n: &[f64], pick: fn(f64, f64) -> f64) -> f64 {
    let mut m = n[0];
    for &x in &n[1..] {
        m = if m.is_nan() || x.is_nan() {
            f64::NAN
        } else {
            pick(m, x)
        };
    }
    m
}

fn count_where(args: &[FnArg], pred: fn(&CellValue) -> bool) -> CellValue {
    let mut c = 0usize;
    for a in args {
        match a {
            FnArg::Range(rows) => c += rows.iter().flatten().filter(|v| pred(v)).count(),
            FnArg::Value(v) => c += usize::from(pred(v)),
        }
    }
    num(c as f64)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `DATE(y, m, d)` with `Date.UTC` semantics: overflowing months/days roll over, years 0..=99
/// mean 19xx.
fn date_fn(args: &[FnArg]) -> CellValue {
    if let Some(e) = first_error(args) {
        return e;
    }
    let get = |i: usize| to_number(&scalar(args.get(i)));
    let (Ok(y), Ok(m), Ok(d)) = (get(0), get(1), get(2)) else {
        return err(SheetErrorCode::Value);
    };
    let (y, m, d) = (y.trunc(), m.trunc(), d.trunc());
    let bad = |x: f64| !x.is_finite() || x.abs() > 1e9;
    if bad(y) || bad(m) || bad(d) {
        return err(SheetErrorCode::Value);
    }
    let y = if (0.0..=99.0).contains(&y) {
        1900.0 + y
    } else {
        y
    };
    let months = y as i64 * 12 + (m as i64 - 1);
    let (yy, mm) = (months.div_euclid(12), months.rem_euclid(12) + 1);
    let days = days_from_civil(yy, mm, 1) + d as i64 - 1;
    if days.abs() > 100_000_000 {
        return err(SheetErrorCode::Value);
    }
    num((days + 25_569) as f64)
}

/// Every function by upper-case name.
pub const FUNCTIONS: &[(&str, SheetFn)] = &[
    ("SUM", |a, _| aggregate(a, |n| num(sum(n)))),
    ("AVERAGE", |a, _| {
        aggregate(a, |n| {
            if n.is_empty() {
                err(SheetErrorCode::DivZero)
            } else {
                num(sum(n) / n.len() as f64)
            }
        })
    }),
    ("MIN", |a, _| {
        aggregate(a, |n| {
            num(if n.is_empty() {
                0.0
            } else {
                extreme(n, f64::min)
            })
        })
    }),
    ("MAX", |a, _| {
        aggregate(a, |n| {
            num(if n.is_empty() {
                0.0
            } else {
                extreme(n, f64::max)
            })
        })
    }),
    ("COUNT", |a, _| {
        count_where(a, |v| matches!(v, CellValue::Number(_)))
    }),
    ("COUNTA", |a, _| {
        count_where(a, |v| !matches!(v, CellValue::Empty))
    }),
    ("ROUND", |a, _| {
        if let Some(e) = first_error(a) {
            return e;
        }
        let x = to_number(&scalar(a.first()));
        let d = match a.get(1) {
            Some(d) => to_number(&scalar(Some(d))),
            None => Ok(0.0),
        };
        match (x, d) {
            (Err(c), _) | (_, Err(c)) => err(c),
            (Ok(x), Ok(d)) => num(round_to(x, d)),
        }
    }),
    ("ABS", |a, _| match to_number(&scalar(a.first())) {
        Ok(x) => num(x.abs()),
        Err(c) => err(c),
    }),
    ("IF", |a, _| match to_bool(&scalar(a.first())) {
        Err(c) => err(c),
        Ok(true) => a.get(1).map_or(vbool(true), |x| scalar(Some(x))),
        Ok(false) => a.get(2).map_or(vbool(false), |x| scalar(Some(x))),
    }),
    ("IFERROR", |a, _| {
        let v = scalar(a.first());
        if matches!(v, CellValue::Error(_)) {
            a.get(1).map_or(EMPTY, |x| scalar(Some(x)))
        } else {
            v
        }
    }),
    ("AND", |a, _| match logical_values(a) {
        Err(e) => e,
        Ok(l) if l.is_empty() => err(SheetErrorCode::Value),
        Ok(l) => vbool(l.iter().all(|b| *b)),
    }),
    ("OR", |a, _| match logical_values(a) {
        Err(e) => e,
        Ok(l) if l.is_empty() => err(SheetErrorCode::Value),
        Ok(l) => vbool(l.iter().any(|b| *b)),
    }),
    ("NOT", |a, _| match to_bool(&scalar(a.first())) {
        Ok(b) => vbool(!b),
        Err(c) => err(c),
    }),
    ("SUMIF", |a, _| match matched_pairs(a) {
        Err(e) => e,
        Ok(p) => num(sum(&numbers_only(p.into_iter().map(|(_, s)| s)))),
    }),
    ("COUNTIF", |a, _| {
        match matched_pairs(&a[..a.len().min(2)]) {
            Err(e) => e,
            Ok(p) => num(p.len() as f64),
        }
    }),
    ("AVERAGEIF", |a, _| match matched_pairs(a) {
        Err(e) => e,
        Ok(p) => {
            let n = numbers_only(p.into_iter().map(|(_, s)| s));
            if n.is_empty() {
                err(SheetErrorCode::DivZero)
            } else {
                num(sum(&n) / n.len() as f64)
            }
        }
    }),
    ("VLOOKUP", vlookup),
    ("CONCAT", |a, _| {
        if let Some(e) = first_error(a) {
            return e;
        }
        vstr(
            &a.iter()
                .map(|x| to_text(&scalar(Some(x))))
                .collect::<String>(),
        )
    }),
    ("LEN", |a, _| {
        text_fn(a, |s| num(s.encode_utf16().count() as f64))
    }),
    ("UPPER", |a, _| text_fn(a, |s| vstr(&s.to_uppercase()))),
    ("LOWER", |a, _| text_fn(a, |s| vstr(&s.to_lowercase()))),
    ("TRIM", |a, _| {
        text_fn(a, |s| {
            let words: Vec<&str> = s.split_whitespace().collect();
            vstr(&words.join(" "))
        })
    }),
    ("TODAY", |_, ctx| num(ctx.today())),
    ("DATE", |a, _| date_fn(a)),
];

/// Looks a function up by (already upper-cased) name.
pub fn lookup(name: &str) -> Option<SheetFn> {
    FUNCTIONS.iter().find(|(n, _)| *n == name).map(|(_, f)| *f)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::sheet::values::bool as b;

    const NA: SheetErrorCode = SheetErrorCode::NA;

    fn v(x: CellValue) -> FnArg {
        FnArg::Value(x)
    }
    fn r(rows: Vec<Vec<CellValue>>) -> FnArg {
        FnArg::Range(rows)
    }
    fn col(vals: Vec<CellValue>) -> FnArg {
        r(vals.into_iter().map(|x| vec![x]).collect())
    }
    fn call(name: &str, args: Vec<FnArg>) -> CellValue {
        let f = lookup(name).expect("function exists");
        f(&args, &(|| 46000.0))
    }
    fn s(x: &str) -> CellValue {
        vstr(x)
    }

    #[test]
    fn sum_ignores_text_booleans_empty_in_ranges() {
        let c = col(vec![num(1.0), s("x"), b(true), EMPTY]);
        assert_eq!(call("SUM", vec![c]), num(1.0));
    }

    #[test]
    fn sum_coerces_direct_args_and_propagates_errors() {
        assert_eq!(
            call("SUM", vec![v(s("2")), v(b(true)), v(num(3.0))]),
            num(6.0)
        );
        assert_eq!(call("SUM", vec![v(s("x"))]), err(SheetErrorCode::Value));
        assert_eq!(call("SUM", vec![col(vec![num(1.0), err(NA)])]), err(NA));
    }

    #[test]
    fn average_min_max() {
        assert_eq!(
            call("AVERAGE", vec![col(vec![num(1.0), num(3.0)])]),
            num(2.0)
        );
        assert_eq!(
            call("AVERAGE", vec![col(vec![EMPTY])]),
            err(SheetErrorCode::DivZero)
        );
        assert_eq!(call("MIN", vec![col(vec![num(4.0), num(2.0)])]), num(2.0));
        assert_eq!(call("MAX", vec![col(vec![num(4.0), num(2.0)])]), num(4.0));
        assert_eq!(call("MAX", vec![col(vec![EMPTY])]), num(0.0));
    }

    #[test]
    fn count_and_counta() {
        let rg = col(vec![num(1.0), s("a"), EMPTY, b(false)]);
        assert_eq!(call("COUNT", vec![rg.clone()]), num(1.0));
        assert_eq!(call("COUNTA", vec![rg]), num(3.0));
    }

    #[test]
    fn round_half_away_from_zero_without_float_error() {
        assert_eq!(call("ROUND", vec![v(num(2.345)), v(num(2.0))]), num(2.35));
        assert_eq!(call("ROUND", vec![v(num(-2.5))]), num(-3.0));
        assert_eq!(
            call("ROUND", vec![v(num(1234.0)), v(num(-2.0))]),
            num(1200.0)
        );
        assert_eq!(call("ROUND", vec![v(err(NA))]), err(NA));
    }

    #[test]
    fn abs() {
        assert_eq!(call("ABS", vec![v(num(-3.0))]), num(3.0));
        assert_eq!(call("ABS", vec![v(s("x"))]), err(SheetErrorCode::Value));
    }

    #[test]
    fn if_iferror_and_or_not() {
        assert_eq!(
            call("IF", vec![v(b(true)), v(num(1.0)), v(num(2.0))]),
            num(1.0)
        );
        assert_eq!(
            call("IF", vec![v(num(0.0)), v(num(1.0)), v(num(2.0))]),
            num(2.0)
        );
        assert_eq!(call("IF", vec![v(err(NA)), v(num(1.0))]), err(NA));
        assert_eq!(call("IF", vec![v(b(false)), v(num(1.0))]), b(false));
        assert_eq!(
            call(
                "IFERROR",
                vec![v(err(SheetErrorCode::DivZero)), v(num(0.0))]
            ),
            num(0.0)
        );
        assert_eq!(call("IFERROR", vec![v(num(5.0)), v(num(0.0))]), num(5.0));
        assert_eq!(call("AND", vec![v(b(true)), v(num(1.0))]), b(true));
        assert_eq!(call("AND", vec![v(b(true)), v(b(false))]), b(false));
        assert_eq!(call("OR", vec![v(b(false)), v(b(true))]), b(true));
        assert_eq!(
            call("OR", vec![v(err(SheetErrorCode::Ref))]),
            err(SheetErrorCode::Ref)
        );
        assert_eq!(call("NOT", vec![v(b(true))]), b(false));
    }

    #[test]
    fn criterion_operators_and_wildcards() {
        assert!(matches_criterion(&num(6.0), &s(">5")));
        assert!(!matches_criterion(&num(5.0), &s(">5")));
        assert!(!matches_criterion(&s("x"), &s("<>x")));
        assert!(matches_criterion(&s("Apple"), &s("=a*")));
        assert!(matches_criterion(&s("Apple"), &s("a?ple")));
        assert!(matches_criterion(&num(5.0), &s("5")));
        assert!(matches_criterion(&num(5.0), &num(5.0)));
        assert!(matches_criterion(&s("b"), &s(">a")));
        assert!(matches_criterion(&EMPTY, &s("=")));
        assert!(matches_criterion(&s("a*b"), &s("a~*b")));
        assert!(!matches_criterion(&s("axb"), &s("a~*b")));
    }

    #[test]
    fn sumif_countif_averageif() {
        let keys = col(vec![s("a"), s("b"), s("a")]);
        let nums = col(vec![num(1.0), num(2.0), num(3.0)]);
        assert_eq!(
            call("SUMIF", vec![keys.clone(), v(s("a")), nums.clone()]),
            num(4.0)
        );
        assert_eq!(call("SUMIF", vec![nums.clone(), v(s(">1"))]), num(5.0));
        assert_eq!(
            call("SUMIF", vec![keys.clone(), v(err(NA)), nums.clone()]),
            err(NA)
        );
        assert_eq!(call("COUNTIF", vec![nums.clone(), v(s(">1"))]), num(2.0));
        assert_eq!(call("COUNTIF", vec![keys.clone(), v(s("a"))]), num(2.0));
        assert_eq!(
            call("AVERAGEIF", vec![keys.clone(), v(s("a")), nums.clone()]),
            num(2.0)
        );
        assert_eq!(
            call("AVERAGEIF", vec![keys, v(s("zzz")), nums]),
            err(SheetErrorCode::DivZero)
        );
    }

    #[test]
    fn vlookup_exact_approximate_and_bad_column() {
        let tbl = || {
            r(vec![
                vec![num(1.0), s("one")],
                vec![num(3.0), s("three")],
                vec![num(5.0), s("five")],
            ])
        };
        assert_eq!(
            call(
                "VLOOKUP",
                vec![v(num(3.0)), tbl(), v(num(2.0)), v(b(false))]
            ),
            s("three")
        );
        assert_eq!(
            call(
                "VLOOKUP",
                vec![v(num(4.0)), tbl(), v(num(2.0)), v(b(false))]
            ),
            err(NA)
        );
        assert_eq!(
            call("VLOOKUP", vec![v(num(4.0)), tbl(), v(num(2.0))]),
            s("three")
        );
        assert_eq!(
            call("VLOOKUP", vec![v(num(0.0)), tbl(), v(num(2.0))]),
            err(NA)
        );
        assert_eq!(
            call(
                "VLOOKUP",
                vec![v(num(1.0)), tbl(), v(num(9.0)), v(b(false))]
            ),
            err(SheetErrorCode::Ref)
        );
    }

    #[test]
    fn text_functions() {
        assert_eq!(call("CONCAT", vec![v(s("a")), v(num(1.0))]), s("a1"));
        assert_eq!(call("CONCAT", vec![v(s("a")), v(err(NA))]), err(NA));
        assert_eq!(call("LEN", vec![v(s("abc"))]), num(3.0));
        assert_eq!(call("UPPER", vec![v(s("abc"))]), s("ABC"));
        assert_eq!(call("LOWER", vec![v(s("ABC"))]), s("abc"));
        assert_eq!(call("TRIM", vec![v(s("  a   b "))]), s("a b"));
        assert_eq!(
            call("LEN", vec![v(err(SheetErrorCode::Ref))]),
            err(SheetErrorCode::Ref)
        );
    }

    #[test]
    fn today_and_date() {
        assert_eq!(call("TODAY", vec![]), num(46000.0));
        assert_eq!(
            call("DATE", vec![v(num(2026.0)), v(num(1.0)), v(num(5.0))]),
            num(46027.0)
        );
        assert_eq!(
            call("DATE", vec![v(num(2026.0)), v(num(13.0)), v(num(1.0))]),
            call("DATE", vec![v(num(2027.0)), v(num(1.0)), v(num(1.0))])
        );
        assert_eq!(
            call("DATE", vec![v(s("x")), v(num(1.0)), v(num(1.0))]),
            err(SheetErrorCode::Value)
        );
        assert_eq!(
            call("DATE", vec![v(num(2026.0)), v(num(3.0)), v(num(0.0))]),
            call("DATE", vec![v(num(2026.0)), v(num(2.0)), v(num(28.0))])
        );
    }

    #[test]
    fn min_max_on_huge_ranges() {
        let vals: Vec<CellValue> = (1..=300_000).map(|i| num(f64::from(i))).collect();
        assert_eq!(call("MIN", vec![col(vals.clone())]), num(1.0));
        assert_eq!(call("MAX", vec![col(vals)]), num(300_000.0));
    }

    #[test]
    fn table_has_every_name() {
        for n in [
            "SUM",
            "AVERAGE",
            "MIN",
            "MAX",
            "COUNT",
            "COUNTA",
            "ROUND",
            "ABS",
            "IF",
            "IFERROR",
            "AND",
            "OR",
            "NOT",
            "SUMIF",
            "COUNTIF",
            "AVERAGEIF",
            "VLOOKUP",
            "CONCAT",
            "LEN",
            "UPPER",
            "LOWER",
            "TRIM",
            "TODAY",
            "DATE",
        ] {
            assert!(lookup(n).is_some(), "{n}");
        }
        assert!(lookup("FOO").is_none());
        assert_eq!(FUNCTIONS.len(), 24);
    }
}
