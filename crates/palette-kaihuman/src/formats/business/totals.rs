//! Document totals (REF formats/business/totals.ts). Frozen: the rounding, grouping, rate text
//! and sort order must never change, because the repo check re-verifies every issued document
//! against `compute_totals` forever.
//!
//! Owner: T4.5 (docs/plans/palette-3-plan.md). Where TS throws (`RangeError`), these return
//! `Err(message)`.

use std::collections::BTreeMap;

use super::money::{Decimal, format_decimal, mul_minor, parse_decimal, percent_of_minor};
use super::records::{BreakdownRow, Line, Totals};

fn decimal(text: &str, what: &str) -> Result<Decimal, String> {
    parse_decimal(text).ok_or_else(|| format!("{what} \"{text}\" is not a decimal"))
}

/// A line's net amount in minor units, rounded on its own.
pub fn line_net(line: &Line) -> Result<i64, String> {
    mul_minor(decimal(&line.quantity, "quantity")?, line.unit_price)
}

/// Categories with no VAT whatever their rate says.
const NO_VAT: [&str; 5] = ["E", "AE", "K", "O", "Z"];

/// `"19.0"` -> `"19"`, `"7.50"` -> `"7.5"`: one text per value, so equal rates form one group.
fn canonical_rate(text: &str) -> Result<String, String> {
    let Decimal {
        mut units,
        mut scale,
    } = decimal(text, "vat_rate")?;
    while scale > 0 && units % 10 == 0 {
        units /= 10;
        scale -= 1;
    }
    Ok(format_decimal(Decimal { units, scale }))
}

fn add(a: i64, b: i64) -> Result<i64, String> {
    a.checked_add(b)
        .ok_or_else(|| "amount out of range".to_string())
}

/// Line nets are summed per (category, rate value) and the rate is applied to that sum, so the
/// VAT on an invoice never depends on how it was split into lines. The breakdown rate is written
/// canonically (no trailing zeros) and sorted by category, then rate as text.
pub fn compute_totals(
    lines: &[Line],
    exemption_reasons: &BTreeMap<String, String>,
) -> Result<Totals, String> {
    // (category, rate) -> taxable; `BTreeMap` orders by category, then rate text, as TS sorts.
    let mut groups: BTreeMap<(String, String), i64> = BTreeMap::new();
    for line in lines {
        let rate = canonical_rate(&line.vat_rate)?;
        let net = line_net(line)?;
        let slot = groups.entry((line.vat_category.clone(), rate)).or_insert(0);
        *slot = add(*slot, net)?;
    }
    let mut breakdown = Vec::new();
    for ((category, rate), taxable) in groups {
        let tax = if NO_VAT.contains(&category.as_str()) {
            0
        } else {
            percent_of_minor(taxable, decimal(&rate, "vat_rate")?)?
        };
        let exemption_reason = exemption_reasons.get(&category).cloned();
        breakdown.push(BreakdownRow {
            category,
            rate,
            taxable,
            tax,
            exemption_reason,
        });
    }
    let (mut net, mut vat) = (0i64, 0i64);
    for b in &breakdown {
        net = add(net, b.taxable)?;
        vat = add(vat, b.tax)?;
    }
    Ok(Totals {
        net,
        vat,
        gross: add(net, vat)?,
        breakdown,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(quantity: &str, unit_price: i64, vat_rate: &str) -> Line {
        Line {
            description: "x".into(),
            quantity: quantity.into(),
            unit: "C62".into(),
            unit_price,
            vat_category: "S".into(),
            vat_rate: vat_rate.into(),
        }
    }

    fn row(category: &str, rate: &str, taxable: i64, tax: i64) -> BreakdownRow {
        BreakdownRow {
            category: category.into(),
            rate: rate.into(),
            taxable,
            tax,
            exemption_reason: None,
        }
    }

    fn totals(lines: &[Line]) -> Totals {
        compute_totals(lines, &BTreeMap::new()).unwrap()
    }

    #[test]
    fn groups_rates_by_value_not_text_and_writes_the_rate_canonically() {
        let t = totals(&[
            s("1", 10000, "19"),
            s("1", 10000, "19.0"),
            s("1", 1000, "7.50"),
        ]);
        assert_eq!(
            t.breakdown,
            [row("S", "19", 20000, 3800), row("S", "7.5", 1000, 75)]
        );
    }

    #[test]
    fn sums_line_nets_per_category_and_rate_before_applying_the_percentage() {
        let dev = Line {
            description: "Dev".into(),
            unit: "HUR".into(),
            ..s("7.5", 9500, "19")
        };
        let t = totals(&[dev, s("1", 12000, "19"), s("1", 1000, "7")]);
        assert_eq!(
            t,
            Totals {
                net: 84250,
                vat: 15888,
                gross: 100138,
                breakdown: vec![row("S", "19", 83250, 15818), row("S", "7", 1000, 70)],
            }
        );
    }

    #[test]
    fn rounds_vat_once_per_group_not_per_line() {
        let lines = [s("1", 14, "19"), s("1", 14, "19"), s("1", 14, "19")];
        assert_eq!(totals(&lines).vat, 8); // 42 * 0.19 = 7.98; per line it would be 3 x 3 = 9
    }

    #[test]
    fn rounds_each_line_net_on_its_own() {
        assert_eq!(line_net(&s("0.5", 25, "19")), Ok(13));
        assert_eq!(totals(&[s("0.5", 25, "19"), s("0.5", 25, "19")]).net, 26);
    }

    #[test]
    fn forces_zero_vat_on_exempt_categories_and_attaches_the_reason() {
        let line = Line {
            vat_category: "AE".into(),
            ..s("1", 10000, "19")
        };
        let reasons = BTreeMap::from([("AE".to_string(), "Reverse charge".to_string())]);
        let t = compute_totals(&[line], &reasons).unwrap();
        assert_eq!(t.breakdown[0].category, "AE");
        assert_eq!(t.breakdown[0].tax, 0);
        assert_eq!(
            t.breakdown[0].exemption_reason.as_deref(),
            Some("Reverse charge")
        );
        assert_eq!((t.net, t.vat, t.gross), (10000, 0, 10000));
        for category in ["E", "K", "O", "Z"] {
            let line = Line {
                vat_category: category.into(),
                ..s("1", 10000, "19")
            };
            assert_eq!(totals(&[line]).vat, 0, "{category}");
        }
    }

    #[test]
    fn sorts_the_breakdown_by_category_then_rate_text() {
        let e = Line {
            vat_category: "E".into(),
            ..s("1", 100, "0")
        };
        let t = totals(&[s("1", 100, "7"), e, s("1", 100, "19")]);
        let got: Vec<_> = t
            .breakdown
            .iter()
            .map(|b| format!("{}{}", b.category, b.rate))
            .collect();
        assert_eq!(got, ["E0", "S19", "S7"]);
    }

    #[test]
    fn has_an_empty_breakdown_for_no_lines() {
        assert_eq!(
            totals(&[]),
            Totals {
                net: 0,
                vat: 0,
                gross: 0,
                breakdown: vec![]
            }
        );
    }

    #[test]
    fn errors_instead_of_throwing() {
        assert!(compute_totals(&[s("x", 1, "19")], &BTreeMap::new()).is_err());
        assert!(compute_totals(&[s("99999999999999999999", 100, "19")], &BTreeMap::new()).is_err());
    }
}
