//! Convert: metric <-> US customary units, feet and inches, and lengths <-> pixels at 80/150/300 dpi.
//!
//! Port of REF `palette/units.ts`; the table is the same, in the same order (results list the
//! counterparts in table order).

use super::{Cur, formatted, item, js_num, js_round};
use crate::proto::Item;

#[derive(PartialEq, Clone, Copy)]
enum Dim {
    L,
    Ma,
    V,
    A,
    S,
    T,
}

#[derive(PartialEq, Clone, Copy)]
enum Sys {
    M,
    U,
}

use Dim::{A, L, Ma, S, T, V};
use Sys::{M, U};

struct Unit {
    /// What the result shows.
    symbol: &'static str,
    dim: Dim,
    sys: Sys,
    /// How many of the dimension's base unit (m, g, ml, m2, m/s) one of it is.
    factor: f64,
    /// Counterpart symbols when no unit is named.
    to: &'static [&'static str],
    /// Written as, lowercase and without spaces.
    names: &'static [&'static str],
}

const fn u(
    symbol: &'static str,
    dim: Dim,
    sys: Sys,
    factor: f64,
    to: &'static [&'static str],
    names: &'static [&'static str],
) -> Unit {
    Unit {
        symbol,
        dim,
        sys,
        factor,
        to,
        names,
    }
}

// Temperatures are not a factor apart; `convert` handles them. Their factor is unused.
static UNITS: &[Unit] = &[
    u(
        "mm",
        L,
        M,
        0.001,
        &["in"],
        &[
            "mm",
            "millimeter",
            "millimeters",
            "millimetre",
            "millimetres",
        ],
    ),
    u(
        "cm",
        L,
        M,
        0.01,
        &["in"],
        &[
            "cm",
            "centimeter",
            "centimeters",
            "centimetre",
            "centimetres",
        ],
    ),
    u(
        "m",
        L,
        M,
        1.0,
        &["ft", "yd"],
        &["m", "meter", "meters", "metre", "metres"],
    ),
    u(
        "km",
        L,
        M,
        1000.0,
        &["mi"],
        &["km", "kilometer", "kilometers", "kilometre", "kilometres"],
    ),
    u(
        "in",
        L,
        U,
        0.0254,
        &["cm"],
        &["in", "inch", "inches", "\"", "″"],
    ),
    u(
        "ft",
        L,
        U,
        0.3048,
        &["m"],
        &["ft", "foot", "feet", "'", "′"],
    ),
    u("yd", L, U, 0.9144, &["m"], &["yd", "yard", "yards"]),
    u("mi", L, U, 1609.344, &["km"], &["mi", "mile", "miles"]),
    u(
        "mg",
        Ma,
        M,
        0.001,
        &["oz"],
        &["mg", "milligram", "milligrams"],
    ),
    u(
        "g",
        Ma,
        M,
        1.0,
        &["oz"],
        &["g", "gram", "grams", "gramme", "grammes"],
    ),
    u(
        "kg",
        Ma,
        M,
        1000.0,
        &["lb"],
        &["kg", "kilo", "kilos", "kilogram", "kilograms"],
    ),
    u(
        "oz",
        Ma,
        U,
        28.349523125,
        &["g"],
        &["oz", "ounce", "ounces"],
    ),
    u(
        "lb",
        Ma,
        U,
        453.59237,
        &["kg"],
        &["lb", "lbs", "pound", "pounds"],
    ),
    u(
        "ml",
        V,
        M,
        1.0,
        &["fl oz", "tsp"],
        &[
            "ml",
            "milliliter",
            "milliliters",
            "millilitre",
            "millilitres",
        ],
    ),
    u(
        "cl",
        V,
        M,
        10.0,
        &["fl oz"],
        &["cl", "centiliter", "centiliters"],
    ),
    u(
        "dl",
        V,
        M,
        100.0,
        &["cup", "fl oz"],
        &["dl", "deciliter", "deciliters"],
    ),
    u(
        "l",
        V,
        M,
        1000.0,
        &["qt", "gal"],
        &["l", "liter", "liters", "litre", "litres"],
    ),
    u(
        "tsp",
        V,
        U,
        4.92892159375,
        &["ml"],
        &["tsp", "teaspoon", "teaspoons"],
    ),
    u(
        "tbsp",
        V,
        U,
        14.78676478125,
        &["ml"],
        &["tbsp", "tablespoon", "tablespoons"],
    ),
    u(
        "fl oz",
        V,
        U,
        29.5735295625,
        &["ml"],
        &["floz", "fluidounce", "fluidounces"],
    ),
    u("cup", V, U, 236.5882365, &["ml"], &["cup", "cups"]),
    u(
        "pt",
        V,
        U,
        473.176473,
        &["ml", "l"],
        &["pt", "pint", "pints"],
    ),
    u("qt", V, U, 946.352946, &["l"], &["qt", "quart", "quarts"]),
    u(
        "gal",
        V,
        U,
        3785.411784,
        &["l"],
        &["gal", "gallon", "gallons"],
    ),
    u("cm²", A, M, 1e-4, &["in²"], &["cm²", "cm2", "sqcm"]),
    u("m²", A, M, 1.0, &["ft²"], &["m²", "m2", "sqm", "qm"]),
    u("ha", A, M, 1e4, &["acres"], &["ha", "hectare", "hectares"]),
    u("km²", A, M, 1e6, &["mi²"], &["km²", "km2", "sqkm"]),
    u("in²", A, U, 0.00064516, &["cm²"], &["in²", "in2", "sqin"]),
    u("ft²", A, U, 0.09290304, &["m²"], &["ft²", "ft2", "sqft"]),
    u("yd²", A, U, 0.83612736, &["m²"], &["yd²", "yd2", "sqyd"]),
    u(
        "acres",
        A,
        U,
        4046.8564224,
        &["m²", "ha"],
        &["acre", "acres", "ac"],
    ),
    u(
        "mi²",
        A,
        U,
        2589988.110336,
        &["km²"],
        &["mi²", "mi2", "sqmi"],
    ),
    u("m/s", S, M, 1.0, &["mph"], &["m/s", "mps"]),
    u(
        "km/h",
        S,
        M,
        1.0 / 3.6,
        &["mph"],
        &["km/h", "kmh", "kph", "kmph"],
    ),
    u("mph", S, U, 0.44704, &["km/h"], &["mph", "mi/h"]),
    u("°C", T, M, 1.0, &["°F"], &["°c", "c", "celsius", "degc"]),
    u("K", T, M, 1.0, &["°C", "°F"], &["kelvin", "°k"]),
    u("°F", T, U, 1.0, &["°C"], &["°f", "f", "fahrenheit", "degf"]),
];

