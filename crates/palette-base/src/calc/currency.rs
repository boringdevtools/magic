//! Currency (plan palette-7 F4): ECB reference rates from Frankfurter, fetched on demand and
//! cached (`$XDG_CACHE_HOME/magic/palette/rates.json`, with the rate date). Offline = the cache,
//! with a stale note. `MAGIC_PALETTE_RATES_URL` points tests at a fake server.

use std::collections::BTreeMap;
use std::path::Path;

use palette_core::proto::Item;
use serde_json::Value;

use super::{formatted, item};

/// Codes Frankfurter publishes (plus the EUR base): the only words read as currencies.
pub const CODES: &[&str] = &[
    "AUD", "BGN", "BRL", "CAD", "CHF", "CNY", "CZK", "DKK", "EUR", "GBP", "HKD", "HUF", "IDR",
    "ILS", "INR", "ISK", "JPY", "KRW", "MXN", "MYR", "NOK", "NZD", "PHP", "PLN", "RON", "SEK",
    "SGD", "THB", "TRY", "USD", "ZAR",
];

/// Rates are fresh for 12 hours; shown as stale after 2 days.
pub const REFRESH_SECS: i64 = 12 * 3600;
const STALE_SECS: i64 = 2 * 86_400;

#[derive(Debug, Clone, PartialEq)]
pub struct Rates {
    pub date: String,
    pub fetched: i64,
    /// Per 1 EUR.
    pub rates: BTreeMap<String, f64>,
}

/// Frankfurter `{"base":"EUR","date":"2026-01-15","rates":{"USD":1.08}}`.
pub fn parse_rates(json: &str, fetched: i64) -> Option<Rates> {
    let v: Value = serde_json::from_str(json).ok()?;
    if v["base"].as_str()? != "EUR" {
        return None;
    }
    let mut rates: BTreeMap<String, f64> = v["rates"]
        .as_object()?
        .iter()
        .filter_map(|(k, r)| Some((k.clone(), r.as_f64().filter(|x| *x > 0.0)?)))
        .collect();
    if rates.is_empty() {
        return None;
    }
    rates.insert("EUR".into(), 1.0);
    Some(Rates {
        date: v["date"].as_str()?.to_string(),
        fetched,
        rates,
    })
}

pub fn load(path: &Path) -> Option<Rates> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    let mut r = parse_rates(&v["raw"].to_string(), v["fetched"].as_i64()?)?;
    r.fetched = v["fetched"].as_i64()?;
    Some(r)
}

pub fn save(path: &Path, r: &Rates) {
    let raw = serde_json::json!({"base": "EUR", "date": r.date, "rates": r.rates});
    let body = serde_json::json!({"fetched": r.fetched, "raw": raw}).to_string();
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, body).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

pub fn fetch(now: i64) -> Option<Rates> {
    let url = std::env::var("MAGIC_PALETTE_RATES_URL")
        .unwrap_or_else(|_| "https://api.frankfurter.dev/v1/latest?base=EUR".into());
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(5)))
        .build()
        .into();
    let body = agent
        .get(&url)
        .call()
        .ok()?
        .body_mut()
        .read_to_string()
        .ok()?;
    parse_rates(&body, now)
}

/// `(amount, FROM, TO)` for `100 usd to eur`, `usd in eur`, `5.5 gbp -> chf`.
pub fn parse_query(text: &str) -> Option<(f64, String, String)> {
    let t = text.trim().to_uppercase().replace("->", " TO ");
    let mut w = t.split_whitespace().collect::<Vec<_>>();
    if w.len() == 4 && (w[2] == "TO" || w[2] == "IN") {
        // `100 USD TO EUR`
    } else if w.len() == 3 && (w[1] == "TO" || w[1] == "IN") {
        w.insert(0, "1");
    } else {
        return None;
    }
    let amount: f64 = w[0].replace(',', ".").parse().ok()?;
    let (from, to) = (w[1], w[3]);
    (CODES.contains(&from) && CODES.contains(&to) && amount.is_finite())
        .then(|| (amount, from.to_string(), to.to_string()))
}

