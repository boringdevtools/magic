//! Reference rewriting for fill/paste and row/column insert/delete (port of `sheet/shift.ts`).

use super::addr::{MAX_COLS, MAX_ROWS, col_to_letters, letters_to_col};
use super::parse::{Token, TokenKind, split_cell, tokenize};

/// A parsed reference endpoint; `row` is `None` for the column-only ends of `B:B`.
#[derive(Debug, Clone, Copy)]
struct Part {
    abs_col: bool,
    col: i64,
    abs_row: bool,
    row: Option<i64>,
}

struct Unit {
    start: usize,
    end: usize,
    from: Part,
    to: Option<Part>,
}

fn cell_part(t: &str) -> Option<Part> {
    let (abs_col, letters, abs_row, digits) = split_cell(t)?;
    Some(Part {
        abs_col,
        col: letters_to_col(letters) as i64,
        abs_row,
        row: Some(digits.parse::<i64>().ok()? - 1),
    })
}

fn col_part(t: &str) -> Option<Part> {
    let (abs_col, letters) = match t.strip_prefix('$') {
        Some(rest) => (true, rest),
        None => (false, t),
    };
    if !(1..=3).contains(&letters.len()) || !letters.bytes().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    Some(Part {
        abs_col,
        col: letters_to_col(letters) as i64,
        abs_row: false,
        row: None,
    })
}

fn part_text(p: &Part) -> String {
    let mut s = String::new();
    if p.abs_col {
        s.push('$');
    }
    s.push_str(&col_to_letters(p.col.max(0) as usize));
    if let Some(r) = p.row {
        if p.abs_row {
            s.push('$');
        }
        s.push_str(&(r + 1).to_string());
    }
    s
}

fn find_units(toks: &[Token]) -> Vec<Unit> {
    let mut units = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        let t = &toks[i];
        if t.kind != TokenKind::Ident || toks.get(i + 1).map(|n| n.kind) == Some(TokenKind::LParen)
        {
            i += 1;
            continue;
        }
        let colon = toks.get(i + 1).map(|n| n.kind) == Some(TokenKind::Colon);
        let next = toks
            .get(i + 2)
            .filter(|n| colon && n.kind == TokenKind::Ident);
        if let Some(from) = cell_part(&t.text) {
            if let (Some(n), Some(to)) = (next, next.and_then(|n| cell_part(&n.text))) {
                units.push(Unit {
                    start: t.start,
                    end: n.end,
                    from,
                    to: Some(to),
                });
                i += 2;
            } else {
                units.push(Unit {
                    start: t.start,
                    end: t.end,
                    from,
                    to: None,
                });
            }
        } else if let (Some(fc), Some(n), Some(tc)) = (
            col_part(&t.text),
            next,
            next.and_then(|n| col_part(&n.text)),
        ) {
            units.push(Unit {
                start: t.start,
                end: n.end,
                from: fc,
                to: Some(tc),
            });
            i += 2;
        }
        i += 1;
    }
    units
}

fn rewrite(input: &str, f: impl Fn(&Unit) -> Option<String>) -> String {
    let Some(body) = input.strip_prefix('=') else {
        return input.to_string();
    };
    let Ok(toks) = tokenize(body) else {
        return input.to_string();
    };
    let mut out = String::new();
    let mut at = 0;
    for u in find_units(&toks) {
        let Some(r) = f(&u) else { continue };
        out.push_str(&body[at..u.start]);
        out.push_str(&r);
        at = u.end;
    }
    format!("={out}{}", &body[at..])
}

const REF: &str = "#REF!";

fn shift_part(p: &Part, d_row: i64, d_col: i64) -> Option<Part> {
    let col = if p.abs_col { p.col } else { p.col + d_col };
    let row = p.row.map(|r| if p.abs_row { r } else { r + d_row });
    if col < 0 || col >= MAX_COLS as i64 || row.is_some_and(|r| r < 0 || r >= MAX_ROWS as i64) {
        return None;
    }
    Some(Part { col, row, ..*p })
}

