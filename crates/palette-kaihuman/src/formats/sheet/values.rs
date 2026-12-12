//! Value constructors, coercion and ordering (port of `sheet/values.ts`).

use super::types::{CellValue, SheetErrorCode};
use regex::Regex;
use std::cmp::Ordering;
use std::sync::OnceLock;

pub const EMPTY: CellValue = CellValue::Empty;

pub fn num(value: f64) -> CellValue {
    CellValue::Number(value)
}
pub fn str(value: &str) -> CellValue {
    CellValue::String(value.to_string())
}
pub fn bool(value: bool) -> CellValue {
    CellValue::Boolean(value)
}
pub fn err(value: SheetErrorCode) -> CellValue {
    CellValue::Error(value)
}

/// `^\s*[+-]?(\d+\.?\d*|\.\d+)(e[+-]?\d+)?\s*$` (ASCII digits, case-insensitive `e`).
pub fn is_numeric(s: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)^\s*[+-]?([0-9]+\.?[0-9]*|\.[0-9]+)(e[+-]?[0-9]+)?\s*$")
            .expect("static regex")
    })
    .is_match(s)
}

/// JS `Number(s)` for text already known to satisfy `is_numeric`.
fn parse_numeric(s: &str) -> f64 {
    s.trim().parse::<f64>().unwrap_or(f64::NAN)
}

fn is_iso_date(s: &str) -> Option<(i64, i64, i64)> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    if !b
        .iter()
        .enumerate()
        .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
    {
        return None;
    }
    Some((
        s[0..4].parse().ok()?,
        s[5..7].parse().ok()?,
        s[8..10].parse().ok()?,
    ))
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

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        _ => 28,
    }
}

/// Days since 1899-12-30 (Sheets/Excel serial), or `None` for an impossible calendar date.
/// Like the TS (`Date.UTC` maps years 0..=99 to 19xx), years 0..=99 are rejected.
pub fn date_to_serial(y: i64, m: i64, d: i64) -> Option<i64> {
    if !(0..=99).contains(&y) && (1..=12).contains(&m) && d >= 1 && d <= days_in_month(y, m) {
        Some(days_from_civil(y, m, d) + 25_569)
    } else {
        None
    }
}

/// `(year, month, day)` of the serial's integer part.
pub fn serial_to_date(serial: f64) -> (i64, i64, i64) {
    civil_from_days(serial.floor() as i64 - 25_569)
}

pub fn to_number(v: &CellValue) -> Result<f64, SheetErrorCode> {
    match v {
        CellValue::Empty => Ok(0.0),
        CellValue::Number(n) => Ok(*n),
        CellValue::Boolean(b) => Ok(if *b { 1.0 } else { 0.0 }),
        CellValue::Error(e) => Err(*e),
        CellValue::String(s) => {
            if is_numeric(s) {
                Ok(parse_numeric(s))
            } else {
                Err(SheetErrorCode::Value)
            }
        }
    }
}

