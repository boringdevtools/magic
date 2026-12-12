//! Convert: number bases (`0x1f`, `0b101`, `0o17`, plain integers in `>k`) and arithmetic.

use super::{item, js_num, time::is_iso_date, to_precision};
use crate::proto::Item;

/// Big unsigned integer, little-endian base 2^32 limbs.
fn parse_radix(digits: &str, radix: u32) -> Option<Vec<u32>> {
    let mut limbs: Vec<u32> = vec![0];
    for ch in digits.chars() {
        let d = ch.to_digit(radix)?;
        let mut carry = d as u64;
        for l in limbs.iter_mut() {
            let v = *l as u64 * radix as u64 + carry;
            *l = v as u32;
            carry = v >> 32;
        }
        if carry > 0 {
            limbs.push(carry as u32);
        }
    }
    Some(limbs)
}

fn to_radix(mut limbs: Vec<u32>, radix: u32) -> String {
    let mut out = Vec::new();
    while limbs.iter().any(|l| *l != 0) {
        let mut rem = 0u64;
        for l in limbs.iter_mut().rev() {
            let cur = (rem << 32) | *l as u64;
            *l = (cur / radix as u64) as u32;
            rem = cur % radix as u64;
        }
        out.push(char::from_digit(rem as u32, radix).unwrap_or('0'));
    }
    if out.is_empty() {
        out.push('0');
    }
    out.iter().rev().collect()
}

const BASES: [(&str, u32, &str); 4] = [
    ("Decimal", 10, ""),
    ("Hex", 16, "0x"),
    ("Binary", 2, "0b"),
    ("Octal", 8, "0o"),
];

/// Longest digit string read (REF reads any length; a bound keeps a query fast).
const MAX_DIGITS: usize = 1000;

/// `0x1f`, `0b101`, `0o17` in the other bases; a plain integer only when `decimal`.
pub(super) fn number_items(text: &str, decimal: bool) -> Vec<Item> {
    let lower = text.to_lowercase();
    let c: Vec<char> = lower.chars().collect();
    let prefixed = c.len() > 2
        && c[0] == '0'
        && matches!(c[1], 'x' | 'b' | 'o')
        && c[2..].iter().all(|ch| ch.is_ascii_hexdigit());
    let plain = decimal && !c.is_empty() && c.iter().all(char::is_ascii_digit);
    if !prefixed && !plain || c.len() > MAX_DIGITS {
        return Vec::new();
    }
    let (radix, digits, from) = if prefixed {
        let r = match c[1] {
            'x' => 16,
            'b' => 2,
            _ => 8,
        };
        (r, c[2..].iter().collect::<String>(), format!("0{}", c[1]))
    } else {
        (10, lower.clone(), String::new())
    };
    let Some(value) = parse_radix(&digits, radix) else {
        return Vec::new();
    };
    BASES
        .iter()
        .filter(|(_, _, mark)| *mark != from)
        .map(|(name, r, mark)| {
            item(
                &format!("number:{r}"),
                format!("{mark}{}", to_radix(value.clone(), *r)),
                (*name).to_string(),
            )
        })
        .collect()
}

fn tokens(expression: &str) -> Vec<String> {
    let c: Vec<char> = expression
        .replace('×', "*")
        .replace('÷', "/")
        .chars()
        .collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        if c[i].is_whitespace() {
            i += 1;
            continue;
        }
        let s = i;
        let digit_at = |k: usize| c.get(k).is_some_and(char::is_ascii_digit);
        if c[i].is_ascii_digit() {
            while digit_at(i) {
                i += 1;
            }
            if c.get(i) == Some(&'.') && digit_at(i + 1) {
                i += 1;
                while digit_at(i) {
                    i += 1;
                }
            }
        } else if c[i] == '.' && digit_at(i + 1) {
            i += 1;
            while digit_at(i) {
                i += 1;
            }
        } else {
            i += 1;
        }
        out.push(c[s..i].iter().collect());
    }
    out
}

struct Parser {
    t: Vec<String>,
    at: usize,
    depth: u32,
}

type Res = Result<f64, ()>;

impl Parser {
    fn peek(&self) -> Option<&str> {
        self.t.get(self.at).map(String::as_str)
    }

    fn next(&mut self) -> Option<String> {
        let t = self.t.get(self.at).cloned();
        self.at += 1;
        t
    }

    // expr = term (± term)*, term = unary (*|/|% unary)*, unary = -unary | power,
    // power = primary (^ unary)?: -2^2 is -4 and 2^3^2 is 2^9.
    fn expr(&mut self) -> Res {
        let mut v = self.term()?;
        while matches!(self.peek(), Some("+" | "-")) {
            let plus = self.next().as_deref() == Some("+");
            let r = self.term()?;
            v = if plus { v + r } else { v - r };
        }
        Ok(v)
    }

    fn term(&mut self) -> Res {
        let mut v = self.unary()?;
        while matches!(self.peek(), Some("*" | "/" | "%")) {
            let op = self.next().unwrap_or_default();
            let r = self.unary()?;
            v = match op.as_str() {
                "*" => v * r,
                "/" => v / r,
                _ => v % r,
            };
        }
        Ok(v)
    }

