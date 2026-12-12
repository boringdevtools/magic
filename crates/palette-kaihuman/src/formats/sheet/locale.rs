//! Locale-aware input parsing and display (port of `sheet/locale.ts`).
//!
//! LIMITATION: the TS version asks `Intl` (ICU). This port has no ICU; it uses a small
//! hand-written table covering `en` (US default, GB/IE/AU/NZ/IN-style day-first), `de` (+ `de-CH`),
//! `fr`, `es`, `it`, `nl`, `pt` and `ja`. Any other (or invalid) locale falls back to `en-US`.
//! Currencies with their own symbol: EUR, USD, GBP, JPY, CHF, CAD, AUD; every other ISO-like
//! 3-letter code is shown as the code. Exotic CLDR details (de-AT grouping, nl negative-currency
//! placement, sv minus sign, ...) are not reproduced.

use super::types::{CellValue, ColumnFormat, ColumnMeta};
use super::values::{date_to_serial, format_number, serial_to_date, to_text};
use regex::Regex;
use std::sync::OnceLock;

const NBSP: &str = "\u{a0}";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CurrencyPos {
    /// Symbol before the number, no space (space only after a letter symbol like `CHF`).
    Prefix,
    /// Symbol before the number, separated by NBSP.
    PrefixSpace,
    /// Symbol after the number, separated by NBSP.
    Suffix,
}

/// Number/date conventions of one locale.
#[derive(Debug, Clone, Copy)]
pub struct Separators {
    pub group: &'static str,
    pub decimal: &'static str,
    /// Order of date fields, e.g. `['d','m','y']` for de-DE.
    pub date_order: [char; 3],
    date_sep: &'static str,
    /// Minimum integer digits before grouping applies (es: 5).
    min_group_len: usize,
    percent_sep: &'static str,
    cur_pos: CurrencyPos,
    usd_symbol: &'static str,
}

const EN_US: Separators = Separators {
    group: ",",
    decimal: ".",
    date_order: ['m', 'd', 'y'],
    date_sep: "/",
    min_group_len: 4,
    percent_sep: "",
    cur_pos: CurrencyPos::Prefix,
    usd_symbol: "$",
};
const EN_GB: Separators = Separators {
    date_order: ['d', 'm', 'y'],
    usd_symbol: "US$",
    ..EN_US
};
const DE: Separators = Separators {
    group: ".",
    decimal: ",",
    date_order: ['d', 'm', 'y'],
    date_sep: ".",
    min_group_len: 4,
    percent_sep: NBSP,
    cur_pos: CurrencyPos::Suffix,
    usd_symbol: "$",
};
const DE_CH: Separators = Separators {
    group: "\u{2019}",
    decimal: ".",
    percent_sep: "",
    cur_pos: CurrencyPos::PrefixSpace,
    ..DE
};
const FR: Separators = Separators {
    group: "\u{202f}",
    date_sep: "/",
    percent_sep: "\u{202f}",
    usd_symbol: "$US",
    ..DE
};
const ES: Separators = Separators {
    date_sep: "/",
    min_group_len: 5,
    ..DE
};
const IT: Separators = Separators {
    date_sep: "/",
    percent_sep: "",
    ..DE
};
const NL: Separators = Separators {
    date_sep: "-",
    percent_sep: "",
    cur_pos: CurrencyPos::PrefixSpace,
    ..DE
};
const PT: Separators = Separators {
    date_sep: "/",
    percent_sep: "",
    cur_pos: CurrencyPos::PrefixSpace,
    ..DE
};
const JA: Separators = Separators {
    date_order: ['y', 'm', 'd'],
    date_sep: "/",
    ..EN_US
};

/// Valid BCP 47-ish tag (letters/digits subtags split by `-` or `_`); `None` when malformed.
fn parse_tag(locale: &str) -> Option<(String, Option<String>)> {
    let mut parts = locale.split(['-', '_']);
    let lang = parts.next()?;
    let lang_ok =
        matches!(lang.len(), 2 | 3 | 5..=8) && lang.bytes().all(|b| b.is_ascii_alphabetic());
    if !lang_ok {
        return None;
    }
    let mut region = None;
    for p in parts {
        if p.is_empty() || p.len() > 8 || !p.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return None;
        }
        let is_region = (p.len() == 2 && p.bytes().all(|b| b.is_ascii_alphabetic()))
            || (p.len() == 3 && p.bytes().all(|b| b.is_ascii_digit()));
        if is_region && region.is_none() {
            region = Some(p.to_ascii_uppercase());
        }
    }
    Some((lang.to_ascii_lowercase(), region))
}

