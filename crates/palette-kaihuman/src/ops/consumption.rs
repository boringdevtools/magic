//! Use cases `consumption`: show, add readings, add and remove columns of `*.consumption.csv`.
//!
//! Like the UI, every write parses the file (which fills gaps by interpolation) and writes the
//! whole table back.

use std::collections::HashMap;

use jiff::civil::Date;
use serde_json::{Value, json};

use super::{Ctx, Outcome};
use crate::error::KhError;
use crate::formats::consumption::{
    ColumnSpec, ConsumptionData, add_column, add_consumption_entry, get_monthly_stats,
    get_yearly_stats, parse_consumption, remove_column, serialize_consumption,
};

pub const SUFFIX: &str = ".consumption.csv";

pub struct AddInput {
    pub path: String,
    /// `YYYY-MM-DD`; default today.
    pub date: Option<String>,
    /// `(column key, reading)`; columns not named stay empty.
    pub readings: Vec<(String, f64)>,
}

pub struct ColumnAddInput {
    pub path: String,
    pub spec: ColumnSpec,
}

fn parse_old(path: &str, old: Option<&[u8]>) -> Result<ConsumptionData, KhError> {
    let Some(b) = old else {
        return Err(KhError::NotFound(format!("{path}: no such file")));
    };
    let text =
        std::str::from_utf8(b).map_err(|_| KhError::Invalid("file is not UTF-8 text".into()))?;
    Ok(parse_consumption(text).0)
}

fn map(m: &std::collections::BTreeMap<String, f64>) -> Value {
    serde_json::to_value(m).unwrap_or(Value::Null)
}

/// One object per year (with `year`: per month of it): totals and average per day per column.
pub fn show(cx: &Ctx, path: &str, year: Option<i32>) -> Result<Vec<Value>, KhError> {
    let Some(f) = cx.store.read(path)? else {
        return Err(KhError::NotFound(format!("{path}: no such file")));
    };
    let data = parse_consumption(f.text()?).0;
    Ok(match year {
        None => get_yearly_stats(&data)
            .into_iter()
            .map(|s| {
                json!({
                    "kind": "consumption_year", "path": path, "id": s.year.to_string(),
                    "year": s.year, "days": s.days_count,
                    "total": map(&s.total_by_key), "avg_per_day": map(&s.avg_per_day_by_key),
                })
            })
            .collect(),
        Some(y) => get_monthly_stats(&data)
            .into_iter()
            .filter(|s| s.year == y)
            .map(|s| {
                json!({
                    "kind": "consumption_month", "path": path,
                    "id": format!("{}-{:02}", s.year, s.month),
                    "year": s.year, "month": s.month, "days": s.days_count,
                    "total": map(&s.total_by_key), "avg_per_day": map(&s.avg_per_day_by_key),
                })
            })
            .collect(),
    })
}

/// Records the readings of one day.
pub fn add(cx: &Ctx, input: &AddInput) -> Result<Outcome, KhError> {
    let date = match &input.date {
        Some(d) => d
            .parse::<Date>()
            .map_err(|_| KhError::Invalid(format!("{d}: not a YYYY-MM-DD date")))?,
        None => cx.today(),
    };
    let iso = date.to_string();
    if input.readings.is_empty() {
        return Err(KhError::Usage("no readings: pass column=value".into()));
    }
    if input.readings.iter().any(|(_, v)| !v.is_finite()) {
        return Err(KhError::Invalid("readings must be numbers".into()));
    }
    let path = &input.path;
    let c = cx.store.edit(
        path,
        &cx.message(format!("kh: consumption add {path}")),
        &|old| {
            let data = parse_old(path, old)?;
            let mut readings: HashMap<String, f64> = data
                .columns
                .iter()
                .map(|c| (c.key.clone(), f64::NAN))
                .collect();
            for (k, v) in &input.readings {
                if !readings.contains_key(k) {
                    return Err(KhError::Invalid(format!("{k}: no such column")));
                }
                readings.insert(k.clone(), *v);
            }
            if data.entries.iter().any(|e| e.date == iso) {
                return Err(KhError::Invalid(format!("entry for {iso} already exists")));
            }
            Ok(serialize_consumption(&add_consumption_entry(&data, &iso, &readings)).into_bytes())
        },
    )?;
    Ok(Outcome::new("consumption.add")
        .committed(&c)
        .path(path.clone())
        .id(iso))
}

fn bad_name(s: &str) -> bool {
    s.contains([',', '"', '[', ']', ';', '\n', '\r'])
}