/// Fill/paste: relative references move by the offset, `$` ones stay; leaving the grid gives `#REF!`.
pub fn shift_formula(input: &str, d_row: i64, d_col: i64) -> String {
    rewrite(input, |u| {
        let Some(a) = shift_part(&u.from, d_row, d_col) else {
            return Some(REF.into());
        };
        let Some(to) = &u.to else {
            return Some(part_text(&a));
        };
        Some(match shift_part(to, d_row, d_col) {
            Some(b) => format!("{}:{}", part_text(&a), part_text(&b)),
            None => REF.into(),
        })
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    Row,
    Col,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StructureKind {
    Insert,
    Delete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StructureOp {
    pub axis: Axis,
    pub at: usize,
    pub count: usize,
    pub kind: StructureKind,
}

fn map_i(op: &StructureOp, i: i64) -> Option<i64> {
    let (at, count) = (op.at as i64, op.count as i64);
    if op.kind == StructureKind::Insert {
        return Some(if i >= at { i + count } else { i });
    }
    if i < at {
        Some(i)
    } else if i >= at + count {
        Some(i - count)
    } else {
        None
    }
}

/// Where row/column `i` ends up after the op; `None` when it was deleted.
pub fn map_index(op: &StructureOp, i: usize) -> Option<usize> {
    map_i(op, i as i64).map(|v| v as usize)
}

fn map_span(op: &StructureOp, lo: i64, hi: i64) -> Option<(i64, i64)> {
    if op.kind == StructureKind::Insert {
        return Some((map_i(op, lo)?, map_i(op, hi)?));
    }
    let (at, count) = (op.at as i64, op.count as i64);
    let end = at + count;
    if lo >= at && hi < end {
        return None;
    }
    let nlo = if lo < at {
        lo
    } else if lo < end {
        at
    } else {
        lo - count
    };
    let nhi = if hi < at {
        hi
    } else if hi < end {
        at - 1
    } else {
        hi - count
    };
    Some((nlo, nhi))
}

fn axis_of(p: &Part, axis: Axis) -> Option<i64> {
    match axis {
        Axis::Row => p.row,
        Axis::Col => Some(p.col),
    }
}

fn with_axis(p: &Part, axis: Axis, v: i64) -> Part {
    match axis {
        Axis::Row => Part { row: Some(v), ..*p },
        Axis::Col => Part { col: v, ..*p },
    }
}

/// Row/column insert or delete: references follow their cells, deleted ones become `#REF!`,
/// ranges grow/shrink.
pub fn rewrite_for_structure(input: &str, op: &StructureOp) -> String {
    rewrite(input, |u| {
        let fa = axis_of(&u.from, op.axis);
        let Some(to) = &u.to else {
            let fa = fa?;
            return Some(match map_i(op, fa) {
                None => REF.into(),
                Some(m) => part_text(&with_axis(&u.from, op.axis, m)),
            });
        };
        // whole-column range: rows don't affect it
        let (fa, ta) = (fa?, axis_of(to, op.axis)?);
        let Some(span) = map_span(op, fa.min(ta), fa.max(ta)) else {
            return Some(REF.into());
        };
        let (lo, hi) = if fa <= ta { span } else { (span.1, span.0) };
        Some(format!(
            "{}:{}",
            part_text(&with_axis(&u.from, op.axis, lo)),
            part_text(&with_axis(to, op.axis, hi))
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn op(axis: Axis, at: usize, count: usize, kind: StructureKind) -> StructureOp {
        StructureOp {
            axis,
            at,
            count,
            kind,
        }
    }

    #[test]
    fn shifts_relative_refs_keeps_absolute() {
        assert_eq!(shift_formula("=A1+$B$2+$C3+D$4", 1, 1), "=B2+$B$2+$C4+E$4");
        assert_eq!(shift_formula("=SUM(A1:B2)", 2, 0), "=SUM(A3:B4)");
        assert_eq!(shift_formula("=B:C", 5, 1), "=C:D");
        assert_eq!(shift_formula("=\"A1\"&A1", 1, 0), "=\"A1\"&A2");
        assert_eq!(shift_formula("plain A1", 1, 1), "plain A1");
    }

    #[test]
    fn shifting_off_grid_gives_ref() {
        assert_eq!(shift_formula("=A1+B2", -1, 0), "=#REF!+B1");
        assert_eq!(shift_formula("=SUM(A1:B2)", 0, -1), "=SUM(#REF!)");
        assert_eq!(shift_formula("=\"abc", 1, 1), "=\"abc");
    }

    #[test]
    fn insert_moves_refs_and_grows_ranges() {
        let o = op(Axis::Row, 1, 2, StructureKind::Insert);
        assert_eq!(rewrite_for_structure("=A1+A2+$A$3", &o), "=A1+A4+$A$5");
        assert_eq!(rewrite_for_structure("=SUM(A1:A3)", &o), "=SUM(A1:A5)");
        assert_eq!(rewrite_for_structure("=SUM(A:A)+B1", &o), "=SUM(A:A)+B1");
        let c = op(Axis::Col, 0, 1, StructureKind::Insert);
        assert_eq!(rewrite_for_structure("=A1+B:B", &c), "=B1+C:C");
    }

    #[test]
    fn delete_gives_ref_and_shrinks_ranges() {
        let o = op(Axis::Row, 1, 2, StructureKind::Delete);
        assert_eq!(rewrite_for_structure("=A1+A2+A4", &o), "=A1+#REF!+A2");
        assert_eq!(rewrite_for_structure("=SUM(A1:A4)", &o), "=SUM(A1:A2)");
        assert_eq!(rewrite_for_structure("=SUM(A2:A3)", &o), "=SUM(#REF!)");
        assert_eq!(rewrite_for_structure("=SUM(A2:A5)", &o), "=SUM(A2:A3)");
        assert_eq!(rewrite_for_structure("=SUM(A5:A2)", &o), "=SUM(A3:A2)");
    }

    #[test]
    fn maps_indexes() {
        let ins = op(Axis::Row, 2, 3, StructureKind::Insert);
        assert_eq!(map_index(&ins, 1), Some(1));
        assert_eq!(map_index(&ins, 2), Some(5));
        let del = op(Axis::Col, 2, 3, StructureKind::Delete);
        assert_eq!(map_index(&del, 1), Some(1));
        assert_eq!(map_index(&del, 3), None);
        assert_eq!(map_index(&del, 5), Some(2));
    }
}