/// Conventions for `locale` (invalid or unknown locales use en-US).
pub fn separators(locale: &str) -> Separators {
    let Some((lang, region)) = parse_tag(locale) else {
        return EN_US;
    };
    let region = region.as_deref().unwrap_or("");
    match lang.as_str() {
        "en" => match region {
            "GB" | "IE" | "AU" | "NZ" | "ZA" | "IN" | "SG" | "HK" => EN_GB,
            _ => EN_US,
        },
        "de" => match region {
            "CH" | "LI" => DE_CH,
            _ => DE,
        },
        "fr" => FR,
        "es" => ES,
        "it" => IT,
        "nl" => NL,
        "pt" => PT,
        "ja" => JA,
        _ => EN_US,
    }
}

fn strict_numeric_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)^[+-]?([0-9]+\.?[0-9]*|\.[0-9]+)(e[+-]?[0-9]+)?$").expect("static regex")
    })
}

fn is_space_group(g: &str) -> bool {
    let mut it = g.chars();
    match (it.next(), it.next()) {
        (Some(c), None) => c.is_whitespace() || c == '\'',
        _ => false,
    }
}

/// Locale number text to canonical number text, or `None` when it is not a number in that locale.
fn parse_local_number(text: &str, sep: &Separators) -> Option<String> {
    let (group, decimal) = (sep.group, sep.decimal);
    let repl = if is_space_group(group) { group } else { "" };
    let mut t = String::new();
    for c in text.trim().chars() {
        if c.is_whitespace() {
            t.push_str(repl);
        } else {
            t.push(c);
        }
    }
    let g = regex::escape(group);
    let d = regex::escape(decimal);
    let grouped = Regex::new(&format!(
        r"^([+-]?[0-9]{{1,3}}(?:{g}[0-9]{{3}})+)(?:{d}([0-9]+))?$"
    ))
    .ok()?;
    let plain = Regex::new(&format!(r"^([+-]?[0-9]*)(?:{d}([0-9]+))?$")).ok()?;
    if let Some(m) = grouped.captures(&t).or_else(|| plain.captures(&t)) {
        let m1 = m.get(1).map_or("", |x| x.as_str());
        let m2 = m.get(2).map(|x| x.as_str());
        if m1
            .chars()
            .chain(m2.unwrap_or("").chars())
            .any(|c| c.is_ascii_digit())
        {
            let int = m1.replace(group, "");
            return Some(match m2 {
                Some(frac) => {
                    let int = if matches!(int.as_str(), "" | "+" | "-") {
                        format!("{int}0")
                    } else {
                        int
                    };
                    format!("{int}.{frac}")
                }
                None => int,
            });
        }
    }
    strict_numeric_re().is_match(&t).then_some(t)
}

fn map_outside_strings(s: &str, f: impl Fn(char) -> char) -> String {
    let mut in_str = false;
    s.chars()
        .map(|ch| {
            if ch == '"' {
                in_str = !in_str;
            }
            if in_str || ch == '"' { ch } else { f(ch) }
        })
        .collect()
}

fn parse_local_date(text: &str, order: &[char; 3]) -> Option<String> {
    static ISO: OnceLock<Regex> = OnceLock::new();
    static ANY: OnceLock<Regex> = OnceLock::new();
    let iso =
        ISO.get_or_init(|| Regex::new(r"^([0-9]{4})-([0-9]{1,2})-([0-9]{1,2})$").expect("re"));
    let any = ANY.get_or_init(|| {
        Regex::new(r"^([0-9]{1,4})[./-]([0-9]{1,2})[./-]([0-9]{1,4})$").expect("re")
    });
    let (mut y, m, d);
    if let Some(c) = iso.captures(text) {
        y = c[1].parse::<i64>().ok()?;
        m = c[2].parse::<i64>().ok()?;
        d = c[3].parse::<i64>().ok()?;
    } else {
        let c = any.captures(text)?;
        let field = |k: char| -> Option<(i64, usize)> {
            let i = order.iter().position(|x| *x == k)? + 1;
            Some((c[i].parse().ok()?, c[i].len()))
        };
        let (yy, ylen) = field('y')?;
        if ylen < 2 {
            return None;
        }
        y = yy;
        m = field('m')?.0;
        d = field('d')?.0;
        if y < 100 {
            y += 2000;
        }
    }
    date_to_serial(y, m, d)?;
    Some(format!("{y:04}-{m:02}-{d:02}"))
}