    fn unary(&mut self) -> Res {
        self.depth += 1;
        if self.depth > 200 {
            return Err(());
        }
        let r = match self.peek() {
            Some("-") => {
                self.at += 1;
                self.unary().map(|v| -v)
            }
            Some("+") => {
                self.at += 1;
                self.unary()
            }
            _ => self.power(),
        };
        self.depth -= 1;
        r
    }

    fn power(&mut self) -> Res {
        let base = self.primary()?;
        if self.peek() != Some("^") {
            return Ok(base);
        }
        self.at += 1;
        Ok(base.powf(self.unary()?))
    }

    fn primary(&mut self) -> Res {
        let tok = self.next().ok_or(())?;
        if tok == "(" {
            self.depth += 1;
            if self.depth > 200 {
                return Err(());
            }
            let v = self.expr()?;
            self.depth -= 1;
            return if self.next().as_deref() == Some(")") {
                Ok(v)
            } else {
                Err(())
            };
        }
        if !tok.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
            return Err(());
        }
        Ok(tok.parse::<f64>().unwrap_or(f64::NAN))
    }
}

/// `+ - * / % ^` and parentheses over decimal numbers; None for anything else.
pub fn evaluate(expression: &str) -> Option<f64> {
    let t = tokens(expression);
    if t.is_empty() {
        return None;
    }
    let len = t.len();
    let mut p = Parser { t, at: 0, depth: 0 };
    let v = p.expr().ok()?;
    (p.at == len && v.is_finite()).then_some(v)
}

const OPS: &str = "-+*/%^×÷";

/// `^[\d\s.+\-*/%^()×÷]+$`
fn arithmetic_chars(t: &str) -> bool {
    !t.is_empty()
        && t.chars().all(|c| {
            c.is_ascii_digit() || c.is_whitespace() || ".()".contains(c) || OPS.contains(c)
        })
}

/// `[\d.)]\s*[-+*/%^×÷]\s*[-+(.\d]` anywhere: an operator between two operands.
fn has_operation(t: &str) -> bool {
    let c: Vec<char> = t.chars().collect();
    (0..c.len()).any(|i| {
        if !(c[i].is_ascii_digit() || c[i] == '.' || c[i] == ')') {
            return false;
        }
        let mut j = i + 1;
        while c.get(j).is_some_and(|x| x.is_whitespace()) {
            j += 1;
        }
        if !c.get(j).is_some_and(|x| OPS.contains(*x)) {
            return false;
        }
        j += 1;
        while c.get(j).is_some_and(|x| x.is_whitespace()) {
            j += 1;
        }
        c.get(j)
            .is_some_and(|x| x.is_ascii_digit() || "-+(.".contains(*x))
    })
}

pub(super) fn math_items(text: &str) -> Vec<Item> {
    if !arithmetic_chars(text) || !has_operation(text) || is_iso_date(text) {
        return Vec::new();
    }
    let Some(v) = evaluate(text) else {
        return Vec::new();
    };
    // 12 significant digits hide float noise: 0.1+0.2 is 0.3.
    vec![item(
        "math",
        js_num(to_precision(v, 12)),
        format!("= {text}"),
    )]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modes::convert::tests::{groups, values};

    #[test]
    fn prefixed_numbers_into_the_other_bases() {
        assert_eq!(values("0x1f", false), ["31", "0b11111", "0o37"]);
        assert_eq!(values("0b101", false), ["5", "0x5", "0o5"]);
        assert_eq!(values("0o17", false), ["15", "0xf", "0b1111"]);
    }

    #[test]
    fn plain_integer_only_when_asked_for_everything() {
        assert!(values("42", false).is_empty());
        assert_eq!(values("42", true), ["0x2a", "0b101010", "0o52"]);
        assert_eq!(values("042", true)[0], "0x2a");
        assert!(values("0b12", false).is_empty());
    }

    #[test]
    fn large_numbers_stay_exact() {
        assert_eq!(
            values("0xffffffffffffffffff", false)[0],
            "4722366482869645213695"
        );
        assert_eq!(values("0XFF", false)[0], "255");
    }

    #[test]
    fn evaluate_precedence_parentheses_powers() {
        let t = [
            ("2 + 3 * 4", 14.0),
            ("(2 + 3) * 4", 20.0),
            ("-2^2", -4.0),
            ("2^3^2", 512.0),
            ("7 % 3", 1.0),
            ("10 ÷ 4 × 2", 5.0),
        ];
        for (e, v) in t {
            assert_eq!(evaluate(e), Some(v), "{e}");
        }
    }

    #[test]
    fn evaluate_refuses_non_arithmetic() {
        for e in ["2 +", "(1 + 2", "1 / 0", "alert(1)", "", "1 2", "."] {
            assert_eq!(evaluate(e), None, "{e}");
        }
        assert_eq!(evaluate(&"(".repeat(5000)), None);
    }

    #[test]
    fn math_without_float_noise() {
        assert_eq!(values("12*7", false), ["84"]);
        assert_eq!(values("0.1 + 0.2", false), ["0.3"]);
    }

    #[test]
    fn needs_an_operation() {
        assert!(values("-5", false).is_empty());
        assert!(values("(3)", false).is_empty());
        assert_eq!(groups("2026-09-24", false), ["Time"]);
    }
}
