//! Business money: exact decimals and integer minor units (REF formats/business/money.ts).
//! `format_minor` is ported (kh D1).
//!
//! Owner: T4.5 (docs/plans/palette-3-plan.md). Deviation: TS uses unbounded `bigint`; here
//! `i128`, so a decimal with more than ~38 digits is "not a decimal" and an overflow is an error.

/// `units / 10^scale`: `7.5` is `{ units: 75, scale: 1 }`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Decimal {
    pub units: i128,
    pub scale: u32,
}

/// Plain decimals only: `-?\d+(\.\d+)?`, no exponent, comma or `+`.
pub fn parse_decimal(text: &str) -> Option<Decimal> {
    let body = text.strip_prefix('-').unwrap_or(text);
    let (int, frac) = match body.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (body, None),
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(int) || frac.is_some_and(|f| !digits(f)) {
        return None;
    }
    let frac = frac.unwrap_or("");
    let units: i128 = format!("{int}{frac}").parse().ok()?;
    let units = if text.starts_with('-') { -units } else { units };
    Some(Decimal {
        units,
        scale: frac.len() as u32,
    })
}

/// Keeps the scale, so `7.50` reads back as `7.50`.
pub fn format_decimal(d: Decimal) -> String {
    let negative = d.units < 0;
    let digits = d.units.unsigned_abs().to_string();
    let digits = format!("{digits:0>width$}", width = d.scale as usize + 1);
    let cut = digits.len() - d.scale as usize;
    let body = if d.scale == 0 {
        digits
    } else {
        format!("{}.{}", &digits[..cut], &digits[cut..])
    };
    if negative { format!("-{body}") } else { body }
}

/// Minor units as a decimal with two places (`12500` -> `125.00`); `_currency` is not read yet
/// (REF `formatMinor`, added by kh D1 for the payment action message).
pub fn format_minor(minor: i64, _currency: &str) -> String {
    format_decimal(Decimal {
        units: i128::from(minor),
        scale: 2,
    })
}

/// `numerator / denominator` rounded half up, away from zero.
fn div_round(numerator: i128, denominator: i128) -> Option<i128> {
    let abs = numerator.checked_abs()?;
    let rounded = abs
        .checked_mul(2)?
        .checked_add(denominator)?
        .checked_div(denominator.checked_mul(2)?)?;
    Some(if numerator < 0 { -rounded } else { rounded })
}

const MAX_SAFE: i128 = 9_007_199_254_740_991;

fn to_safe(value: Option<i128>) -> Result<i64, String> {
    match value {
        Some(v) if (-MAX_SAFE..=MAX_SAFE).contains(&v) => Ok(v as i64),
        Some(v) => Err(format!("{v} is not a safe integer amount")),
        None => Err("amount out of range".to_string()),
    }
}

fn pow10(exponent: u32) -> Option<i128> {
    10i128.checked_pow(exponent)
}

/// Quantity times a price in minor units, e.g. 7.5 hours at 95.00.
pub fn mul_minor(qty: Decimal, minor: i64) -> Result<i64, String> {
    to_safe((|| {
        div_round(qty.units.checked_mul(minor as i128)?, pow10(qty.scale)?)
    })())
}

/// A percentage of an amount, e.g. 19 % VAT on a net sum.
pub fn percent_of_minor(minor: i64, rate: Decimal) -> Result<i64, String> {
    to_safe((|| {
        div_round(
            (minor as i128).checked_mul(rate.units)?,
            pow10(rate.scale)?.checked_mul(100)?,
        )
    })())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_minor_has_two_places() {
        assert_eq!(format_minor(12500, "EUR"), "125.00");
        assert_eq!(format_minor(5, "EUR"), "0.05");
        assert_eq!(format_minor(-12505, "EUR"), "-125.05");
    }

    fn dec(text: &str) -> Decimal {
        parse_decimal(text).unwrap_or_else(|| panic!("not a decimal: {text}"))
    }

    #[test]
    fn parse_decimal_keeps_digits_and_scale() {
        assert_eq!(
            parse_decimal("7.5"),
            Some(Decimal {
                units: 75,
                scale: 1
            })
        );
        assert_eq!(
            parse_decimal("19"),
            Some(Decimal {
                units: 19,
                scale: 0
            })
        );
        assert_eq!(
            parse_decimal("-0.5"),
            Some(Decimal {
                units: -5,
                scale: 1
            })
        );
    }

    #[test]
    fn parse_decimal_rejects_non_plain() {
        for bad in ["1e3", "1,5", "", ".5", "5.", "+5", "-", "1.2.3", "１"] {
            assert_eq!(parse_decimal(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn format_decimal_keeps_trailing_zeros() {
        for (text, want) in [
            ("7.50", "7.50"),
            ("19", "19"),
            ("0.05", "0.05"),
            ("-0.5", "-0.5"),
        ] {
            assert_eq!(format_decimal(dec(text)), want);
        }
    }

    #[test]
    fn mul_minor_multiplies() {
        assert_eq!(mul_minor(dec("7.5"), 9500), Ok(71250));
        assert_eq!(mul_minor(dec("0.333"), 10000), Ok(3330));
    }

    #[test]
    fn mul_minor_rounds_half_up_away_from_zero() {
        assert_eq!(mul_minor(dec("0.5"), 1), Ok(1));
        assert_eq!(mul_minor(dec("-0.5"), 1), Ok(-1));
        assert_eq!(mul_minor(dec("0.4"), 1), Ok(0));
    }

    #[test]
    fn mul_minor_errors_when_not_a_safe_integer() {
        assert!(mul_minor(dec("1000000000000"), 1_000_000_000).is_err());
    }

    #[test]
    fn percent_of_minor_rounds_half_up() {
        assert_eq!(percent_of_minor(83250, dec("19")), Ok(15818));
        assert_eq!(percent_of_minor(1000, dec("7")), Ok(70));
        assert_eq!(percent_of_minor(-83250, dec("19")), Ok(-15818));
    }
}