/// Result of [`from_local_input`]: canonical input plus the column format it implies.
#[derive(Debug, Clone, PartialEq)]
pub struct LocalInput {
    pub input: String,
    pub format: Option<ColumnFormat>,
}

fn plain_input(s: &str) -> LocalInput {
    LocalInput {
        input: s.to_string(),
        format: None,
    }
}

/// User or pasted text in `locale` to canonical file input (+ column format it implies).
pub fn from_local_input(text: &str, locale: &str) -> LocalInput {
    let sep = separators(locale);
    if text.starts_with('=') {
        if sep.decimal != "," {
            return plain_input(text);
        }
        return plain_input(&map_outside_strings(text, |c| match c {
            ',' => '.',
            ';' => ',',
            c => c,
        }));
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return plain_input(text);
    }
    if let Some(body) = trimmed.strip_suffix('%')
        && let Some(n) = parse_local_number(body, &sep)
        && let Ok(x) = n.parse::<f64>()
    {
        return LocalInput {
            input: format_number(x / 100.0),
            format: Some(ColumnFormat::Percent),
        };
    }
    if let Some(date) = parse_local_date(trimmed, &sep.date_order) {
        return LocalInput {
            input: date,
            format: Some(ColumnFormat::Date),
        };
    }
    if let Some(n) = parse_local_number(trimmed, &sep) {
        return plain_input(n.strip_prefix('+').unwrap_or(&n));
    }
    plain_input(text)
}

/// Canonical file input to text for the edit box in `locale`.
pub fn to_local_input(input: &str, locale: &str) -> String {
    let decimal = separators(locale).decimal;
    if decimal == "." {
        return input.to_string();
    }
    if input.starts_with('=') {
        return map_outside_strings(input, |c| match c {
            ',' => ';',
            '.' => ',',
            c => c,
        });
    }
    if strict_numeric_re().is_match(input) {
        input.replacen('.', decimal, 1)
    } else {
        input.to_string()
    }
}

// ---- display formatting -------------------------------------------------------------------

/// Shortest round-trip decimal digits of `abs` as `(digits, pt)` with value `0.d1d2.. * 10^pt`.
fn decimal_digits(abs: f64, shift: i32) -> (Vec<u8>, i32) {
    if abs == 0.0 {
        return (Vec::new(), 1);
    }
    let sci = format!("{abs:e}");
    let (mant, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let digits = mant
        .bytes()
        .filter(u8::is_ascii_digit)
        .map(|b| b - b'0')
        .collect();
    (digits, exp.parse::<i32>().unwrap_or(0) + 1 + shift)
}

fn to_int_frac(digits: &[u8], pt: i32) -> (Vec<u8>, Vec<u8>) {
    if digits.is_empty() {
        return (vec![0], Vec::new());
    }
    let len = digits.len() as i32;
    if pt >= len {
        let mut int = digits.to_vec();
        int.extend(std::iter::repeat_n(0, (pt - len) as usize));
        (int, Vec::new())
    } else if pt > 0 {
        (
            digits[..pt as usize].to_vec(),
            digits[pt as usize..].to_vec(),
        )
    } else {
        let mut frac = vec![0; (-pt) as usize];
        frac.extend_from_slice(digits);
        (vec![0], frac)
    }
}

/// Adds one to a digit string; returns true on overflow (a leading 1 must be prepended).
fn increment(d: &mut [u8]) -> bool {
    for x in d.iter_mut().rev() {
        if *x == 9 {
            *x = 0;
        } else {
            *x += 1;
            return false;
        }
    }
    true
}

/// Round half away from zero (on the shortest decimal) to `max_frac` fraction digits.
fn round_frac(int: Vec<u8>, mut frac: Vec<u8>, max_frac: usize) -> (Vec<u8>, Vec<u8>) {
    if frac.len() <= max_frac {
        return (int, frac);
    }
    let up = frac[max_frac] >= 5;
    frac.truncate(max_frac);
    let mut all = int;
    all.extend(frac);
    if up && increment(&mut all) {
        all.insert(0, 1);
    }
    let split = all.len() - max_frac;
    let frac = all.split_off(split);
    (all, frac)
}

fn round_sig(mut digits: Vec<u8>, mut pt: i32, max_sig: usize) -> (Vec<u8>, i32) {
    if digits.len() > max_sig {
        let up = digits[max_sig] >= 5;
        digits.truncate(max_sig);
        if up && increment(&mut digits) {
            digits.insert(0, 1);
            digits.truncate(max_sig);
            pt += 1;
        }
    }
    while digits.last() == Some(&0) {
        digits.pop();
    }
    (digits, pt)
}

fn group_digits(int: &str, sep: &Separators, grouping: bool) -> String {
    if !grouping || int.len() < sep.min_group_len {
        return int.to_string();
    }
    let first = int.len() % 3;
    let mut out = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (i + 3 - first).is_multiple_of(3) {
            out.push_str(sep.group);
        }
        out.push(c);
    }
    out
}

