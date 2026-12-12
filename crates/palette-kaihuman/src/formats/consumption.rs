//! `.consumption.csv`: meter readings per day, column headers `Key[title:T;unit:U;yearlyTarget:N]`.
//!
//! Port of REF `formats/consumption.ts`. Two layouts, detected on parse: new (`created,Col…`) and
//! old (`Zeitstempel,Datum,Col…`). Gaps between readings are filled by linear interpolation
//! (`modified` tells the caller the file should be rewritten).

use std::collections::{BTreeMap, HashMap};
use std::sync::LazyLock;

use jiff::civil::Date;
use jiff::Span;
use regex::Regex;
use serde::Serialize;

#[derive(Debug, Clone)]
pub struct ColumnMeta {
    /// Original header string (may include `[...]`).
    pub raw_key: String,
    pub key: String,
    pub title: String,
    pub unit: String,
    /// 0 = not set.
    pub yearly_target: f64,
    pub higher_is_better: bool,
}

#[derive(Debug, Clone)]
pub struct DailyEntry {
    /// `YYYY-MM-DD`.
    pub date: String,
    /// Absolute meter readings (NaN = missing).
    pub readings: HashMap<String, f64>,
    /// Daily consumption.
    pub deltas: HashMap<String, f64>,
    /// Gap-filled, not original data.
    pub interpolated: bool,
}