/// JS `String(n)` for a number.
pub fn js_number_to_string(n: f64) -> String {
    if n.is_nan() {
        return "NaN".into();
    }
    if n == 0.0 {
        return "0".into();
    }
    let sign = if n < 0.0 { "-" } else { "" };
    if n.is_infinite() {
        return format!("{sign}Infinity");
    }
    let sci = format!("{:e}", n.abs());
    let (mant, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let digits: String = mant.chars().filter(|c| *c != '.').collect();
    let k = digits.len() as i32;
    let pt = exp.parse::<i32>().unwrap_or(0) + 1;
    let body = if k <= pt && pt <= 21 {
        format!("{digits}{}", "0".repeat((pt - k) as usize))
    } else if 0 < pt && pt <= 21 {
        format!("{}.{}", &digits[..pt as usize], &digits[pt as usize..])
    } else if -6 < pt && pt <= 0 {
        format!("0.{}{digits}", "0".repeat((-pt) as usize))
    } else {
        let e = pt - 1;
        let es = format!("{}{}", if e < 0 { '-' } else { '+' }, e.abs());
        if k == 1 {
            format!("{digits}e{es}")
        } else {
            format!("{}.{}e{es}", &digits[..1], &digits[1..])
        }
    };
    format!("{sign}{body}")
}

/// Integers verbatim, others rounded to 15 significant digits (hides `0.1 + 0.2`).
pub fn format_number(n: f64) -> String {
    if !n.is_finite() || n.fract() == 0.0 {
        return js_number_to_string(n);
    }
    let rounded = format!("{n:.14e}").parse::<f64>().unwrap_or(n);
    js_number_to_string(rounded)
}

pub fn to_text(v: &CellValue) -> String {
    match v {
        CellValue::Empty => String::new(),
        CellValue::Number(n) => format_number(*n),
        CellValue::String(s) => s.clone(),
        CellValue::Boolean(b) => (if *b { "TRUE" } else { "FALSE" }).into(),
        CellValue::Error(e) => e.as_str().into(),
    }
}

pub fn to_bool(v: &CellValue) -> Result<bool, SheetErrorCode> {
    match v {
        CellValue::Empty => Ok(false),
        CellValue::Boolean(b) => Ok(*b),
        CellValue::Number(n) => Ok(*n != 0.0),
        CellValue::Error(e) => Err(*e),
        CellValue::String(s) => match s.to_uppercase().as_str() {
            "TRUE" => Ok(true),
            "FALSE" => Ok(false),
            _ => Err(SheetErrorCode::Value),
        },
    }
}

fn rank(v: &CellValue) -> u8 {
    match v {
        CellValue::Number(_) | CellValue::Empty => 0,
        CellValue::String(_) => 1,
        _ => 2,
    }
}

/// Sheets ordering: numbers < text < booleans; text compares case-insensitively.
/// Errors rank with booleans and compare as `false` (as in the TS).
pub fn compare_values(a: &CellValue, b: &CellValue) -> Ordering {
    let (ra, rb) = (rank(a), rank(b));
    if ra != rb {
        return ra.cmp(&rb);
    }
    match ra {
        0 => {
            let x = if let CellValue::Number(n) = a {
                *n
            } else {
                0.0
            };
            let y = if let CellValue::Number(n) = b {
                *n
            } else {
                0.0
            };
            x.partial_cmp(&y).unwrap_or(Ordering::Equal)
        }
        1 => to_text(a).to_lowercase().cmp(&to_text(b).to_lowercase()),
        _ => {
            let x = matches!(a, CellValue::Boolean(true));
            let y = matches!(b, CellValue::Boolean(true));
            x.cmp(&y)
        }
    }
}

/// Canonical (file) input to value. Formulas are handled by the model, not here.
pub fn parse_literal(input: &str) -> CellValue {
    if input.is_empty() {
        return EMPTY;
    }
    if let Some(rest) = input.strip_prefix("'=") {
        return CellValue::String(format!("={rest}"));
    }
    if is_numeric(input) {
        return num(parse_numeric(input));
    }
    match input.to_uppercase().as_str() {
        "TRUE" => return bool(true),
        "FALSE" => return bool(false),
        _ => {}
    }
    if let Some((y, m, d)) = is_iso_date(input)
        && let Some(serial) = date_to_serial(y, m, d)
    {
        return num(serial as f64);
    }
    str(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_canonical_input() {
        assert_eq!(parse_literal("12.5"), num(12.5));
        assert_eq!(parse_literal("TRUE"), bool(true));
        assert_eq!(parse_literal("2026-01-05"), num(46027.0));
        assert_eq!(parse_literal("'=x"), str("=x"));
        assert_eq!(parse_literal(""), EMPTY);
        assert_eq!(parse_literal("2026-02-31"), str("2026-02-31"));
        assert_eq!(parse_literal("abc"), str("abc"));
        assert_eq!(parse_literal(" 1e3 "), num(1000.0));
        assert_eq!(parse_literal("0050-01-01"), str("0050-01-01"));
    }

    #[test]
    fn dates() {
        assert_eq!(date_to_serial(1899, 12, 30), Some(0));
        assert_eq!(date_to_serial(2024, 2, 29), Some(45351));
        assert_eq!(date_to_serial(2023, 2, 29), None);
        assert_eq!(serial_to_date(46027.9), (2026, 1, 5));
        assert_eq!(serial_to_date(0.0), (1899, 12, 30));
    }

    #[test]
    fn to_number_coercion() {
        assert_eq!(to_number(&EMPTY), Ok(0.0));
        assert_eq!(to_number(&bool(true)), Ok(1.0));
        assert_eq!(to_number(&str("3.5")), Ok(3.5));
        assert_eq!(to_number(&str("x")), Err(SheetErrorCode::Value));
    }

    #[test]
    fn to_text_and_to_bool() {
        assert_eq!(to_text(&num(1.5)), "1.5");
        assert_eq!(to_text(&num(0.1 + 0.2)), "0.3");
        assert_eq!(to_text(&bool(false)), "FALSE");
        assert_eq!(to_bool(&str("true")), Ok(true));
        assert_eq!(to_bool(&num(0.0)), Ok(false));
        assert_eq!(to_bool(&str("x")), Err(SheetErrorCode::Value));
    }

    #[test]
    fn number_text_matches_js() {
        assert_eq!(format_number(1e21), "1e+21");
        assert_eq!(format_number(1234567.0), "1234567");
        assert_eq!(format_number(1e-7), "1e-7");
        assert_eq!(format_number(0.000001), "0.000001");
        assert_eq!(format_number(-2.5), "-2.5");
        assert_eq!(format_number(-0.0), "0");
        assert_eq!(format_number(1.0 / 3.0), "0.333333333333333");
    }

    #[test]
    fn compare_orders_number_string_boolean() {
        assert_eq!(compare_values(&num(5.0), &str("a")), Ordering::Less);
        assert_eq!(compare_values(&str("a"), &bool(false)), Ordering::Less);
        assert_eq!(compare_values(&str("A"), &str("a")), Ordering::Equal);
        assert_eq!(compare_values(&num(2.0), &num(1.0)), Ordering::Greater);
    }
}