fn assemble(int: &[u8], frac: &[u8], min_frac: usize, grouping: bool, sep: &Separators) -> String {
    let int: String = int.iter().map(|d| (b'0' + d) as char).collect();
    let mut frac: Vec<u8> = frac.to_vec();
    while frac.len() > min_frac && frac.last() == Some(&0) {
        frac.pop();
    }
    while frac.len() < min_frac {
        frac.push(0);
    }
    let mut out = group_digits(&int, sep, grouping);
    if !frac.is_empty() {
        out.push_str(sep.decimal);
        out.extend(frac.iter().map(|d| (b'0' + d) as char));
    }
    out
}

/// Intl `minimumFractionDigits/maximumFractionDigits` style number (no sign handling).
fn fixed(
    n: f64,
    shift: i32,
    min_frac: usize,
    max_frac: usize,
    grouping: bool,
    sep: &Separators,
) -> String {
    let (digits, pt) = decimal_digits(n.abs(), shift);
    let (int, frac) = to_int_frac(&digits, pt);
    let (int, frac) = round_frac(int, frac, max_frac);
    assemble(&int, &frac, min_frac, grouping, sep)
}

fn with_sign(n: f64, body: String) -> String {
    if n.is_sign_negative() {
        format!("-{body}")
    } else {
        body
    }
}

fn non_finite(n: f64) -> Option<String> {
    if n.is_nan() {
        Some("NaN".into())
    } else if n.is_infinite() {
        Some(with_sign(n, "\u{221e}".into()))
    } else {
        None
    }
}

fn currency_symbol(code: &str, sep: &Separators) -> String {
    match code {
        "EUR" => "\u{20ac}".into(),
        "USD" => sep.usd_symbol.into(),
        "GBP" => "\u{a3}".into(),
        "JPY" => "\u{a5}".into(),
        "CAD" => "CA$".into(),
        "AUD" => "A$".into(),
        other => other.into(),
    }
}

fn format_currency(n: f64, code: &str, sep: &Separators) -> String {
    let code = code.to_ascii_uppercase();
    let digits = if code == "JPY" { 0 } else { 2 };
    let num = fixed(n, 0, digits, digits, true, sep);
    let sym = currency_symbol(&code, sep);
    let body = match sep.cur_pos {
        CurrencyPos::Prefix => {
            let gap = if sym.chars().last().is_some_and(char::is_alphabetic) {
                NBSP
            } else {
                ""
            };
            format!("{sym}{gap}{num}")
        }
        CurrencyPos::PrefixSpace => format!("{sym}{NBSP}{num}"),
        CurrencyPos::Suffix => format!("{num}{NBSP}{sym}"),
    };
    with_sign(n, body)
}

fn format_date(serial: f64, sep: &Separators) -> String {
    let (y, m, d) = serial_to_date(serial);
    let part = |k: char| match k {
        'y' => y.to_string(),
        'm' => format!("{m:02}"),
        _ => format!("{d:02}"),
    };
    sep.date_order
        .iter()
        .map(|k| part(*k))
        .collect::<Vec<_>>()
        .join(sep.date_sep)
}