#[derive(Debug, Clone)]
pub struct ConsumptionData {
    pub raw_header_line: String,
    pub first_col_name: String,
    /// `Datum` for the old layout, empty for the new one.
    pub second_col_name: String,
    pub columns: Vec<ColumnMeta>,
    pub entries: Vec<DailyEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MonthlyStats {
    pub year: i32,
    pub month: i32,
    pub total_by_key: BTreeMap<String, f64>,
    pub avg_per_day_by_key: BTreeMap<String, f64>,
    pub days_count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct YearlyStats {
    pub year: i32,
    pub total_by_key: BTreeMap<String, f64>,
    pub avg_per_day_by_key: BTreeMap<String, f64>,
    pub days_count: usize,
}

/// What `buildRawKey` / `addColumn` take.
#[derive(Debug, Clone, Default)]
pub struct ColumnSpec {
    pub key: String,
    pub title: String,
    pub unit: String,
    pub yearly_target: f64,
    pub higher_is_better: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompareMode {
    Avg,
    Cumulative,
}

pub const MONTH_NAMES: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

/// JS `Number(s)` for decimal text: NaN unless it is one number, `""` is 0.
fn js_number(s: &str) -> f64 {
    let t = js_trim(s);
    if t.is_empty() {
        return 0.0;
    }
    if !t.chars().all(|c| c.is_ascii_digit() || "+-.eE".contains(c)) {
        return f64::NAN;
    }
    t.parse().unwrap_or(f64::NAN)
}

fn parse_num(s: &str) -> f64 {
    if s.is_empty() {
        return f64::NAN;
    }
    js_number(&s.replacen(',', ".", 1))
}

fn parse_column_meta(header: &str) -> ColumnMeta {
    let Some(open) = header.find('[') else {
        return ColumnMeta {
            raw_key: header.to_string(),
            key: header.trim().to_string(),
            title: header.trim().to_string(),
            unit: String::new(),
            yearly_target: 0.0,
            higher_is_better: false,
        };
    };
    let key = header[..open].trim().to_string();
    let meta_str = match header.rfind(']') {
        Some(close) if close > open => &header[open + 1..close],
        _ => "",
    };
    let mut meta: HashMap<&str, &str> = HashMap::new();
    for part in meta_str.split(';') {
        if let Some(i) = part.find(':').filter(|i| *i > 0) {
            meta.insert(part[..i].trim(), part[i + 1..].trim());
        }
    }
    ColumnMeta {
        raw_key: header.to_string(),
        title: meta.get("title").map_or(key.clone(), |s| s.to_string()),
        unit: meta.get("unit").map_or(String::new(), |s| s.to_string()),
        yearly_target: match meta.get("yearlyTarget") {
            Some(s) if !s.is_empty() => js_number(&s.replacen(',', ".", 1)),
            _ => 0.0,
        },
        higher_is_better: meta.get("higherIsBetter") == Some(&"true"),
        key,
    }
}

fn parse_csv_line(line: &str) -> Vec<String> {
    let mut fields = vec![];
    let mut cur = String::new();
    let mut quoted = false;
    for ch in line.chars() {
        match ch {
            '"' => quoted = !quoted,
            ',' if !quoted => {
                fields.push(js_trim(&cur).to_string());
                cur.clear();
            }
            c => cur.push(c),
        }
    }
    fields.push(js_trim(&cur).to_string());
    fields
}

/// JS `new Date(y, m - 1, d)`: out-of-range month and day roll over.
fn js_date(y: i64, mo: i64, d: i64) -> Option<Date> {
    Date::new(i16::try_from(y).ok()?, 1, 1)
        .ok()?
        .checked_add(Span::new().months(mo - 1))
        .ok()?
        .checked_add(Span::new().days(d - 1))
        .ok()
}

fn parse_ddmmyyyy(s: &str) -> Option<Date> {
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(\d{1,2})\.(\d{1,2})\.(\d{4})").unwrap());
    let c = RE.captures(s)?;
    let n = |i: usize| c[i].parse::<i64>().unwrap_or(0);
    js_date(n(3), n(2), n(1))
}

/// `YYYY-MM-DD` or `DD.MM.YYYY`.
fn parse_date(s: &str) -> Option<Date> {
    static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{4}-\d{2}-\d{2}").unwrap());
    if !RE.is_match(s) {
        return parse_ddmmyyyy(s);
    }
    let mut it = s.split('-').map(js_number);
    let (y, mo, d) = (it.next()?, it.next()?, it.next()?);
    if [y, mo, d].iter().any(|v| v.is_nan() || *v == 0.0) {
        return None;
    }
    js_date(y as i64, mo as i64, d as i64)
}

fn to_iso(d: Date) -> String {
    format!("{}-{:02}-{:02}", d.year(), d.month(), d.day())
}

fn to_display_date(iso: &str) -> String {
    let p: Vec<&str> = iso.split('-').collect();
    let get = |i: usize| p.get(i).copied().unwrap_or("undefined");
    format!("{}.{}.{}", get(2), get(1), get(0))
}

/// Usage between two cumulative readings. A drop means the meter was replaced and the new one
/// started at 0, so the new reading itself is the usage (never negative).
pub fn reading_delta(prev: f64, curr: f64) -> f64 {
    if curr < prev {
        curr
    } else {
        curr - prev
    }
}

fn known(v: Option<&f64>) -> Option<f64> {
    v.copied().filter(|v| !v.is_nan())
}

fn delta_for(prev: Option<&HashMap<String, f64>>, key: &str, curr: Option<&f64>) -> f64 {
    match (known(curr), prev.and_then(|p| known(p.get(key)))) {
        (Some(c), Some(p)) => reading_delta(p, c),
        _ => 0.0,
    }
}

struct RawRow {
    date: Date,
    readings: HashMap<String, f64>,
    interpolated: bool,
}

pub fn parse_consumption(raw: &str) -> (ConsumptionData, bool) {
    let lines: Vec<&str> = raw.split('\n').filter(|l| !js_trim(l).is_empty()).collect();
    let empty = ConsumptionData {
        raw_header_line: String::new(),
        first_col_name: "created".into(),
        second_col_name: String::new(),
        columns: vec![],
        entries: vec![],
    };
    let Some(&header_line) = lines.first() else {
        return (empty, false);
    };
    let headers = parse_csv_line(header_line);
    static OLD: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\d{1,2}\.\d{1,2}\.\d{4}").unwrap());
    let mut old = false;
    if headers.len() >= 2 && !headers[1].contains('[') {
        old = if lines.len() >= 2 {
            let first = parse_csv_line(lines[1]);
            OLD.is_match(js_trim(first.get(1).map_or("", |s| s)))
        } else {
            headers[0] == "Zeitstempel"
        };
    }
    let first_col_name = headers[0].clone();
    let second_col_name = if old {
        headers[1].clone()
    } else {
        String::new()
    };
    let offset = if old { 2 } else { 1 };
    let columns: Vec<ColumnMeta> = headers[offset.min(headers.len())..]
        .iter()
        .map(|h| parse_column_meta(h))
        .collect();

    let mut deduped: BTreeMap<Date, RawRow> = BTreeMap::new();
    let mut rows: Vec<RawRow> = vec![];
    for line in &lines[1..] {
        let fields = parse_csv_line(line);
        let date = if old {
            if fields.len() < 2 {
                continue;
            }
            parse_ddmmyyyy(js_trim(&fields[1]))
        } else {
            parse_date(js_trim(&fields[0]))
        };
        let Some(date) = date else { continue };
        let readings = columns
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let v = fields.get(i + offset).map_or("", |s| js_trim(s));
                (
                    c.key.clone(),
                    if v.is_empty() { f64::NAN } else { parse_num(v) },
                )
            })
            .collect();
        rows.push(RawRow {
            date,
            readings,
            interpolated: false,
        });
    }
    rows.sort_by_key(|r| r.date);
    for r in rows {
        deduped.insert(r.date, r);
    }
    let sorted: Vec<RawRow> = deduped.into_values().collect();

    let mut modified = false;
    let mut filled: Vec<RawRow> = vec![];
    for (i, curr) in sorted.iter().enumerate() {
        filled.push(RawRow {
            date: curr.date,
            readings: curr.readings.clone(),
            interpolated: false,
        });
        let Some(next) = sorted.get(i + 1) else {
            continue;
        };
        let gap = curr.date.until(next.date).map_or(0, |s| s.get_days());
        if gap <= 1 {
            continue;
        }
        modified = true;
        for d in 1..gap {
            let t = d as f64 / gap as f64;
            let Ok(date) = curr.date.checked_add(Span::new().days(d)) else {
                continue;
            };
            let readings = columns
                .iter()
                .map(|c| {
                    let v = match (
                        known(curr.readings.get(&c.key)),
                        known(next.readings.get(&c.key)),
                    ) {
                        (Some(r0), Some(r1)) => {
                            if r1 < r0 {
                                r1 * t
                            } else {
                                r0 + (r1 - r0) * t
                            }
                        }
                        _ => f64::NAN,
                    };
                    (c.key.clone(), v)
                })
                .collect();
            filled.push(RawRow {
                date,
                readings,
                interpolated: true,
            });
        }
    }
    filled.sort_by_key(|r| r.date);

    let entries = (0..filled.len())
        .map(|i| {
            let row = &filled[i];
            let prev = i.checked_sub(1).map(|p| &filled[p].readings);
            let deltas = columns
                .iter()
                .map(|c| {
                    let d = if i == 0 {
                        0.0
                    } else {
                        delta_for(prev, &c.key, row.readings.get(&c.key))
                    };
                    (c.key.clone(), d)
                })
                .collect();
            DailyEntry {
                date: to_iso(row.date),
                readings: row.readings.clone(),
                deltas,
                interpolated: row.interpolated,
            }
        })
        .collect();
    (
        ConsumptionData {
            raw_header_line: header_line.to_string(),
            first_col_name,
            second_col_name,
            columns,
            entries,
        },
        modified,
    )
}

/// JS `Number.prototype.toFixed(3)`: exact decimal value, ties away from zero.
pub fn to_fixed3(v: f64) -> String {
    if v.is_nan() {
        return "NaN".into();
    }
    if v.is_infinite() {
        return if v < 0.0 { "-Infinity" } else { "Infinity" }.into();
    }
    let a = v.abs();
    let x = a * 16.0;
    // the only exact ties are odd multiples of 1/16; Rust rounds those to even
    let tie = x.fract() == 0.0 && x % 2.0 == 1.0;
    let a = if tie {
        f64::from_bits(a.to_bits() + 1)
    } else {
        a
    };
    let s = format!("{a:.3}");
    if v < 0.0 {
        format!("-{s}")
    } else {
        s
    }
}

fn format_value(val: f64) -> String {
    if val.is_nan() {
        return String::new();
    }
    let r = (val + 0.5).floor();
    if (val - r).abs() < 0.0005 {
        if r == 0.0 {
            "0".into()
        } else {
            format!("{r}")
        }
    } else {
        to_fixed3(val)
    }
}

pub fn serialize_consumption(data: &ConsumptionData) -> String {
    let mut lines = vec![data.raw_header_line.clone()];
    for e in &data.entries {
        let mut row: Vec<String> = vec![];
        if data.second_col_name.is_empty() {
            row.push(e.date.clone());
        } else {
            let d = to_display_date(&e.date);
            row.push(format!("{d} 00:00:00"));
            row.push(d);
        }
        for c in &data.columns {
            row.push(
                e.readings
                    .get(&c.key)
                    .map_or(String::new(), |v| format_value(*v)),
            );
        }
        lines.push(row.join(","));
    }
    lines.join("\n")
}

/// `(total, avg per day)` of every column over `entries`.
fn totals(
    data: &ConsumptionData,
    entries: &[&DailyEntry],
) -> (BTreeMap<String, f64>, BTreeMap<String, f64>) {
    let (mut total, mut avg) = (BTreeMap::new(), BTreeMap::new());
    for c in &data.columns {
        let vals: Vec<f64> = entries
            .iter()
            .map(|e| e.deltas.get(&c.key).copied().unwrap_or(0.0))
            .filter(|v| v.is_finite())
            .collect();
        let sum: f64 = vals.iter().sum();
        total.insert(c.key.clone(), sum);
        avg.insert(
            c.key.clone(),
            if vals.is_empty() {
                0.0
            } else {
                sum / vals.len() as f64
            },
        );
    }
    (total, avg)
}

fn ym(date: &str) -> (i32, i32) {
    let mut p = date.split('-').map(|s| s.parse::<i32>().unwrap_or(0));
    (p.next().unwrap_or(0), p.next().unwrap_or(0))
}

pub fn get_monthly_stats(data: &ConsumptionData) -> Vec<MonthlyStats> {
    let mut map: BTreeMap<(i32, i32), Vec<&DailyEntry>> = BTreeMap::new();
    for e in &data.entries {
        map.entry(ym(&e.date)).or_default().push(e);
    }
    map.into_iter()
        .map(|((year, month), entries)| {
            let (total_by_key, avg_per_day_by_key) = totals(data, &entries);
            MonthlyStats {
                year,
                month,
                total_by_key,
                avg_per_day_by_key,
                days_count: entries.len(),
            }
        })
        .collect()
}

pub fn get_yearly_stats(data: &ConsumptionData) -> Vec<YearlyStats> {
    let mut map: BTreeMap<i32, Vec<&DailyEntry>> = BTreeMap::new();
    for e in &data.entries {
        map.entry(ym(&e.date).0).or_default().push(e);
    }
    map.into_iter()
        .map(|(year, entries)| {
            let (total_by_key, avg_per_day_by_key) = totals(data, &entries);
            YearlyStats {
                year,
                total_by_key,
                avg_per_day_by_key,
                days_count: entries.len(),
            }
        })
        .collect()
}

pub fn build_raw_key(meta: &ColumnSpec) -> String {
    let mut parts: Vec<String> = vec![];
    if !meta.title.is_empty() && meta.title != meta.key {
        parts.push(format!("title:{}", meta.title));
    }
    if !meta.unit.is_empty() {
        parts.push(format!("unit:{}", meta.unit));
    }
    if meta.yearly_target > 0.0 {
        parts.push(format!("yearlyTarget:{}", meta.yearly_target));
    }
    if meta.higher_is_better {
        parts.push("higherIsBetter:true".into());
    }
    if parts.is_empty() {
        meta.key.clone()
    } else {
        format!("{}[{}]", meta.key, parts.join(";"))
    }
}

fn build_header_line(data: &ConsumptionData, columns: &[ColumnMeta]) -> String {
    let mut cols = vec![data.first_col_name.as_str()];
    if !data.second_col_name.is_empty() {
        cols.push(&data.second_col_name);
    }
    cols.extend(columns.iter().map(|c| c.raw_key.as_str()));
    cols.join(",")
}

pub fn add_column(data: &ConsumptionData, meta: &ColumnSpec) -> ConsumptionData {
    let col = ColumnMeta {
        raw_key: build_raw_key(meta),
        key: meta.key.clone(),
        title: if meta.title.is_empty() {
            meta.key.clone()
        } else {
            meta.title.clone()
        },
        unit: meta.unit.clone(),
        yearly_target: meta.yearly_target,
        higher_is_better: meta.higher_is_better,
    };
    let mut columns = data.columns.clone();
    columns.push(col);
    let mut entries = data.entries.clone();
    for e in &mut entries {
        e.readings.insert(meta.key.clone(), f64::NAN);
        e.deltas.insert(meta.key.clone(), 0.0);
    }
    ConsumptionData {
        raw_header_line: build_header_line(data, &columns),
        columns,
        entries,
        ..data.clone()
    }
}

pub fn remove_column(data: &ConsumptionData, key: &str) -> ConsumptionData {
    let columns: Vec<ColumnMeta> = data
        .columns
        .iter()
        .filter(|c| c.key != key)
        .cloned()
        .collect();
    let mut entries = data.entries.clone();
    for e in &mut entries {
        e.readings.remove(key);
        e.deltas.remove(key);
    }
    ConsumptionData {
        raw_header_line: build_header_line(data, &columns),
        columns,
        entries,
        ..data.clone()
    }
}

/// Adds the entry for `date`; an existing date leaves the data unchanged.
pub fn add_consumption_entry(
    data: &ConsumptionData,
    date: &str,
    readings: &HashMap<String, f64>,
) -> ConsumptionData {
    if data.entries.iter().any(|e| e.date == date) {
        return data.clone();
    }
    let mut sorted: Vec<&DailyEntry> = data.entries.iter().collect();
    sorted.sort_by(|a, b| a.date.cmp(&b.date));
    let prev = sorted.iter().rfind(|e| e.date.as_str() < date);
    let deltas = data
        .columns
        .iter()
        .map(|c| {
            (
                c.key.clone(),
                delta_for(prev.map(|p| &p.readings), &c.key, readings.get(&c.key)),
            )
        })
        .collect();
    let mut entries = data.entries.clone();
    entries.push(DailyEntry {
        date: date.to_string(),
        readings: readings.clone(),
        deltas,
        interpolated: false,
    });
    entries.sort_by(|a, b| a.date.cmp(&b.date));
    ConsumptionData {
        entries,
        ..data.clone()
    }
}

/// Same calendar day one year earlier. Feb 29 maps to a date that does not exist, so lookups miss.
pub fn same_day_last_year(date: &str) -> String {
    let year: i32 = date.get(..4).and_then(|y| y.parse().ok()).unwrap_or(0);
    format!("{:04}{}", year - 1, date.get(4..).unwrap_or(""))
}

/// Change of a month's average per day against the same month a year earlier, in percent.
pub fn month_pct_change(stats: &[MonthlyStats], year: i32, month: i32, key: &str) -> Option<f64> {
    let avg = |y| {
        stats
            .iter()
            .find(|s| s.year == y && s.month == month)
            .and_then(|s| s.avg_per_day_by_key.get(key).copied())
    };
    let (curr, prev) = (avg(year)?, avg(year - 1)?);
    (prev != 0.0).then(|| (curr - prev) / prev * 100.0)
}

/// Twelve values (Jan..Dec) per year, `None` where a month has no data; cumulative = running sum.
pub fn compare_year_data(
    stats: &[MonthlyStats],
    years: &[i32],
    key: &str,
    mode: CompareMode,
) -> Vec<Vec<Option<f64>>> {
    years
        .iter()
        .map(|&year| {
            let monthly = (1..=12).map(|m| {
                let s = stats.iter().find(|s| s.year == year && s.month == m)?;
                match mode {
                    CompareMode::Avg => s.avg_per_day_by_key.get(key).copied(),
                    CompareMode::Cumulative => s.total_by_key.get(key).copied(),
                }
            });
            if mode == CompareMode::Avg {
                return monthly.collect();
            }
            let mut sum = 0.0;
            monthly
                .map(|v| {
                    v.map(|v| {
                        sum += v;
                        sum
                    })
                })
                .collect()
        })
        .collect()
}

/// Legend tap: from "all" isolate the year, a lone year resets to all, otherwise toggle (never empty).
pub fn toggle_compare_year(active: &[i32], years: &[i32], year: i32) -> Vec<i32> {
    if active.len() == years.len() {
        return vec![year];
    }
    if active.len() == 1 && active.contains(&year) {
        return years.to_vec();
    }
    let mut next = active.to_vec();
    if let Some(i) = next.iter().position(|y| *y == year) {
        next.remove(i);
    } else {
        next.push(year);
    }
    if next.is_empty() {
        years.to_vec()
    } else {
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CSV: &str = "created,Gas[title:Gas;unit:m3]\n2025-01-01,0\n2025-01-31,30\n2025-02-01,31\n2025-02-28,59\n2026-01-01,100\n2026-01-31,160";

    fn lines(l: &[&str]) -> String {
        l.join("\n")
    }

    fn deltas(d: &ConsumptionData, k: &str) -> Vec<f64> {
        d.entries.iter().map(|e| e.deltas[k]).collect()
    }

    #[test]
    fn same_day_last_year_keeps_the_calendar_day() {
        assert_eq!(same_day_last_year("2026-10-08"), "2025-10-08");
        assert_eq!(same_day_last_year("2026-01-01"), "2025-01-01");
        assert_eq!(same_day_last_year("2024-02-29"), "2023-02-29");
    }

    #[test]
    fn month_comparison_helpers() {
        let (data, _) = parse_consumption(CSV);
        let stats = get_monthly_stats(&data);
        let avg = |y, m| {
            stats
                .iter()
                .find(|s| s.year == y && s.month == m)
                .map(|s| s.avg_per_day_by_key["Gas"])
                .unwrap_or(0.0)
        };
        let jan26 = month_pct_change(&stats, 2026, 1, "Gas").unwrap();
        assert!((jan26 - (avg(2026, 1) - avg(2025, 1)) / avg(2025, 1) * 100.0).abs() < 1e-9);
        assert_eq!(month_pct_change(&stats, 2025, 1, "Gas"), None);

        let both = compare_year_data(&stats, &[2025, 2026], "Gas", CompareMode::Cumulative);
        let (y25, y26) = (&both[0], &both[1]);
        assert_eq!(y25.len(), 12);
        assert_eq!(y26[11], None);
        assert!(y25[1].unwrap() > y25[0].unwrap());
        assert!(y26[0].unwrap() > 0.0);
        let avg25 = compare_year_data(&stats, &[2025], "Gas", CompareMode::Avg);
        assert!(avg25[0][0].unwrap() > 0.0);
    }

    #[test]
    fn toggles_years_like_the_web_legend() {
        let years = [2024, 2025, 2026];
        assert_eq!(toggle_compare_year(&years, &years, 2025), [2025]);
        assert_eq!(toggle_compare_year(&[2025], &years, 2025), years);
        let mut v = toggle_compare_year(&[2025], &years, 2026);
        v.sort();
        assert_eq!(v, [2025, 2026]);
        assert!(!toggle_compare_year(&[2025, 2026], &years, 2025).contains(&2025));
    }

    #[test]
    fn meter_reset_counts_the_new_reading_as_usage() {
        let (d, _) = parse_consumption(&lines(&[
            "created,Gas[unit:m3]",
            "2025-01-01,100",
            "2025-01-02,110",
            "2025-01-03,4",
        ]));
        assert_eq!(deltas(&d, "Gas"), [0.0, 10.0, 4.0]);
    }

    #[test]
    fn meter_reset_inside_a_gap_spreads_the_new_meter_from_zero() {
        let (d, _) = parse_consumption(&lines(&[
            "created,Gas[unit:m3]",
            "2025-01-01,100",
            "2025-01-05,8",
        ]));
        let ds = deltas(&d, "Gas")[1..].to_vec();
        assert_eq!(ds.len(), 4);
        assert!(ds.iter().all(|d| *d > 0.0));
        assert!((ds.iter().sum::<f64>() - 8.0).abs() < 1e-9);
    }

    #[test]
    fn add_entry_counts_the_new_reading_after_a_reset() {
        let (d, _) = parse_consumption(&lines(&[
            "created,Gas[unit:m3]",
            "2025-01-01,100",
            "2025-01-02,110",
        ]));
        let next = add_consumption_entry(&d, "2025-01-03", &HashMap::from([("Gas".into(), 3.0)]));
        assert_eq!(next.entries.last().unwrap().deltas["Gas"], 3.0);
        // an existing date changes nothing
        let same = add_consumption_entry(&d, "2025-01-02", &HashMap::from([("Gas".into(), 3.0)]));
        assert_eq!(same.entries.len(), 2);
    }

    #[test]
    fn reading_delta_rules() {
        assert_eq!(reading_delta(5.0, 8.0), 3.0);
        assert_eq!(reading_delta(8.0, 5.0), 5.0);
    }

    #[test]
    fn to_fixed3_matches_js() {
        assert_eq!(to_fixed3(110.5), "110.500");
        assert_eq!(to_fixed3(0.0625), "0.063"); // JS rounds the exact tie up
        assert_eq!(to_fixed3(-0.0625), "-0.063");
        assert_eq!(to_fixed3(1.0004), "1.000");
        assert_eq!(to_fixed3(2.3456), "2.346");
    }

    #[test]
    fn new_format_round_trips_byte_exact_without_a_trailing_newline() {
        let raw = lines(&[
            "created,Gas[title:Gas;unit:m3],Strom[unit:kWh;yearlyTarget:3500]",
            "2025-01-01,100,5.250",
            "2025-01-02,110,",
            "2025-01-03,,7",
        ]);
        let (d, modified) = parse_consumption(&raw);
        assert!(!modified);
        assert_eq!(serialize_consumption(&d), raw);
        assert_eq!(d.columns[1].yearly_target, 3500.0);
        assert_eq!(d.columns[0].title, "Gas");
        assert_eq!(d.columns[1].title, "Strom");
        assert_eq!(d.columns[1].unit, "kWh");
    }

    #[test]
    fn old_format_round_trips_with_display_dates() {
        let raw = lines(&[
            "Zeitstempel,Datum,Gas[unit:m3]",
            "01.01.2025 00:00:00,01.01.2025,100",
            "02.01.2025 00:00:00,02.01.2025,110.500",
        ]);
        let (d, _) = parse_consumption(&raw);
        assert_eq!(d.second_col_name, "Datum");
        assert_eq!(d.entries[1].date, "2025-01-02");
        assert_eq!(serialize_consumption(&d), raw);
    }

    #[test]
    fn german_decimals_in_quotes_and_dedupe() {
        let (d, _) = parse_consumption(&lines(&[
            "created,Gas[unit:m3]",
            "2025-01-01,\"19154,515\"",
            "2025-01-01,7",
        ]));
        assert_eq!(d.entries.len(), 1);
        assert_eq!(d.entries[0].readings["Gas"], 7.0);
        let (d, _) = parse_consumption("created,Gas\n2025-01-01,\"19154,515\"");
        assert_eq!(d.entries[0].readings["Gas"], 19154.515);
    }

    #[test]
    fn gaps_are_interpolated_and_flagged() {
        let (d, modified) = parse_consumption(&lines(&[
            "created,Gas[unit:m3]",
            "2025-01-01,10",
            "2025-01-04,13",
        ]));
        assert!(modified);
        let dates: Vec<_> = d.entries.iter().map(|e| e.date.as_str()).collect();
        assert_eq!(
            dates,
            ["2025-01-01", "2025-01-02", "2025-01-03", "2025-01-04"]
        );
        assert_eq!(d.entries[1].readings["Gas"], 11.0);
        assert!(d.entries[1].interpolated && !d.entries[3].interpolated);
        assert_eq!(
            serialize_consumption(&d),
            "created,Gas[unit:m3]\n2025-01-01,10\n2025-01-02,11\n2025-01-03,12\n2025-01-04,13"
        );
    }

    #[test]
    fn empty_and_header_only_files() {
        let (d, m) = parse_consumption("");
        assert!(!m && d.columns.is_empty() && d.first_col_name == "created");
        let (d, _) = parse_consumption("Zeitstempel,Datum,Gas");
        assert_eq!(d.second_col_name, "Datum");
        assert_eq!(d.columns.len(), 1);
    }

    #[test]
    fn stats_per_month_and_year() {
        let (d, _) = parse_consumption(&lines(&[
            "created,Gas[unit:m3]",
            "2025-01-30,10",
            "2025-01-31,13",
            "2025-02-01,14",
        ]));
        let m = get_monthly_stats(&d);
        assert_eq!((m[0].year, m[0].month, m[0].days_count), (2025, 1, 2));
        assert_eq!(m[0].total_by_key["Gas"], 3.0);
        assert_eq!(m[0].avg_per_day_by_key["Gas"], 1.5);
        let y = get_yearly_stats(&d);
        assert_eq!(
            (y.len(), y[0].days_count, y[0].total_by_key["Gas"]),
            (1, 4 - 1, 4.0)
        );
    }

    #[test]
    fn columns_add_and_remove_rewrite_the_header() {
        let (d, _) = parse_consumption(&lines(&["created,Gas[unit:m3]", "2025-01-01,10"]));
        let spec = ColumnSpec {
            key: "Wasser".into(),
            title: "Water".into(),
            unit: "m3".into(),
            yearly_target: 120.0,
            higher_is_better: true,
        };
        assert_eq!(
            build_raw_key(&spec),
            "Wasser[title:Water;unit:m3;yearlyTarget:120;higherIsBetter:true]"
        );
        assert_eq!(
            build_raw_key(&ColumnSpec {
                key: "X".into(),
                title: "X".into(),
                ..Default::default()
            }),
            "X"
        );
        let d2 = add_column(&d, &spec);
        assert_eq!(
            d2.raw_header_line,
            "created,Gas[unit:m3],Wasser[title:Water;unit:m3;yearlyTarget:120;higherIsBetter:true]"
        );
        assert_eq!(
            serialize_consumption(&d2),
            format!("{}\n2025-01-01,10,", d2.raw_header_line)
        );
        let d3 = remove_column(&d2, "Gas");
        assert_eq!(
            serialize_consumption(&d3),
            format!(
                "created,{}\n2025-01-01,",
                "Wasser[title:Water;unit:m3;yearlyTarget:120;higherIsBetter:true]"
            )
        );
    }
}
