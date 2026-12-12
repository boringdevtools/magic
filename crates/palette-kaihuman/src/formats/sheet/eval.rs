//! Expression evaluator (port of `sheet/eval.ts`).

use super::addr::{CellAddr, RangeRef};
use super::functions::{EvalCtx, FnArg, lookup};
use super::parse::{BinaryOp, Expr, UnaryOp, range_of};
use super::types::{CellValue, SheetErrorCode};
use super::values::{bool as vbool, compare_values, err, num, str as vstr, to_number, to_text};
use std::cmp::Ordering;

pub type ReadCell<'a> = &'a dyn Fn(CellAddr) -> CellValue;
pub type ReadRange<'a> = &'a dyn Fn(RangeRef) -> Vec<Vec<CellValue>>;

/// Empty takes the type of the other side (Sheets: blank = 0 = "" = FALSE).
fn loose_compare(a: &CellValue, b: &CellValue) -> Ordering {
    let blank_like = |other: &CellValue| match other {
        CellValue::Number(_) => num(0.0),
        CellValue::String(_) => vstr(""),
        _ => vbool(false),
    };
    match (a, b) {
        (CellValue::Empty, o) if !matches!(o, CellValue::Empty) => {
            compare_values(&blank_like(o), b)
        }
        (o, CellValue::Empty) if !matches!(o, CellValue::Empty) => {
            compare_values(a, &blank_like(o))
        }
        _ => compare_values(a, b),
    }
}

/// JS `a ** b` (differs from `powf` for NaN and `+-1 ** inf`).
fn js_pow(a: f64, b: f64) -> f64 {
    if b.is_nan() || (a.abs() == 1.0 && b.is_infinite()) {
        f64::NAN
    } else {
        a.powf(b)
    }
}

fn arith(op: BinaryOp, l: &CellValue, r: &CellValue) -> CellValue {
    if matches!(l, CellValue::Error(_)) {
        return l.clone();
    }
    if matches!(r, CellValue::Error(_)) {
        return r.clone();
    }
    let a = match to_number(l) {
        Ok(n) => n,
        Err(c) => return err(c),
    };
    let b = match to_number(r) {
        Ok(n) => n,
        Err(c) => return err(c),
    };
    match op {
        BinaryOp::Add => num(a + b),
        BinaryOp::Sub => num(a - b),
        BinaryOp::Mul => num(a * b),
        BinaryOp::Div => {
            if b == 0.0 {
                err(SheetErrorCode::DivZero)
            } else {
                num(a / b)
            }
        }
        _ => {
            let p = js_pow(a, b);
            if p.is_finite() {
                num(p)
            } else {
                err(if p.is_nan() {
                    SheetErrorCode::Value
                } else {
                    SheetErrorCode::DivZero
                })
            }
        }
    }
}