fn format_plain(n: f64, sep: &Separators) -> String {
    let (digits, pt) = decimal_digits(n.abs(), 0);
    let body = if n.fract() == 0.0 && n.abs() < 1e21 {
        let (int, frac) = to_int_frac(&digits, pt);
        assemble(&int, &frac, 0, false, sep)
    } else {
        let (digits, pt) = round_sig(digits, pt, 10);
        let (int, frac) = to_int_frac(&digits, pt);
        assemble(&int, &frac, 0, false, sep)
    };
    with_sign(n, body)
}

/// Display text of `v` in `locale` with the column (or cell) format applied.
pub fn format_value(v: &CellValue, meta: Option<&ColumnMeta>, locale: &str) -> String {
    let CellValue::Number(n) = v else {
        return to_text(v);
    };
    let n = *n;
    if let Some(s) = non_finite(n) {
        return s;
    }
    let sep = separators(locale);
    match meta.and_then(|m| m.format) {
        Some(ColumnFormat::Text) => format_number(n),
        Some(ColumnFormat::Integer) => with_sign(n, fixed(n, 0, 0, 0, true, &sep)),
        Some(ColumnFormat::Number) => with_sign(n, fixed(n, 0, 2, 2, true, &sep)),
        Some(ColumnFormat::Percent) => {
            let body = fixed(n, 2, 0, 2, true, &sep);
            with_sign(n, format!("{body}{}%", sep.percent_sep))
        }
        Some(ColumnFormat::Currency) => {
            let cur = meta.and_then(|m| m.currency.as_deref()).unwrap_or("EUR");
            if cur.len() == 3 && cur.bytes().all(|b| b.is_ascii_alphabetic()) {
                format_currency(n, cur, &sep)
            } else {
                with_sign(n, fixed(n, 0, 2, 2, true, &sep))
            }
        }
        Some(ColumnFormat::Date) => format_date(n, &sep),
        None => format_plain(n, &sep),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::sheet::values::{num, str};

    fn fli(text: &str, locale: &str) -> (String, Option<ColumnFormat>) {
        let r = from_local_input(text, locale);
        (r.input, r.format)
    }
    fn p(input: &str) -> (String, Option<ColumnFormat>) {
        (input.to_string(), None)
    }
    fn pf(input: &str, f: ColumnFormat) -> (String, Option<ColumnFormat>) {
        (input.to_string(), Some(f))
    }
    fn fv(v: f64, f: Option<ColumnFormat>, cur: Option<&str>, loc: &str) -> String {
        let m = ColumnMeta {
            width: None,
            format: f,
            currency: cur.map(String::from),
        };
        format_value(&num(v), f.map(|_| &m), loc)
    }

    #[test]
    fn from_local_input_de() {
        assert_eq!(fli("1.234,56", "de-DE"), p("1234.56"));
        assert_eq!(fli("12,5%", "de-DE"), pf("0.125", ColumnFormat::Percent));
        assert_eq!(
            fli("05.01.2026", "de-DE"),
            pf("2026-01-05", ColumnFormat::Date)
        );
        assert_eq!(fli("12,5", "de-DE"), p("12.5"));
        assert_eq!(fli("hallo", "de-DE"), p("hallo"));
        assert_eq!(
            fli("2026-01-05", "de-DE"),
            pf("2026-01-05", ColumnFormat::Date)
        );
    }

    #[test]
    fn from_local_input_de_clipboard_variants() {
        assert_eq!(fli("-1.234,56", "de-DE"), p("-1234.56"));
        assert_eq!(fli(" 1.234,56 ", "de-DE"), p("1234.56"));
        assert_eq!(fli("12,5 %", "de-DE"), pf("0.125", ColumnFormat::Percent));
        assert_eq!(
            fli("31.12.2026", "de-DE"),
            pf("2026-12-31", ColumnFormat::Date)
        );
        assert_eq!(fli("32.13.2026", "de-DE"), p("32.13.2026"));
    }

    #[test]
    fn from_local_input_en_us() {
        assert_eq!(fli("1,234.56", "en-US"), p("1234.56"));
        assert_eq!(
            fli("1/5/2026", "en-US"),
            pf("2026-01-05", ColumnFormat::Date)
        );
        assert_eq!(fli("-3", "en-US"), p("-3"));
        assert_eq!(fli("7%", "en-US"), pf("0.07", ColumnFormat::Percent));
    }

    #[test]
    fn keeps_text_empty_and_escaped_formulas() {
        assert_eq!(fli("", "en-US"), p(""));
        assert_eq!(fli("'=x", "de-DE"), p("'=x"));
        assert_eq!(fli("1.2.3", "de-DE"), p("1.2.3"));
    }

    #[test]
    fn formulas_keep_english_names_in_every_locale() {
        assert_eq!(fli("=SUM(A1;2,5)", "de-DE"), p("=SUM(A1,2.5)"));
        assert_eq!(fli("=SUM(A1,2.5)", "en-US"), p("=SUM(A1,2.5)"));
        assert_eq!(
            fli("=IF(A1>1;\"a,b\";\"c;d\")", "de-DE"),
            p("=IF(A1>1,\"a,b\",\"c;d\")")
        );
    }

    #[test]
    fn survives_an_invalid_locale() {
        assert_eq!(fli("1,5", "not a locale"), p("1,5"));
    }

    #[test]
    fn other_table_locales() {
        assert_eq!(fli("1 234,5", "fr-FR"), p("1234.5"));
        assert_eq!(
            fli("5/1/2026", "en-GB"),
            pf("2026-01-05", ColumnFormat::Date)
        );
        assert_eq!(
            fli("2026/1/5", "ja-JP"),
            pf("2026-01-05", ColumnFormat::Date)
        );
        assert_eq!(fli(".5", "en-US"), p("0.5"));
        assert_eq!(fli("+5", "en-US"), p("5"));
    }

    #[test]
    fn to_local_input_inverts() {
        assert_eq!(to_local_input("1234.56", "de-DE"), "1234,56");
        assert_eq!(to_local_input("=SUM(A1,2.5)", "de-DE"), "=SUM(A1;2,5)");
        assert_eq!(to_local_input("=SUM(A1,2.5)", "en-US"), "=SUM(A1,2.5)");
        assert_eq!(to_local_input("abc", "de-DE"), "abc");
        assert_eq!(
            from_local_input(&to_local_input("1234.56", "de-DE"), "de-DE").input,
            "1234.56"
        );
    }

    #[test]
    fn formats_by_column_format() {
        let ws = |s: String| s.replace(['\u{a0}', '\u{202f}'], " ");
        assert_eq!(
            ws(fv(
                1234.56,
                Some(ColumnFormat::Currency),
                Some("EUR"),
                "de-DE"
            )),
            "1.234,56 \u{20ac}"
        );
        let pct = fv(0.125, Some(ColumnFormat::Percent), None, "de-DE");
        assert!(pct == "12,5\u{a0}%" || pct == "12,5%", "{pct}");
        assert_eq!(
            fv(46027.0, Some(ColumnFormat::Date), None, "de-DE"),
            "05.01.2026"
        );
        assert_eq!(
            fv(1234.5, Some(ColumnFormat::Number), None, "en-US"),
            "1,234.50"
        );
        assert_eq!(fv(3.7, Some(ColumnFormat::Integer), None, "en-US"), "4");
        assert_eq!(
            fv(-1234.5, Some(ColumnFormat::Currency), Some("USD"), "en-US"),
            "-$1,234.50"
        );
        assert_eq!(
            fv(46027.0, Some(ColumnFormat::Date), None, "en-US"),
            "01/05/2026"
        );
        assert_eq!(
            fv(1.0, Some(ColumnFormat::Currency), Some("bad!"), "en-US"),
            "1.00"
        );
    }

    #[test]
    fn plain_numbers_up_to_10_significant_digits() {
        assert_eq!(fv(1.0 / 3.0, None, None, "en-US"), "0.3333333333");
        assert_eq!(fv(12345678901.0, None, None, "en-US"), "12345678901");
        assert_eq!(fv(1.5, None, None, "de-DE"), "1,5");
        assert_eq!(fv(0.1 + 0.2, None, None, "en-US"), "0.3");
        assert_eq!(fv(0.000001234, None, None, "en-US"), "0.000001234");
        assert_eq!(fv(9.99999999999, None, None, "en-US"), "10");
        assert_eq!(fv(-2.5, None, None, "en-US"), "-2.5");
        assert_eq!(fv(0.0, None, None, "en-US"), "0");
    }

    #[test]
    fn non_numbers() {
        let m = ColumnMeta {
            format: Some(ColumnFormat::Number),
            ..ColumnMeta::default()
        };
        assert_eq!(format_value(&str("a"), Some(&m), "en-US"), "a");
    }
}