/// The resolutions a length is turned into pixels at, and pixels back into a length.
pub const DPIS: [u32; 3] = [80, 150, 300];

const METERS_PER_INCH: f64 = 0.0254;

fn unit_named(text: &str) -> Option<&'static Unit> {
    let key: String = text
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '.')
        .collect();
    UNITS.iter().find(|u| u.names.contains(&key.as_str()))
}

#[cfg(test)]
fn unit_symbol(sym: &str) -> Option<&'static Unit> {
    UNITS.iter().find(|u| u.symbol == sym)
}

fn to_celsius(v: f64, u: &Unit) -> f64 {
    match u.symbol {
        "°F" => (v - 32.0) * 5.0 / 9.0,
        "K" => v - 273.15,
        _ => v,
    }
}

fn from_celsius(c: f64, u: &Unit) -> f64 {
    match u.symbol {
        "°F" => c * 9.0 / 5.0 + 32.0,
        "K" => c + 273.15,
        _ => c,
    }
}

fn convert(v: f64, from: &Unit, to: &Unit) -> f64 {
    if from.dim == Dim::T {
        from_celsius(to_celsius(v, from), to)
    } else {
        v * from.factor / to.factor
    }
}

/// `5 ft 10.9 in`, for a length shown as a height.
fn feet_and_inches(meters: f64) -> String {
    let inches = meters / METERS_PER_INCH;
    let mut feet = (inches / 12.0).floor();
    let mut rest = js_round((inches - feet * 12.0) * 10.0) / 10.0;
    if rest >= 12.0 {
        feet += 1.0;
        rest -= 12.0;
    }
    format!("{} ft {} in", js_num(feet), js_num(rest))
}

fn amount(text: &str) -> f64 {
    text.replace(',', ".").parse().unwrap_or(f64::NAN)
}

fn result(value: f64, unit: &Unit, asked: String) -> Item {
    item(
        &format!("unit:{}", unit.symbol),
        format!("{} {}", formatted(value), unit.symbol),
        asked,
    )
}

fn is_pixels(text: &str) -> bool {
    matches!(
        text.trim().to_lowercase().as_str(),
        "px" | "pixel" | "pixels"
    )
}

