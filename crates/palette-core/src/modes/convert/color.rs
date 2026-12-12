//! Convert: colors (hex, rgb, hsl) into the other two forms.

use super::{Cur, item, js_round};
use crate::proto::Item;

type Rgb = [u8; 3];

#[derive(PartialEq, Clone, Copy)]
enum Form {
    Hex,
    Rgb,
    Hsl,
}

fn hsl_to_rgb(h: f64, s: f64, l: f64) -> Rgb {
    let hue = (((h % 360.0) + 360.0) % 360.0) / 360.0;
    let sat = s.min(100.0) / 100.0;
    let light = l.min(100.0) / 100.0;
    let q = if light < 0.5 {
        light * (1.0 + sat)
    } else {
        light + sat - light * sat
    };
    let p = 2.0 * light - q;
    let channel = |t: f64| {
        let x = if t < 0.0 {
            t + 1.0
        } else if t > 1.0 {
            t - 1.0
        } else {
            t
        };
        if x < 1.0 / 6.0 {
            p + (q - p) * 6.0 * x
        } else if x < 0.5 {
            q
        } else if x < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - x) * 6.0
        } else {
            p
        }
    };
    let c = |t: f64| js_round(channel(t) * 255.0).clamp(0.0, 255.0) as u8;
    [c(hue + 1.0 / 3.0), c(hue), c(hue - 1.0 / 3.0)]
}

fn rgb_to_hsl([r, g, b]: Rgb) -> (i64, i64, i64) {
    let (rn, gn, bn) = (r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0);
    let max = rn.max(gn).max(bn);
    let min = rn.min(gn).min(bn);
    let l = (max + min) / 2.0;
    if max == min {
        return (0, 0, js_round(l * 100.0) as i64);
    }
    let d = max - min;
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let h = if max == rn {
        (gn - bn) / d + if gn < bn { 6.0 } else { 0.0 }
    } else if max == gn {
        (bn - rn) / d + 2.0
    } else {
        (rn - gn) / d + 4.0
    };
    (
        js_round(h * 60.0) as i64,
        js_round(s * 100.0) as i64,
        js_round(l * 100.0) as i64,
    )
}

fn parse_hex(text: &str) -> Option<Rgb> {
    let h = text.strip_prefix('#')?;
    if !(h.len() == 3 || h.len() == 6) || !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let full: String = if h.len() == 3 {
        h.chars().flat_map(|c| [c, c]).collect()
    } else {
        h.to_string()
    };
    let at = |i: usize| u8::from_str_radix(&full[i..i + 2], 16).ok();
    Some([at(0)?, at(2)?, at(4)?])
}

/// `rgb(…)` / `rgba(…)` with exactly three 0-255 channels.
fn parse_rgb(text: &str) -> Option<Rgb> {
    let mut c = Cur::new(text);
    if !(c.lit("rgba(") || c.lit("rgb(")) {
        return None;
    }
    c.ws();
    let mut out = [0u8; 3];
    for (n, slot) in out.iter_mut().enumerate() {
        let d = c.digits();
        if d.is_empty() || d.len() > 3 {
            return None;
        }
        let v: u32 = d.parse().ok()?;
        if v > 255 {
            return None;
        }
        *slot = v as u8;
        if n < 2 && !c.sep() {
            return None;
        }
    }
    c.ws();
    (c.eat(')') && c.end()).then_some(out)
}

fn parse_hsl(text: &str) -> Option<Rgb> {
    let mut c = Cur::new(text);
    if !(c.lit("hsla(") || c.lit("hsl(")) {
        return None;
    }
    c.ws();
    let neg = c.eat('-');
    let h: f64 = c.decimal()?.parse().ok()?;
    let h = if neg { -h } else { h };
    c.lit("deg");
    if !c.sep() {
        return None;
    }
    let s: f64 = c.decimal()?.parse().ok()?;
    if !c.eat('%') || !c.sep() {
        return None;
    }
    let l: f64 = c.decimal()?.parse().ok()?;
    if !c.eat('%') {
        return None;
    }
    c.ws();
    (c.eat(')') && c.end()).then(|| hsl_to_rgb(h, s, l))
}

fn parse_color(text: &str) -> Option<(Rgb, Form)> {
    if let Some(rgb) = parse_hex(text) {
        return Some((rgb, Form::Hex));
    }
    if let Some(rgb) = parse_rgb(text) {
        return Some((rgb, Form::Rgb));
    }
    parse_hsl(text).map(|rgb| (rgb, Form::Hsl))
}

pub(super) fn color_items(text: &str) -> Vec<Item> {
    let Some((rgb, form)) = parse_color(text) else {
        return Vec::new();
    };
    let (h, s, l) = rgb_to_hsl(rgb);
    let forms = [
        (
            Form::Hex,
            "hex",
            format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2]),
        ),
        (
            Form::Rgb,
            "rgb",
            format!("rgb({}, {}, {})", rgb[0], rgb[1], rgb[2]),
        ),
        (Form::Hsl, "hsl", format!("hsl({h}, {s}%, {l}%)")),
    ];
    forms
        .into_iter()
        .filter(|(f, _, _)| *f != form)
        .map(|(_, name, value)| {
            item(
                &format!("color:{name}"),
                value,
                format!("{} of {text}", name.to_uppercase()),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::modes::convert::tests::values;

    #[test]
    fn hex_into_rgb_and_hsl() {
        for q in ["#ff8800", "#f80"] {
            assert_eq!(values(q, false), ["rgb(255, 136, 0)", "hsl(32, 100%, 50%)"]);
        }
    }

    #[test]
    fn rgb_and_hsl_into_the_other_two() {
        assert_eq!(
            values("rgb(255, 136, 0)", false),
            ["#ff8800", "hsl(32, 100%, 50%)"]
        );
        assert_eq!(
            values("hsl(120, 100%, 25%)", false),
            ["#008000", "rgb(0, 128, 0)"]
        );
        assert_eq!(
            values("hsl(0 0% 100%)", false),
            ["#ffffff", "rgb(255, 255, 255)"]
        );
        assert_eq!(values("RGBA(1 2 3)", false)[0], "#010203");
        assert_eq!(values("hsl(-120deg, 100%, 25%)", false)[0], "#000080");
    }

    #[test]
    fn not_a_color() {
        assert!(values("#ff88", false).is_empty());
        assert!(values("rgb(300, 0, 0)", false).is_empty());
        assert!(values("rgb(1,2)", false).is_empty());
        assert!(values("rgb(1,2,3", false).is_empty());
        assert!(values("rgb(1,2,3,4)", false).is_empty());
    }

    #[test]
    fn copies_what_it_shows() {
        for i in crate::modes::convert::conversion_items("#ff8800", true) {
            assert_eq!(i.copy.as_deref(), Some(i.title.as_str()));
        }
    }
}