pub fn evaluate(
    e: &Expr,
    read: ReadCell<'_>,
    read_range: ReadRange<'_>,
    ctx: &dyn EvalCtx,
) -> CellValue {
    let ev = |x: &Expr| evaluate(x, read, read_range, ctx);
    match e {
        Expr::Num(n) => num(*n),
        Expr::Str(s) => vstr(s),
        Expr::Bool(b) => vbool(*b),
        Expr::Error(c) => err(*c),
        Expr::Ref(r) => read(r.addr),
        Expr::Range { .. } => err(SheetErrorCode::Value),
        Expr::Percent(arg) => {
            let v = ev(arg);
            if matches!(v, CellValue::Error(_)) {
                return v;
            }
            match to_number(&v) {
                Ok(n) => num(n / 100.0),
                Err(c) => err(c),
            }
        }
        Expr::Unary { op, arg } => {
            let v = ev(arg);
            if matches!(v, CellValue::Error(_)) {
                return v;
            }
            match to_number(&v) {
                Ok(n) => num(if *op == UnaryOp::Neg { -n } else { n }),
                Err(c) => err(c),
            }
        }
        Expr::Binary { op, left, right } => {
            let l = ev(left);
            let r = ev(right);
            match op {
                BinaryOp::Concat => {
                    if matches!(l, CellValue::Error(_)) {
                        l
                    } else if matches!(r, CellValue::Error(_)) {
                        r
                    } else {
                        vstr(&(to_text(&l) + &to_text(&r)))
                    }
                }
                BinaryOp::Eq
                | BinaryOp::Ne
                | BinaryOp::Lt
                | BinaryOp::Le
                | BinaryOp::Gt
                | BinaryOp::Ge => {
                    if matches!(l, CellValue::Error(_)) {
                        return l;
                    }
                    if matches!(r, CellValue::Error(_)) {
                        return r;
                    }
                    let c = loose_compare(&l, &r);
                    vbool(match op {
                        BinaryOp::Eq => c == Ordering::Equal,
                        BinaryOp::Ne => c != Ordering::Equal,
                        BinaryOp::Lt => c == Ordering::Less,
                        BinaryOp::Le => c != Ordering::Greater,
                        BinaryOp::Gt => c == Ordering::Greater,
                        _ => c != Ordering::Less,
                    })
                }
                _ => arith(*op, &l, &r),
            }
        }
        Expr::Call { name, args } => {
            let Some(f) = lookup(name) else {
                return err(SheetErrorCode::Name);
            };
            let args: Vec<FnArg> = args
                .iter()
                .map(|a| match a {
                    Expr::Range {
                        from,
                        to,
                        whole_col,
                    } => FnArg::Range(read_range(range_of(from, to, *whole_col))),
                    Expr::Ref(r) => FnArg::Range(vec![vec![read(r.addr)]]),
                    _ => FnArg::Value(ev(a)),
                })
                .collect();
            f(&args, ctx)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::sheet::parse::parse_formula;
    use crate::formats::sheet::values::EMPTY;

    fn read(a: CellAddr) -> CellValue {
        match (a.row, a.col) {
            (0, 0) => num(2.0),
            (1, 0) => num(3.0),
            (0, 1) => vstr("x"),
            _ => EMPTY,
        }
    }

    fn run(src: &str) -> CellValue {
        let read_range = |r: RangeRef| {
            (r.from.row..=r.to.row.min(5))
                .map(|y| {
                    (r.from.col..=r.to.col)
                        .map(|x| read(CellAddr { row: y, col: x }))
                        .collect()
                })
                .collect()
        };
        evaluate(&parse_formula(src), &read, &read_range, &(|| 1.0))
    }

    #[test]
    fn arithmetic_and_precedence() {
        assert_eq!(run("1+2*3"), num(7.0));
        assert_eq!(run("-2^2"), num(4.0));
        assert_eq!(run("2^3^2"), num(512.0));
        assert_eq!(run("50%"), num(0.5));
        assert_eq!(run("A1+A2"), num(5.0));
    }

    #[test]
    fn errors() {
        assert_eq!(run("1/0"), err(SheetErrorCode::DivZero));
        assert_eq!(run("B1+1"), err(SheetErrorCode::Value));
        assert_eq!(run("FOO(1)"), err(SheetErrorCode::Name));
        assert_eq!(run("SUM(A1:"), err(SheetErrorCode::Value));
        assert_eq!(run("1+1/0"), err(SheetErrorCode::DivZero));
        assert_eq!(run("10^1000"), err(SheetErrorCode::DivZero));
        assert_eq!(run("(-8)^0.5"), err(SheetErrorCode::Value));
    }

    #[test]
    fn functions_over_ranges_and_refs() {
        assert_eq!(run("SUM(A1:A2, 10)"), num(15.0));
        assert_eq!(run("SUM(A:A)"), num(5.0));
        assert_eq!(run("IF(A1>1,\"big\",\"small\")"), vstr("big"));
        assert_eq!(run("IFERROR(1/0,\"n/a\")"), vstr("n/a"));
        assert_eq!(run("COUNTA(B1)"), num(1.0));
    }

    #[test]
    fn text_and_comparisons() {
        assert_eq!(run("\"a\"&\"b\"&1"), vstr("ab1"));
        assert_eq!(run("C1=0"), vbool(true));
        assert_eq!(run("\"A\"=\"a\""), vbool(true));
        assert_eq!(run("5<\"a\""), vbool(true));
        assert_eq!(run("C1=\"\""), vbool(true));
        assert_eq!(run("C1<>FALSE"), vbool(false));
    }
}