/// `5'11"`, `5 ft 11 in`: feet and inches as metric heights.
fn height(text: &str) -> Option<f64> {
    let mut c = Cur::new(text);
    let feet = c.digits();
    if feet.is_empty() {
        return None;
    }
    c.ws();
    if !(c.lit("feet") || c.lit("foot") || c.lit("ft") || c.eat('\'') || c.eat('′')) {
        return None;
    }
    c.ws();
    let mut inches = c.decimal_comma()?;
    c.ws();
    let tail = c.rest().to_lowercase();
    if !matches!(tail.as_str(), "" | "in" | "inch" | "inches" | "\"" | "″") {
        return None;
    }
    inches = inches.replace(',', ".");
    Some((amount(&feet) * 12.0 + amount(&inches)) * METERS_PER_INCH)
}

const KEYWORDS: [&str; 6] = ["to", "in", "as", "into", "=", "→"];

/// `<number> <unit> [to|in|as|into|=|→ <target>]`, REF `QUANTITY`.
fn quantity(text: &str) -> Option<(f64, String, Option<String>)> {
    if text.contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
        return None;
    }
    let mut c = Cur::new(text);
    let neg = c.eat('-');
    let n = c.decimal_comma()?;
    let value = amount(&n) * if neg { -1.0 } else { 1.0 };
    c.ws();
    let rest: Vec<char> = c.rest().chars().collect();
    if rest.is_empty() {
        return None;
    }
    for p in 1..rest.len() {
        if !rest[p].is_whitespace() {
            continue;
        }
        let mut q = p;
        while q < rest.len() && rest[q].is_whitespace() {
            q += 1;
        }
        let ts = q;
        while q < rest.len() && !rest[q].is_whitespace() {
            q += 1;
        }
        let tok: String = rest[ts..q].iter().collect::<String>().to_lowercase();
        if !KEYWORDS.contains(&tok.as_str()) || q >= rest.len() {
            continue;
        }
        while q < rest.len() && rest[q].is_whitespace() {
            q += 1;
        }
        if q < rest.len() {
            return Some((
                value,
                rest[..p].iter().collect(),
                Some(rest[q..].iter().collect()),
            ));
        }
    }
    Some((value, rest.iter().collect(), None))
}