/// Adds a column (empty for every existing day).
pub fn col_add(cx: &Ctx, input: &ColumnAddInput) -> Result<Outcome, KhError> {
    let spec = &input.spec;
    let key = spec.key.trim().to_string();
    if key.is_empty() {
        return Err(KhError::Usage("column key is required".into()));
    }
    if [&key, &spec.title, &spec.unit]
        .into_iter()
        .any(|s| bad_name(s))
    {
        return Err(KhError::Invalid(
            "column key, title and unit must not contain , \" [ ] ;".into(),
        ));
    }
    if !spec.yearly_target.is_finite() || spec.yearly_target < 0.0 {
        return Err(KhError::Invalid("target must be a number >= 0".into()));
    }
    let spec = ColumnSpec {
        key: key.clone(),
        title: if spec.title.trim().is_empty() {
            key.clone()
        } else {
            spec.title.trim().to_string()
        },
        unit: spec.unit.trim().to_string(),
        ..spec.clone()
    };
    let path = &input.path;
    let c = cx.store.edit(
        path,
        &cx.message(format!("kh: consumption col add {path} {key}")),
        &|old| {
            let data = parse_old(path, old)?;
            if data.columns.iter().any(|c| c.key == key) {
                return Err(KhError::Invalid(format!("{key}: column already exists")));
            }
            Ok(serialize_consumption(&add_column(&data, &spec)).into_bytes())
        },
    )?;
    Ok(Outcome::new("consumption.col.add")
        .committed(&c)
        .path(path.clone())
        .id(key))
}

/// Removes a column and its readings.
pub fn col_rm(cx: &Ctx, path: &str, key: &str) -> Result<Outcome, KhError> {
    let c = cx.store.edit(
        path,
        &cx.message(format!("kh: consumption col rm {path} {key}")),
        &|old| {
            let data = parse_old(path, old)?;
            if !data.columns.iter().any(|c| c.key == key) {
                return Err(KhError::NotFound(format!("{key}: no such column")));
            }
            Ok(serialize_consumption(&remove_column(&data, key)).into_bytes())
        },
    )?;
    Ok(Outcome::new("consumption.col.rm")
        .committed(&c)
        .path(path)
        .id(key))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::mem::MemStore;

    const FILE: &str = "created,Gas[unit:m3]\n2025-01-01,100\n2025-01-02,110";

    fn cx(s: &MemStore) -> Ctx<'_> {
        Ctx::new(s, "2025-01-03T08:00:00[UTC]".parse().unwrap())
    }

    fn input(date: Option<&str>, r: &[(&str, f64)]) -> AddInput {
        AddInput {
            path: "g.consumption.csv".into(),
            date: date.map(String::from),
            readings: r.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
        }
    }

    #[test]
    fn add_defaults_to_today_and_refuses_duplicates() {
        let s = MemStore::with(&[("g.consumption.csv", FILE)]);
        let o = add(&cx(&s), &input(None, &[("Gas", 125.5)])).unwrap();
        assert_eq!(
            (o.action.as_str(), o.id.as_deref()),
            ("consumption.add", Some("2025-01-03"))
        );
        assert_eq!(
            s.text("g.consumption.csv").unwrap(),
            format!("{FILE}\n2025-01-03,125.500")
        );
        assert!(matches!(
            add(&cx(&s), &input(Some("2025-01-03"), &[("Gas", 1.0)])),
            Err(KhError::Invalid(_))
        ));
        assert!(matches!(
            add(&cx(&s), &input(None, &[("Nope", 1.0)])),
            Err(KhError::Invalid(_))
        ));
        assert!(matches!(
            add(&cx(&s), &input(Some("x"), &[("Gas", 1.0)])),
            Err(KhError::Invalid(_))
        ));
        assert!(matches!(
            add(&cx(&s), &input(None, &[])),
            Err(KhError::Usage(_))
        ));
    }

    #[test]
    fn columns_add_and_rm() {
        let s = MemStore::with(&[("g.consumption.csv", FILE)]);
        let spec = ColumnSpec {
            key: "Strom".into(),
            unit: "kWh".into(),
            yearly_target: 3500.0,
            ..Default::default()
        };
        col_add(
            &cx(&s),
            &ColumnAddInput {
                path: "g.consumption.csv".into(),
                spec: spec.clone(),
            },
        )
        .unwrap();
        assert_eq!(
            s.text("g.consumption.csv").unwrap(),
            "created,Gas[unit:m3],Strom[unit:kWh;yearlyTarget:3500]\n2025-01-01,100,\n2025-01-02,110,"
        );
        assert!(matches!(
            col_add(
                &cx(&s),
                &ColumnAddInput {
                    path: "g.consumption.csv".into(),
                    spec
                }
            ),
            Err(KhError::Invalid(_))
        ));
        col_rm(&cx(&s), "g.consumption.csv", "Gas").unwrap();
        assert_eq!(
            s.text("g.consumption.csv").unwrap(),
            "created,Strom[unit:kWh;yearlyTarget:3500]\n2025-01-01,\n2025-01-02,"
        );
        assert!(matches!(
            col_rm(&cx(&s), "g.consumption.csv", "Gas"),
            Err(KhError::NotFound(_))
        ));
    }

    #[test]
    fn show_years_and_months() {
        let s = MemStore::with(&[("g.consumption.csv", FILE)]);
        let y = show(&cx(&s), "g.consumption.csv", None).unwrap();
        assert_eq!(
            (y[0]["id"].as_str(), y[0]["total"]["Gas"].as_f64()),
            (Some("2025"), Some(10.0))
        );
        let m = show(&cx(&s), "g.consumption.csv", Some(2025)).unwrap();
        assert_eq!(m[0]["id"], "2025-01");
        assert!(
            show(&cx(&s), "g.consumption.csv", Some(2030))
                .unwrap()
                .is_empty()
        );
        assert!(matches!(
            show(&cx(&s), "none.consumption.csv", None),
            Err(KhError::NotFound(_))
        ));
    }
}
