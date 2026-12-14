//! Percentages: `20% of 50` = 10, `50 + 10%` = 55, `50 - 10%` = 45 (plan palette-7 F4). The
//! subtitle shows the steps.

use palette_core::proto::Item;

use super::{item, js_num, math::evaluate, to_precision};

fn num(s: &str) -> Option<f64> {
    let s = s.trim();
    // Plain numbers or small expressions: `2*10`.
    s.parse::<f64>().ok().or_else(|| evaluate(s))
}

fn fmt(v: f64) -> String {
    js_num(to_precision(v, 12))
}

/// `(value, steps)` when `text` is a percentage question.
pub fn percent(text: &str) -> Option<(f64, String)> {
    let t = text.trim().to_lowercase();
    if let Some((p, base)) = t.split_once("% of ") {
        let (p, base) = (num(p)?, num(base)?);
        let v = p / 100.0 * base;
        return Some((v, format!("{} / 100 × {} = {}", fmt(p), fmt(base), fmt(v))));
    }
    let body = t.strip_suffix('%')?;
    for (op, sign) in [(" + ", 1.0), (" - ", -1.0)] {
        if let Some((a, p)) = body.rsplit_once(op) {
            let (a, p) = (num(a)?, num(p)?);
            let v = a * (1.0 + sign * p / 100.0);
            let s = if sign > 0.0 { '+' } else { '-' };
            return Some((
                v,
                format!("{} {s} {}% of {} = {}", fmt(a), fmt(p), fmt(a), fmt(v)),
            ));
        }
    }
    None
}

pub fn percent_items(text: &str) -> Vec<Item> {
    match percent(text) {
        Some((v, steps)) => vec![item("percent", fmt(v), steps)],
        None => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_table() {
        let t = [
            ("20% of 50", "10"),
            ("15 % of 80", "12"),
            ("12.5% of 8", "1"),
            ("50 + 10%", "55"),
            ("50 - 10%", "45"),
            ("200 + 15%", "230"),
            ("(2*10)% of 5", "1"),
        ];
        for (q, want) in t {
            let r = percent_items(q);
            assert_eq!(r.first().map(|i| i.title.as_str()), Some(want), "{q}");
        }
        assert!(percent_items("20%").is_empty());
        assert!(percent_items("abc% of 5").is_empty());
        assert!(percent_items("50 + 10").is_empty());
        assert_eq!(
            percent_items("20% of 50")[0].subtitle.as_deref(),
            Some("20 / 100 × 50 = 10")
        );
    }
}
