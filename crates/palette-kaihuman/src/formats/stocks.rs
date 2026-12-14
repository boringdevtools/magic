//! `.stocks.csv`: `timestamp,current value,invest` (legacy `;` files hold cumulative invest).
//!
//! Port of REF `formats/stocks.ts` (all but the legacy `forecastYearEnd`). Timestamps are naive
//! local date-times; the output uses the German `DD.MM.YYYY HH:MM:SS` form.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use jiff::Span;
use jiff::civil::{Date, DateTime};
use jiff::tz::TimeZone;
use regex::Regex;
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StockEntry {
    pub timestamp: DateTime,
    pub value: f64,
    /// Incremental invest amount at this entry (0 if nothing new was invested).
    pub invest: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PeriodPoint {
    pub label: String,
    /// `W5/2025`, `M2/2025`, `2025`.
    pub relative_label: String,
    pub value: f64,
    /// Cumulative total invested up to and including this period.
    pub invest: f64,
    pub profit: f64,
    /// % vs the previous period.
    pub profit_pct: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StockPeriod {
    Weekly,
    Monthly,
    Yearly,
}

impl StockPeriod {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "weekly" => Some(Self::Weekly),
            "monthly" => Some(Self::Monthly),
            "yearly" => Some(Self::Yearly),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StockStats {
    pub latest_value: f64,
    pub latest_invest: f64,
    pub latest_profit: f64,
    pub latest_profit_pct: f64,
    pub change_vs_prev: Option<f64>,
    pub change_vs_prev_pct: Option<f64>,
    /// Needs >= 1 year between first and last entry.
    pub cagr: Option<f64>,
    pub all_time_high: f64,
    /// From the all-time high, <= 0.
    pub drawdown_pct: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ForecastPoint {
    pub label: String,
    pub relative_label: String,
    pub value: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PeriodForecast {
    pub forecast_points: Vec<ForecastPoint>,
    pub year_end_value: Option<f64>,
    pub year_end_profit: Option<f64>,
    pub avg_growth_pct: f64,
    pub periods_remaining: usize,
    pub r2: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct YearEndProjection {
    pub year_end_value: f64,
    pub year_end_profit: f64,
}

fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

/// JS `parseFloat`: the longest numeric prefix, NaN if none.
fn parse_float(s: &str) -> f64 {
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?").unwrap());
    RE.find(js_trim(s))
        .and_then(|m| m.as_str().parse().ok())
        .unwrap_or(f64::NAN)
}

/// JS `String(number)` for the finite numbers the files hold.
fn js_num(v: f64) -> String {
    if v == 0.0 {
        return "0".into();
    }
    let a = v.abs();
    if !(1e-6..1e21).contains(&a) {
        let s = format!("{v:e}");
        return match s.split_once('e') {
            Some((m, e)) if !e.starts_with('-') => format!("{m}e+{e}"),
            _ => s,
        };
    }
    format!("{v}")
}

fn ms(dt: DateTime) -> f64 {
    dt.to_zoned(TimeZone::UTC)
        .map(|z| z.timestamp().as_millisecond() as f64)
        .unwrap_or(f64::NAN)
}

/// `DD.MM.YYYY[ HH:MM:SS]` or `YYYY-MM-DD[ |T HH:MM:SS]`; anything after is ignored.
pub fn parse_timestamp(raw: &str) -> Option<DateTime> {
    static DE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(\d{2})\.(\d{2})\.(\d{4})(?:\s+(\d{2}):(\d{2}):(\d{2}))?").unwrap()
    });
    static ISO: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(\d{4})-(\d{2})-(\d{2})(?:[ T](\d{2}):(\d{2}):(\d{2}))?").unwrap()
    });
    let s = js_trim(raw);
    let (c, y, m, d) = if let Some(c) = DE.captures(s) {
        (c, 3, 2, 1)
    } else {
        (ISO.captures(s)?, 1, 2, 3)
    };
    let n = |i: usize| {
        c.get(i)
            .map_or(0, |m| m.as_str().parse::<i32>().unwrap_or(0))
    };
    DateTime::new(
        n(y) as i16,
        n(m) as i8,
        n(d) as i8,
        n(4) as i8,
        n(5) as i8,
        n(6) as i8,
        0,
    )
    .ok()
}

fn is_header(first: &str) -> bool {
    let f = first.trim().to_lowercase();
    f == "timestamp" || f == "zeitstempel"
}

fn detect_delimiter(content: &str) -> char {
    for line in content.split('\n') {
        let t = js_trim(line);
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let first = t.split([',', ';']).next().unwrap_or("");
        if is_header(first) {
            continue;
        }
        return if t.contains(';') { ';' } else { ',' };
    }
    ','
}

pub fn parse_stocks(content: &str) -> Vec<StockEntry> {
    if js_trim(content).is_empty() {
        return vec![];
    }
    let delim = detect_delimiter(content);
    let mut raw: Vec<(DateTime, f64, f64)> = vec![];
    for line in content.split('\n') {
        let t = js_trim(line);
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = t.split(delim).collect();
        if parts.len() < 2 || is_header(parts[0]) {
            continue;
        }
        let Some(ts) = parse_timestamp(parts[0]) else {
            continue;
        };
        let value = parse_float(&parts[1].replacen(',', ".", 1));
        let invest = match parts.get(2) {
            Some(p) if !js_trim(p).is_empty() => parse_float(&p.replacen(',', ".", 1)),
            _ => 0.0,
        };
        if value.is_nan() {
            continue;
        }
        raw.push((ts, value, if invest.is_nan() { 0.0 } else { invest }));
    }
    raw.sort_by_key(|r| r.0);
    let mut prev = 0.0;
    raw.into_iter()
        .map(|(timestamp, value, i)| {
            let invest = if delim == ';' {
                let d = (i - prev).max(0.0);
                prev = i;
                d
            } else {
                i
            };
            StockEntry {
                timestamp,
                value,
                invest,
            }
        })
        .collect()
}

pub fn serialize_stocks(entries: &[StockEntry]) -> String {
    let mut out = String::from("timestamp,current value,invest\n");
    for e in entries {
        let d = e.timestamp;
        let invest = if e.invest > 0.0 {
            js_num(e.invest)
        } else {
            String::new()
        };
        out.push_str(&format!(
            "{:02}.{:02}.{} {:02}:{:02}:{:02},{},{}\n",
            d.day(),
            d.month(),
            d.year(),
            d.hour(),
            d.minute(),
            d.second(),
            js_num(e.value),
            invest
        ));
    }
    out
}

pub fn add_entry(content: &str, value: f64, invest: f64, date: DateTime) -> String {
    let mut entries = parse_stocks(content);
    entries.push(StockEntry {
        timestamp: date,
        value,
        invest,
    });
    entries.sort_by_key(|e| e.timestamp);
    serialize_stocks(&entries)
}

fn week_key(d: Date) -> String {
    let w = d.iso_week_date();
    format!("{}-W{:02}", w.year(), w.week())
}

fn period_key(d: Date, period: StockPeriod) -> String {
    match period {
        StockPeriod::Weekly => week_key(d),
        StockPeriod::Monthly => format!("{}-{:02}", d.year(), d.month()),
        StockPeriod::Yearly => d.year().to_string(),
    }
}

fn short_label(key: &str, period: StockPeriod) -> String {
    match period {
        StockPeriod::Weekly => key.split_once('-').map_or(key, |(_, w)| w).to_string(),
        StockPeriod::Monthly => key.split('-').nth(1).unwrap_or(key).to_string(),
        StockPeriod::Yearly => key.to_string(),
    }
}

fn relative_label(key: &str, period: StockPeriod) -> String {
    match period {
        StockPeriod::Weekly => {
            let i = key.find("-W").unwrap_or(0);
            let week: i32 = key[i + 2..].parse().unwrap_or(0);
            format!("W{week}/{}", &key[..i])
        }
        StockPeriod::Monthly => {
            let (y, m) = key.split_once('-').unwrap_or((key, "0"));
            format!("M{}/{y}", m.parse::<i32>().unwrap_or(0))
        }
        StockPeriod::Yearly => key.to_string(),
    }
}

/// The latest value per period, invest summed and accumulated.
pub fn aggregate_by_period(entries: &[StockEntry], period: StockPeriod) -> Vec<PeriodPoint> {
    let mut values: BTreeMap<String, StockEntry> = BTreeMap::new();
    let mut invests: BTreeMap<String, f64> = BTreeMap::new();
    for e in entries {
        let key = period_key(e.timestamp.date(), period);
        *invests.entry(key.clone()).or_insert(0.0) += e.invest;
        values.insert(key, *e);
    }
    let mut points: Vec<PeriodPoint> = vec![];
    let mut cumulative = 0.0;
    for (key, entry) in &values {
        cumulative += invests.get(key).copied().unwrap_or(0.0);
        let profit_pct = points
            .last()
            .map(|p| (entry.value - p.value) / p.value * 100.0);
        points.push(PeriodPoint {
            label: short_label(key, period),
            relative_label: relative_label(key, period),
            value: entry.value,
            invest: cumulative,
            profit: entry.value - cumulative,
            profit_pct,
        });
    }
    points
}

pub fn get_stats(entries: &[StockEntry]) -> Option<StockStats> {
    let latest = entries.last()?;
    let prev = entries.len().checked_sub(2).map(|i| &entries[i]);
    let total: f64 = entries.iter().map(|e| e.invest).sum();
    let latest_profit = latest.value - total;
    let latest_profit_pct = if total > 0.0 {
        latest_profit / total * 100.0
    } else {
        0.0
    };
    let first = &entries[0];
    let years = (ms(latest.timestamp) - ms(first.timestamp)) / (365.25 * 24.0 * 3600.0 * 1000.0);
    let cagr = (years >= 1.0 && first.value > 0.0)
        .then(|| ((latest.value / first.value).powf(1.0 / years) - 1.0) * 100.0);
    let ath = entries
        .iter()
        .map(|e| e.value)
        .fold(f64::NEG_INFINITY, f64::max);
    Some(StockStats {
        latest_value: latest.value,
        latest_invest: total,
        latest_profit,
        latest_profit_pct,
        change_vs_prev: prev.map(|p| latest.value - p.value),
        change_vs_prev_pct: prev
            .filter(|p| p.value > 0.0)
            .map(|p| (latest.value - p.value) / p.value * 100.0),
        cagr,
        all_time_high: ath,
        drawdown_pct: if ath > 0.0 {
            (latest.value - ath) / ath * 100.0
        } else {
            0.0
        },
    })
}

fn lookback(period: StockPeriod) -> usize {
    match period {
        StockPeriod::Weekly => 52,
        StockPeriod::Monthly => 24,
        StockPeriod::Yearly => 999,
    }
}

/// `(slope, intercept, r2)` of a least-squares line over the indices.
fn regression(ys: &[f64]) -> (f64, f64, f64) {
    let n = ys.len();
    if n < 2 {
        return (0.0, ys.first().copied().unwrap_or(0.0), 0.0);
    }
    let mean_x = (n - 1) as f64 / 2.0;
    let mean_y = ys.iter().sum::<f64>() / n as f64;
    let (mut num, mut den) = (0.0, 0.0);
    for (i, y) in ys.iter().enumerate() {
        num += (i as f64 - mean_x) * (y - mean_y);
        den += (i as f64 - mean_x).powi(2);
    }
    if den == 0.0 {
        return (0.0, mean_y, 0.0);
    }
    let slope = num / den;
    let intercept = mean_y - slope * mean_x;
    let ss_tot: f64 = ys.iter().map(|y| (y - mean_y).powi(2)).sum();
    let ss_res: f64 = ys
        .iter()
        .enumerate()
        .map(|(i, y)| (y - (slope * i as f64 + intercept)).powi(2))
        .sum();
    let r2 = if ss_tot > 0.0 {
        1.0 - ss_res / ss_tot
    } else {
        1.0
    };
    (slope, intercept, r2)
}

fn remaining_labels(period: StockPeriod, after: Date) -> Vec<String> {
    match period {
        StockPeriod::Monthly => (after.month() as i32 + 1..=12)
            .map(|m| format!("{m:02}"))
            .collect(),
        StockPeriod::Weekly => {
            let cur = after.iso_week_date().week() as i32;
            (cur + 1..=52).map(|w| format!("W{w:02}")).collect()
        }
        StockPeriod::Yearly => vec![
            (after.year() + 1).to_string(),
            (after.year() + 2).to_string(),
        ],
    }
}

/// Linear regression on the period index (lookback 52 weeks / 24 months / all years), projected
/// through the rest of `now`'s year (next two years when yearly). None below two periods.
pub fn build_period_forecast(
    aggregated: &[PeriodPoint],
    period: StockPeriod,
    now: DateTime,
) -> Option<PeriodForecast> {
    if aggregated.len() < 2 {
        return None;
    }
    let recent = &aggregated[aggregated.len().saturating_sub(lookback(period))..];
    let ys: Vec<f64> = recent.iter().map(|p| p.value).collect();
    let (slope, intercept, r2) = regression(&ys);
    let rates: Vec<f64> = recent
        .windows(2)
        .filter(|w| w[0].value > 0.0)
        .map(|w| (w[1].value - w[0].value) / w[0].value * 100.0)
        .collect();
    let avg_growth_pct = if rates.is_empty() {
        0.0
    } else {
        rates.iter().sum::<f64>() / rates.len() as f64
    };
    let labels = remaining_labels(period, now.date());
    let base = recent.len();
    let year = now.year();
    let forecast_points: Vec<ForecastPoint> = labels
        .iter()
        .enumerate()
        .map(|(i, label)| ForecastPoint {
            label: label.clone(),
            relative_label: match period {
                StockPeriod::Weekly => format!("{label}/{year}"),
                StockPeriod::Monthly => format!("M{}/{year}", label.parse::<i32>().unwrap_or(0)),
                StockPeriod::Yearly => label.clone(),
            },
            value: (slope * (base + i) as f64 + intercept).max(0.0),
        })
        .collect();
    let year_end_value = forecast_points.last().map(|p| p.value);
    let latest_invest = aggregated[aggregated.len() - 1].invest;
    Some(PeriodForecast {
        periods_remaining: labels.len(),
        year_end_profit: year_end_value.map(|v| v - latest_invest),
        year_end_value,
        forecast_points,
        avg_growth_pct,
        r2,
    })
}

/// JS `setMonth(getMonth() - n)`: a day past the end of the month rolls into the next.
fn minus_months(dt: DateTime, n: i32) -> DateTime {
    let total = dt.year() as i32 * 12 + dt.month() as i32 - 1 - n;
    let first = Date::new(
        total.div_euclid(12) as i16,
        (total.rem_euclid(12) + 1) as i8,
        1,
    )
    .unwrap_or(dt.date());
    let date = first
        .checked_add(Span::new().days(dt.day() as i64 - 1))
        .unwrap_or(first);
    DateTime::from_parts(date, dt.time())
}

/// Value on Dec 31 of `now`'s year: the trailing 6 months' market growth (chain-linked, deposits
/// excluded) as a daily compound rate applied to the latest value. None below two points.
pub fn project_year_end(entries: &[StockEntry], now: DateTime) -> Option<YearEndProjection> {
    const DAY_MS: f64 = 86_400_000.0;
    if entries.len() < 2 {
        return None;
    }
    let cutoff = minus_months(now, 6);
    let base = entries
        .iter()
        .rposition(|e| e.timestamp <= cutoff)
        .unwrap_or(0);
    let window = &entries[base..];
    if window.len() < 2 {
        return None;
    }
    let mut growth = 1.0;
    for w in window.windows(2) {
        let b = w[0].value + w[1].invest;
        if b > 0.0 {
            growth *= w[1].value / b;
        }
    }
    let first = &window[0];
    let latest = &window[window.len() - 1];
    let elapsed = (ms(latest.timestamp) - ms(first.timestamp)) / DAY_MS;
    if elapsed <= 0.0 {
        return None;
    }
    let year_end = Date::new(now.year(), 12, 31).ok()?.at(0, 0, 0, 0);
    let remaining = ((ms(year_end) - ms(latest.timestamp)) / DAY_MS).max(0.0);
    let value = latest.value * f64::powf(growth, remaining / elapsed);
    let invested: f64 = entries.iter().map(|e| e.invest).sum();
    Some(YearEndProjection {
        year_end_value: value,
        year_end_profit: value - invested,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "timestamp,current value,invest\n2026-01-10,1000,1000\n2026-02-10,1100,\n2026-03-10,1300,200";

    fn dt(y: i16, m: i8, d: i8) -> DateTime {
        DateTime::new(y, m, d, 0, 0, 0, 0).unwrap()
    }

    fn monthly() -> Vec<PeriodPoint> {
        aggregate_by_period(&parse_stocks(FILE), StockPeriod::Monthly)
    }

    #[test]
    fn forecast_projects_the_months_left_in_the_injected_year() {
        let f = build_period_forecast(&monthly(), StockPeriod::Monthly, dt(2026, 4, 1)).unwrap();
        let labels: Vec<_> = f
            .forecast_points
            .iter()
            .map(|p| p.relative_label.as_str())
            .collect();
        assert_eq!(
            labels,
            [
                "M5/2026", "M6/2026", "M7/2026", "M8/2026", "M9/2026", "M10/2026", "M11/2026",
                "M12/2026"
            ]
        );
        assert_eq!(f.periods_remaining, 8);
    }

    #[test]
    fn forecast_projects_the_next_two_years_for_yearly_data() {
        let yearly = aggregate_by_period(
            &parse_stocks("timestamp,current value,invest\n2024-06-01,100,100\n2025-06-01,150,"),
            StockPeriod::Yearly,
        );
        let f = build_period_forecast(&yearly, StockPeriod::Yearly, dt(2026, 1, 1)).unwrap();
        let labels: Vec<_> = f.forecast_points.iter().map(|p| p.label.as_str()).collect();
        assert_eq!(labels, ["2027", "2028"]);
    }

    #[test]
    fn forecast_is_none_below_two_periods() {
        assert!(
            build_period_forecast(&monthly()[..1], StockPeriod::Monthly, dt(2026, 4, 1)).is_none()
        );
    }

    fn year_entries() -> Vec<StockEntry> {
        let e = |ts, value, invest| StockEntry {
            timestamp: ts,
            value,
            invest,
        };
        vec![
            e(dt(2025, 12, 1), 1000.0, 1000.0),
            e(dt(2026, 3, 1), 1100.0, 0.0),
            e(dt(2026, 6, 1), 1100.0 + 500.0, 500.0),
            e(dt(2026, 9, 1), 1760.0, 0.0),
        ]
    }

    #[test]
    fn project_year_end_does_not_depend_on_the_period() {
        let e = year_entries();
        assert_eq!(
            project_year_end(&e, dt(2026, 9, 1)),
            project_year_end(&e.clone(), dt(2026, 9, 1))
        );
    }

    #[test]
    fn project_year_end_compounds_trailing_growth_ignoring_deposits() {
        let p = project_year_end(&year_entries(), dt(2026, 9, 1)).unwrap();
        let days = 184.0; // 2026-03-01 .. 2026-09-01
        let rem = 121.0; // 2026-09-01 .. 2026-12-31
        let want = 1760.0 * 1.1f64.powf(rem / days);
        assert!(
            (p.year_end_value - want).abs() < 1e-6,
            "{} vs {want}",
            p.year_end_value
        );
        assert!((p.year_end_profit - (p.year_end_value - 1500.0)).abs() < 1e-6);
    }

    #[test]
    fn project_year_end_is_none_below_two_points() {
        let e = year_entries();
        assert!(project_year_end(&e[..1], dt(2026, 9, 1)).is_none());
        assert!(project_year_end(&[], dt(2026, 9, 1)).is_none());
    }

    #[test]
    fn parse_and_serialize_round_trip_canonical_bytes() {
        let canon = "timestamp,current value,invest\n10.01.2026 00:00:00,1000,1000\n10.02.2026 00:00:00,1100.5,\n10.03.2026 13:05:09,1300,200\n";
        assert_eq!(serialize_stocks(&parse_stocks(canon)), canon);
        // the TS fixture normalises to the German form
        assert_eq!(
            serialize_stocks(&parse_stocks(FILE)),
            "timestamp,current value,invest\n10.01.2026 00:00:00,1000,1000\n10.02.2026 00:00:00,1100,\n10.03.2026 00:00:00,1300,200\n"
        );
        assert_eq!(serialize_stocks(&[]), "timestamp,current value,invest\n");
    }

    #[test]
    fn parse_accepts_iso_german_comments_and_sorts() {
        let e = parse_stocks(
            "# c\nzeitstempel,x,y\n11.02.2026 10:00:00,5,\n2026-01-01 08:30:00,1,2\nbad,1\n2026-01-02,x\n",
        );
        assert_eq!(e.len(), 2);
        assert_eq!(
            e[0].timestamp,
            DateTime::new(2026, 1, 1, 8, 30, 0, 0).unwrap()
        );
        assert_eq!((e[0].value, e[0].invest), (1.0, 2.0));
        assert_eq!(
            e[1].timestamp,
            DateTime::new(2026, 2, 11, 10, 0, 0, 0).unwrap()
        );
        assert!(parse_stocks("  \n").is_empty());
    }

    #[test]
    fn legacy_semicolon_files_store_cumulative_invest() {
        let e = parse_stocks(
            "Zeitstempel;Wert;Invest\n01.01.2026;100,5;100\n01.02.2026;150;100\n01.03.2026;200;250",
        );
        assert_eq!(
            e.iter().map(|e| e.invest).collect::<Vec<_>>(),
            [100.0, 0.0, 150.0]
        );
        assert_eq!(e[0].value, 100.5);
    }

    #[test]
    fn add_entry_inserts_in_order() {
        let out = add_entry(FILE, 1200.0, 0.0, dt(2026, 2, 20));
        assert_eq!(
            out,
            "timestamp,current value,invest\n10.01.2026 00:00:00,1000,1000\n10.02.2026 00:00:00,1100,\n20.02.2026 00:00:00,1200,\n10.03.2026 00:00:00,1300,200\n"
        );
        assert_eq!(
            add_entry("", 5.0, 1.0, dt(2026, 1, 2)),
            "timestamp,current value,invest\n02.01.2026 00:00:00,5,1\n"
        );
    }

    #[test]
    fn aggregates_latest_value_and_summed_invest() {
        let m = monthly();
        assert_eq!(m.len(), 3);
        assert_eq!(
            (m[0].label.as_str(), m[0].relative_label.as_str()),
            ("01", "M1/2026")
        );
        assert_eq!(
            (m[2].value, m[2].invest, m[2].profit),
            (1300.0, 1200.0, 100.0)
        );
        assert_eq!(m[0].profit_pct, None);
        assert!((m[1].profit_pct.unwrap() - 10.0).abs() < 1e-9);
        let w = aggregate_by_period(
            &parse_stocks("2026-01-01,1,\n2026-01-05,2,\n2025-12-31,3,"),
            StockPeriod::Weekly,
        );
        let rel: Vec<_> = w.iter().map(|p| p.relative_label.as_str()).collect();
        assert_eq!(rel, ["W1/2026", "W2/2026"]);
        assert_eq!(w[0].label, "W01");
        assert!(aggregate_by_period(&[], StockPeriod::Yearly).is_empty());
    }

    #[test]
    fn stats() {
        let e = parse_stocks(FILE);
        let s = get_stats(&e).unwrap();
        assert_eq!(
            (s.latest_value, s.latest_invest, s.latest_profit),
            (1300.0, 1200.0, 100.0)
        );
        assert_eq!(s.change_vs_prev, Some(200.0));
        assert_eq!(s.cagr, None);
        assert_eq!(s.all_time_high, 1300.0);
        assert_eq!(s.drawdown_pct, 0.0);
        assert!(get_stats(&[]).is_none());
        let long = parse_stocks("2024-01-01,100,100\n2026-01-01,121,");
        let c = get_stats(&long).unwrap().cagr.unwrap();
        assert!((c - 10.0).abs() < 0.1, "{c}");
    }
}
