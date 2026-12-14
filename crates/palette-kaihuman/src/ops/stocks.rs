//! Use cases `stocks`: show, stats, add and forecast on `*.stocks.csv`.

use jiff::civil::DateTime;
use serde_json::{Value, json};

use super::{Ctx, Outcome};
use crate::error::KhError;
use crate::formats::stocks::{
    StockEntry, StockPeriod, add_entry, aggregate_by_period, build_period_forecast, get_stats,
    parse_stocks, project_year_end,
};

pub const SUFFIX: &str = ".stocks.csv";

pub struct AddInput {
    pub path: String,
    pub value: f64,
    /// Amount invested at this entry (0 = none).
    pub invest: f64,
    /// Default: now.
    pub at: Option<DateTime>,
}

fn read_entries(cx: &Ctx, path: &str) -> Result<Vec<StockEntry>, KhError> {
    match cx.store.read(path)? {
        Some(f) => Ok(parse_stocks(f.text()?)),
        None => Err(KhError::NotFound(format!("{path}: no such file"))),
    }
}

fn period_name(p: StockPeriod) -> &'static str {
    match p {
        StockPeriod::Weekly => "weekly",
        StockPeriod::Monthly => "monthly",
        StockPeriod::Yearly => "yearly",
    }
}

/// One object per period: latest value, cumulative invest, profit, % vs the previous period.
pub fn show(cx: &Ctx, path: &str, period: StockPeriod) -> Result<Vec<Value>, KhError> {
    let points = aggregate_by_period(&read_entries(cx, path)?, period);
    Ok(points
        .into_iter()
        .map(|p| {
            json!({
                "kind": "stock_point", "path": path, "id": p.relative_label,
                "period": period_name(period), "label": p.label, "value": p.value,
                "invest": p.invest, "profit": p.profit, "profit_pct": p.profit_pct,
            })
        })
        .collect())
}

/// Totals, change, CAGR and drawdown over every entry (`null` stats for an empty file).
pub fn stats(cx: &Ctx, path: &str) -> Result<Value, KhError> {
    let s = get_stats(&read_entries(cx, path)?);
    let mut v = serde_json::to_value(s).unwrap_or(Value::Null);
    if let Some(o) = v.as_object_mut() {
        o.insert("kind".into(), "stock_stats".into());
        o.insert("path".into(), path.into());
        o.insert("id".into(), path.into());
    } else {
        v = json!({"kind": "stock_stats", "path": path, "id": path});
    }
    Ok(v)
}

/// Adds an entry (creating the file when it is missing).
pub fn add(cx: &Ctx, input: &AddInput) -> Result<Outcome, KhError> {
    if !input.value.is_finite() {
        return Err(KhError::Invalid("value must be a number".into()));
    }
    if !input.invest.is_finite() || input.invest < 0.0 {
        return Err(KhError::Invalid("invest must be a number >= 0".into()));
    }
    let at = input.at.unwrap_or_else(|| cx.now.datetime());
    let at = at
        .round(jiff::civil::DateTimeRound::new().smallest(jiff::Unit::Second))
        .unwrap_or(at);
    let path = &input.path;
    let c = cx.store.edit(
        path,
        &cx.message(format!("kh: stocks add {path}")),
        &|old| {
            let text = match old {
                Some(b) => std::str::from_utf8(b)
                    .map_err(|_| KhError::Invalid("file is not UTF-8 text".into()))?,
                None => "",
            };
            Ok(add_entry(text, input.value, input.invest, at).into_bytes())
        },
    )?;
    Ok(Outcome::new("stocks.add")
        .committed(&c)
        .path(path.clone())
        .with("value", input.value)
        .with("invest", input.invest)
        .with("at", at.to_string()))
}

/// Forecast to the end of the year (or two years when yearly): linear fit on the period series,
/// plus the period-independent year-end projection.
pub fn forecast(cx: &Ctx, path: &str, period: StockPeriod) -> Result<Value, KhError> {
    let entries = read_entries(cx, path)?;
    let now = cx.now.datetime();
    let points = aggregate_by_period(&entries, period);
    let f = build_period_forecast(&points, period, now);
    let p = project_year_end(&entries, now);
    Ok(json!({
        "kind": "stock_forecast", "path": path, "id": path, "period": period_name(period),
        "forecast": f, "projection": p,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::mem::MemStore;

    const FILE: &str = "timestamp,current value,invest\n10.01.2026 00:00:00,1000,1000\n10.02.2026 00:00:00,1100,\n10.03.2026 00:00:00,1300,200\n";

    fn cx(s: &MemStore) -> Ctx<'_> {
        Ctx::new(s, "2026-04-01T12:30:45[UTC]".parse().unwrap())
    }

    #[test]
    fn add_appends_at_now_and_commits() {
        let s = MemStore::with(&[("a.stocks.csv", FILE)]);
        let o = add(
            &cx(&s),
            &AddInput {
                path: "a.stocks.csv".into(),
                value: 1400.0,
                invest: 0.0,
                at: None,
            },
        )
        .unwrap();
        assert_eq!(o.action, "stocks.add");
        assert_eq!(
            s.text("a.stocks.csv").unwrap(),
            format!("{FILE}01.04.2026 12:30:45,1400,\n")
        );
        assert_eq!(s.commits()[0].0, "kh: stocks add a.stocks.csv");
    }

    #[test]
    fn add_creates_a_missing_file_and_rejects_bad_numbers() {
        let s = MemStore::new();
        let input = |value, invest| AddInput {
            path: "n.stocks.csv".into(),
            value,
            invest,
            at: None,
        };
        add(&cx(&s), &input(5.0, 5.0)).unwrap();
        assert_eq!(
            s.text("n.stocks.csv").unwrap(),
            "timestamp,current value,invest\n01.04.2026 12:30:45,5,5\n"
        );
        assert!(matches!(
            add(&cx(&s), &input(f64::NAN, 0.0)),
            Err(KhError::Invalid(_))
        ));
        assert!(matches!(
            add(&cx(&s), &input(1.0, -1.0)),
            Err(KhError::Invalid(_))
        ));
    }

    #[test]
    fn show_stats_forecast() {
        let s = MemStore::with(&[("a.stocks.csv", FILE)]);
        let rows = show(&cx(&s), "a.stocks.csv", StockPeriod::Monthly).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[2]["id"], "M3/2026");
        assert_eq!(rows[2]["profit"], 100.0);
        assert_eq!(
            stats(&cx(&s), "a.stocks.csv").unwrap()["latest_value"],
            1300.0
        );
        let f = forecast(&cx(&s), "a.stocks.csv", StockPeriod::Monthly).unwrap();
        assert_eq!(f["forecast"]["periods_remaining"], 8);
        assert!(matches!(
            show(&cx(&s), "x.stocks.csv", StockPeriod::Monthly),
            Err(KhError::NotFound(_))
        ));
    }
}