pub fn convert(r: &Rates, amount: f64, from: &str, to: &str) -> Option<f64> {
    Some(amount / r.rates.get(from)? * r.rates.get(to)?)
}

/// Does a query need rates newer than the cache has?
pub fn needs_fetch(cache: Option<&Rates>, now: i64) -> bool {
    cache.is_none_or(|r| now - r.fetched > REFRESH_SECS)
}

/// The result row, or the "no rates yet" note row when there is no cache at all.
pub fn rows(q: &(f64, String, String), rates: Option<&Rates>, now: i64) -> Vec<Item> {
    let (amount, from, to) = q;
    match rates.and_then(|r| Some((r, convert(r, *amount, from, to)?))) {
        Some((r, v)) => {
            let stale = if now - r.fetched > STALE_SECS {
                " · stale, offline?"
            } else {
                ""
            };
            vec![item(
                "currency",
                format!("{} {to}", formatted((v * 100.0).round() / 100.0)),
                format!(
                    "{} {from} · ECB rates {}{stale}",
                    formatted(*amount),
                    r.date
                ),
            )]
        }
        None => vec![item(
            "currency-wait",
            "…".into(),
            format!("{from} → {to}: no exchange rates yet"),
        )],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const JSON: &str = r#"{"amount":1.0,"base":"EUR","date":"2026-01-15","rates":{"USD":1.25,"JPY":160.0,"GBP":0.8}}"#;

    #[test]
    fn currency_uses_cache_offline() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("m/rates.json");
        save(&p, &parse_rates(JSON, 1_000).unwrap());
        let r = load(&p).unwrap();
        assert_eq!(r.date, "2026-01-15");
        let q = parse_query("100 usd to eur").unwrap();
        let rows = rows(&q, Some(&r), 2_000);
        assert_eq!(rows[0].title, "80 EUR");
        assert!(
            rows[0]
                .subtitle
                .as_deref()
                .unwrap()
                .contains("ECB rates 2026-01-15")
        );
        assert!(!rows[0].subtitle.as_deref().unwrap().contains("stale"));
        let old = rows_at(&q, &r, 1_000 + 3 * 86_400);
        assert!(old.contains("stale"), "{old}");
        let jpy = parse_query("1 gbp in jpy").unwrap();
        assert_eq!(super::rows(&jpy, Some(&r), 2_000)[0].title, "200 JPY");
        assert!(!needs_fetch(Some(&r), 2_000));
        assert!(needs_fetch(Some(&r), 1_000 + REFRESH_SECS + 1) && needs_fetch(None, 0));
        let none = super::rows(&q, None, 0);
        assert!(
            none[0]
                .subtitle
                .as_deref()
                .unwrap()
                .contains("no exchange rates")
        );
    }

    fn rows_at(q: &(f64, String, String), r: &Rates, now: i64) -> String {
        super::rows(q, Some(r), now)[0].subtitle.clone().unwrap()
    }

    #[test]
    fn currency_bad_json() {
        for bad in [
            "",
            "{",
            r#"{"base":"USD","date":"x","rates":{"EUR":1}}"#,
            r#"{"base":"EUR","date":"x","rates":{}}"#,
            r#"{"base":"EUR","rates":{"USD":1}}"#,
            "[]",
        ] {
            assert!(parse_rates(bad, 0).is_none(), "{bad}");
        }
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("rates.json");
        std::fs::write(&p, "garbage").unwrap();
        assert!(load(&p).is_none());
    }

    #[test]
    fn query_forms() {
        assert_eq!(
            parse_query("5 usd to gbp"),
            Some((5.0, "USD".into(), "GBP".into()))
        );
        assert_eq!(
            parse_query("usd to gbp"),
            Some((1.0, "USD".into(), "GBP".into()))
        );
        assert_eq!(parse_query("2.5 eur -> jpy").unwrap().0, 2.5);
        assert!(parse_query("5 km to mi").is_none() && parse_query("5 usd to xxx").is_none());
    }
}