/// `10 cm to px` in pixels at each of `DPIS`; `1000 px` in cm (or the length unit after
/// `to`/`in`) at each of them.
fn pixel_items(text: &str, value: f64, unit: &str, target: Option<&str>) -> Vec<Item> {
    let row = |dpi: u32, shown: String| {
        item(
            &format!("unit:px:{dpi}"),
            shown,
            format!("{text} at {dpi} dpi"),
        )
    };
    if is_pixels(unit) {
        let Some(to) = unit_named(target.unwrap_or("cm")).filter(|t| t.dim == Dim::L) else {
            return Vec::new();
        };
        return DPIS
            .iter()
            .map(|dpi| {
                let v = ((value / *dpi as f64) * METERS_PER_INCH) / to.factor;
                row(*dpi, format!("{} {}", formatted(v), to.symbol))
            })
            .collect();
    }
    let from = unit_named(unit);
    match (target, from) {
        (Some(t), Some(f)) if is_pixels(t) && f.dim == Dim::L => DPIS
            .iter()
            .map(|dpi| {
                let px = js_round(((value * f.factor) / METERS_PER_INCH) * *dpi as f64);
                row(*dpi, format!("{} px", js_num(px)))
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// `5 km` in miles and yards, `5 km in ft` in feet alone, `5'11"` in cm and m.
pub(super) fn unit_items(text: &str) -> Vec<Item> {
    if let Some(meters) = height(text) {
        return UNITS
            .iter()
            .filter(|u| u.symbol == "cm" || u.symbol == "m")
            .map(|u| result(meters / u.factor, u, format!("{text} in {}", u.symbol)))
            .collect();
    }
    let Some((value, unit, target)) = quantity(text) else {
        return Vec::new();
    };
    if is_pixels(&unit) || target.as_deref().is_some_and(is_pixels) {
        return pixel_items(text, value, &unit, target.as_deref());
    }
    let Some(from) = unit_named(&unit) else {
        return Vec::new();
    };
    if let Some(t) = target {
        return match unit_named(&t) {
            Some(to) if to.dim == from.dim && to.symbol != from.symbol => {
                vec![result(convert(value, from, to), to, text.to_string())]
            }
            _ => Vec::new(),
        };
    }
    let mut items: Vec<Item> = UNITS
        .iter()
        .filter(|u| from.to.contains(&u.symbol))
        .map(|to| {
            result(
                convert(value, from, to),
                to,
                format!("{text} in {}", to.symbol),
            )
        })
        .collect();
    // Between 1 and 10 feet a length is usually a height, told in feet and inches.
    let meters = value * from.factor;
    if from.dim == Dim::L && from.sys == Sys::M && (0.3048..3.048).contains(&meters) {
        let shown = feet_and_inches(meters);
        items.push(item(
            "unit:ft-in",
            shown,
            format!("{text} in feet and inches"),
        ));
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modes::convert::{conversion_items, tests::values};

    #[test]
    fn table_is_complete() {
        assert_eq!(UNITS.len(), 39);
        assert!(unit_symbol("°F").is_some());
        for u in UNITS {
            for t in u.to {
                assert!(unit_symbol(t).is_some(), "{} -> {t}", u.symbol);
            }
        }
    }

    #[test]
    fn metric_into_us() {
        assert_eq!(values("5 km", false), ["3.1069 mi"]);
        assert_eq!(values("1,5 kg", false), ["3.3069 lb"]);
        assert_eq!(values("1 l", false), ["1.0567 qt", "0.26417 gal"]);
        assert_eq!(values("100 m2", false), ["1076.4 ft²"]);
        assert_eq!(values("100 km/h", false), ["62.137 mph"]);
        assert_eq!(values("20 °C", false), ["68 °F"]);
    }

    #[test]
    fn us_into_metric() {
        assert_eq!(values("10 lb", false), ["4.5359 kg"]);
        assert_eq!(values("2 cups", false), ["473.18 ml"]);
        assert_eq!(values("1 acre", false), ["4046.9 m²", "0.40469 ha"]);
        assert_eq!(values("60 mph", false), ["96.561 km/h"]);
        assert_eq!(values("350F", false), ["176.67 °C"]);
        assert_eq!(values("5 in", false), ["12.7 cm"]);
    }

    #[test]
    fn heights() {
        assert_eq!(values("180 cm", false), ["70.866 in", "5 ft 10.9 in"]);
        assert_eq!(values("5'11\"", false), ["180.34 cm", "1.8034 m"]);
        assert_eq!(values("5 ft 11 in", false), ["180.34 cm", "1.8034 m"]);
    }

    #[test]
    fn named_target_same_kind_only() {
        assert_eq!(values("5 km in ft", false), ["16404 ft"]);
        assert_eq!(values("5 in in cm", false), ["12.7 cm"]);
        assert_eq!(values("3 m to cm", false), ["300 cm"]);
        assert!(values("10 kg to mi", false).is_empty());
        assert_eq!(values("2 fl oz in ml", false), ["59.147 ml"]);
        assert!(values("5 km to km", false).is_empty());
    }

    #[test]
    fn text_that_only_looks_like_a_quantity() {
        assert!(values("iphone 15", false).is_empty());
        assert!(values("5k", false).is_empty());
        assert!(values("5 in a row", false).is_empty());
    }

    #[test]
    fn copies_the_value_with_its_unit() {
        let items = conversion_items("5 km", false);
        assert_eq!(items[0].copy.as_deref(), Some("3.1069 mi"));
        assert_eq!(items[0].subtitle.as_deref(), Some("5 km in mi"));
        assert_eq!(items[0].section.as_deref(), Some("Units"));
    }

    #[test]
    fn length_into_pixels() {
        assert_eq!(
            values("10 cm to px", false),
            ["315 px", "591 px", "1181 px"]
        );
        assert_eq!(values("2 in in px", false), ["160 px", "300 px", "600 px"]);
        assert_eq!(
            conversion_items("10 cm to px", false)[2]
                .subtitle
                .as_deref(),
            Some("10 cm to px at 300 dpi")
        );
    }

    #[test]
    fn pixels_into_length() {
        assert_eq!(
            values("1000 px", false),
            ["31.75 cm", "16.933 cm", "8.4667 cm"]
        );
        assert_eq!(values("600 px to in", false), ["7.5 in", "4 in", "2 in"]);
    }

    #[test]
    fn pixels_only_for_lengths() {
        assert!(values("5 kg to px", false).is_empty());
        assert!(values("100 px to kg", false).is_empty());
        assert!(!values("10 cm", false).contains(&"315 px".to_string()));
    }
}
