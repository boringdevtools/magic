//! Formula tokenizer and parser (port of `sheet/parse.ts`). Never fails: syntax errors become
//! `Expr::Error` nodes.

use super::addr::{CellAddr, MAX_ROWS, RangeRef, letters_to_col, parse_a1};
use super::types::SheetErrorCode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellRef {
    pub addr: CellAddr,
    pub abs_row: bool,
    pub abs_col: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Pow,
    Concat,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl BinaryOp {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Add => "+",
            Self::Sub => "-",
            Self::Mul => "*",
            Self::Div => "/",
            Self::Pow => "^",
            Self::Concat => "&",
            Self::Eq => "=",
            Self::Ne => "<>",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
        }
    }

    fn from_text(s: &str) -> Option<Self> {
        Some(match s {
            "+" => Self::Add,
            "-" => Self::Sub,
            "*" => Self::Mul,
            "/" => Self::Div,
            "^" => Self::Pow,
            "&" => Self::Concat,
            "=" => Self::Eq,
            "<>" => Self::Ne,
            "<" => Self::Lt,
            "<=" => Self::Le,
            ">" => Self::Gt,
            ">=" => Self::Ge,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Pos,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Num(f64),
    Str(String),
    Bool(bool),
    Ref(CellRef),
    Range {
        from: CellRef,
        to: CellRef,
        whole_col: bool,
    },
    Unary {
        op: UnaryOp,
        arg: Box<Expr>,
    },
    Binary {
        op: BinaryOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Percent(Box<Expr>),
    /// `name` is upper-cased.
    Call {
        name: String,
        args: Vec<Expr>,
    },
    Error(SheetErrorCode),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Num,
    Str,
    Ident,
    Op,
    LParen,
    RParen,
    Comma,
    Colon,
    Error,
}

/// `start`/`end` are byte offsets into the source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub text: String,
    pub start: usize,
    pub end: usize,
}

/// A reference found in a formula (for the dependency graph).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormulaRef {
    Cell(CellAddr),
    Range(RangeRef),
}

const ERR_LITERALS: [&str; 6] = ["#REF!", "#DIV/0!", "#VALUE!", "#NAME?", "#N/A", "#CYCLE!"];
/// Nesting limit (the TS returns `#VALUE!` when the recursive descent overflows the stack).
const MAX_DEPTH: usize = 128;
/// Operator-chain limit, keeps evaluation/drop recursion shallow.
const MAX_OPS: usize = 4000;

fn lex_number(b: &[u8], i: usize) -> Option<usize> {
    let digits = |mut j: usize| {
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        j
    };
    let mut j = digits(i);
    if j > i {
        if b.get(j) == Some(&b'.') {
            j += 1;
        }
        j = digits(j);
    } else if b.get(j) == Some(&b'.') && b.get(j + 1).is_some_and(u8::is_ascii_digit) {
        j = digits(j + 1);
    } else {
        return None;
    }
    if matches!(b.get(j), Some(b'e' | b'E')) {
        let mut k = j + 1;
        if matches!(b.get(k), Some(b'+' | b'-')) {
            k += 1;
        }
        let e = digits(k);
        if e > k {
            j = e;
        }
    }
    Some(j)
}

fn lex_ident(b: &[u8], i: usize) -> Option<usize> {
    let first = *b.get(i)?;
    if !(first == b'$' || first == b'_' || first.is_ascii_alphabetic()) {
        return None;
    }
    let mut j = i + 1;
    while j < b.len() && (b[j].is_ascii_alphanumeric() || matches!(b[j], b'$' | b'_' | b'.')) {
        j += 1;
    }
    Some(j)
}

/// Positional tokens; shared with the reference rewriter. `Err` for an unterminated string or an
/// unknown character.
pub fn tokenize(src: &str) -> Result<Vec<Token>, SheetErrorCode> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let tok = |kind, start: usize, end: usize| Token {
        kind,
        text: src[start..end].to_string(),
        start,
        end,
    };
    while i < b.len() {
        let c = b[i];
        if matches!(c, b' ' | b'\t' | b'\n' | b'\r') {
            i += 1;
            continue;
        }
        let is_digit = c.is_ascii_digit();
        if c == b'"' {
            let mut j = i + 1;
            let mut s = String::new();
            let mut closed = false;
            while j < b.len() {
                if b[j] == b'"' {
                    if b.get(j + 1) == Some(&b'"') {
                        s.push('"');
                        j += 2;
                        continue;
                    }
                    closed = true;
                    j += 1;
                    break;
                }
                let Some(ch) = src[j..].chars().next() else {
                    break;
                };
                s.push(ch);
                j += ch.len_utf8();
            }
            if !closed {
                return Err(SheetErrorCode::Value);
            }
            out.push(Token {
                kind: TokenKind::Str,
                text: s,
                start: i,
                end: j,
            });
            i = j;
            continue;
        }
        if (is_digit || c == b'.')
            && let Some(end) = lex_number(b, i)
        {
            out.push(tok(TokenKind::Num, i, end));
            i = end;
        } else if c == b'#'
            && let Some(lit) = ERR_LITERALS.iter().find(|l| src[i..].starts_with(**l))
        {
            out.push(tok(TokenKind::Error, i, i + lit.len()));
            i += lit.len();
        } else if !is_digit
            && c != b'#'
            && let Some(end) = lex_ident(b, i)
        {
            out.push(tok(TokenKind::Ident, i, end));
            i = end;
        } else if c == b'(' {
            out.push(tok(TokenKind::LParen, i, i + 1));
            i += 1;
        } else if c == b')' {
            out.push(tok(TokenKind::RParen, i, i + 1));
            i += 1;
        } else if c == b',' {
            out.push(tok(TokenKind::Comma, i, i + 1));
            i += 1;
        } else if c == b':' {
            out.push(tok(TokenKind::Colon, i, i + 1));
            i += 1;
        } else if c == b'<' || c == b'>' {
            let two = src.get(i..i + 2).unwrap_or("");
            let len = if matches!(two, "<=" | ">=" | "<>") {
                2
            } else {
                1
            };
            out.push(tok(TokenKind::Op, i, i + len));
            i += len;
        } else if b"+-*/^&=%".contains(&c) {
            out.push(tok(TokenKind::Op, i, i + 1));
            i += 1;
        } else {
            return Err(SheetErrorCode::Value);
        }
    }
    Ok(out)
}

/// Splits `$?[A-Za-z]{1,3}$?\d{1,7}` into (abs_col, letters, abs_row, digits).
pub fn split_cell(text: &str) -> Option<(bool, &str, bool, &str)> {
    let b = text.as_bytes();
    let mut i = 0;
    let abs_col = b.first() == Some(&b'$');
    if abs_col {
        i += 1;
    }
    let ls = i;
    while i < b.len() && b[i].is_ascii_alphabetic() {
        i += 1;
    }
    if !(1..=3).contains(&(i - ls)) {
        return None;
    }
    let letters = &text[ls..i];
    let abs_row = b.get(i) == Some(&b'$');
    if abs_row {
        i += 1;
    }
    let ds = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i != b.len() || !(1..=7).contains(&(i - ds)) {
        return None;
    }
    Some((abs_col, letters, abs_row, &text[ds..]))
}

/// `$?[A-Za-z]{1,3}` and nothing else.
pub fn is_column_text(text: &str) -> bool {
    let t = text.strip_prefix('$').unwrap_or(text);
    (1..=3).contains(&t.len()) && t.bytes().all(|c| c.is_ascii_alphabetic())
}

pub fn to_cell_ref(text: &str) -> Option<CellRef> {
    let (abs_col, _, abs_row, _) = split_cell(text)?;
    let addr = parse_a1(text)?;
    Some(CellRef {
        addr,
        abs_row,
        abs_col,
    })
}

type PResult = Result<Expr, SheetErrorCode>;
const VALUE: SheetErrorCode = SheetErrorCode::Value;

struct Parser<'a> {
    toks: &'a [Token],
    pos: usize,
    depth: usize,
    ops: usize,
}

impl Parser<'_> {
    fn peek_kind(&self) -> Option<TokenKind> {
        self.toks.get(self.pos).map(|t| t.kind)
    }

    fn op_is(&self, ops: &[&str]) -> bool {
        self.toks
            .get(self.pos)
            .is_some_and(|t| t.kind == TokenKind::Op && ops.contains(&t.text.as_str()))
    }

    fn take_op(&mut self) -> Result<&str, SheetErrorCode> {
        self.ops += 1;
        if self.ops > MAX_OPS {
            return Err(VALUE);
        }
        let t = &self.toks[self.pos];
        self.pos += 1;
        Ok(t.text.as_str())
    }

    fn enter(&mut self) -> Result<(), SheetErrorCode> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            Err(VALUE)
        } else {
            Ok(())
        }
    }

    fn parse_all(&mut self) -> PResult {
        if self.toks.is_empty() {
            return Err(VALUE);
        }
        let e = self.comparison()?;
        if self.pos < self.toks.len() {
            return Err(VALUE);
        }
        Ok(e)
    }

    fn bin(op: &str, left: Expr, right: Expr) -> PResult {
        let op = BinaryOp::from_text(op).ok_or(VALUE)?;
        Ok(Expr::Binary {
            op,
            left: Box::new(left),
            right: Box::new(right),
        })
    }

    fn comparison(&mut self) -> PResult {
        self.enter()?;
        let mut left = self.concat()?;
        while self.op_is(&["=", "<>", "<", "<=", ">", ">="]) {
            let op = self.take_op()?.to_string();
            let right = self.concat()?;
            left = Self::bin(&op, left, right)?;
        }
        self.depth -= 1;
        Ok(left)
    }

    fn concat(&mut self) -> PResult {
        let mut left = self.additive()?;
        while self.op_is(&["&"]) {
            self.take_op()?;
            let right = self.additive()?;
            left = Self::bin("&", left, right)?;
        }
        Ok(left)
    }

    fn additive(&mut self) -> PResult {
        let mut left = self.multiplicative()?;
        while self.op_is(&["+", "-"]) {
            let op = self.take_op()?.to_string();
            let right = self.multiplicative()?;
            left = Self::bin(&op, left, right)?;
        }
        Ok(left)
    }

    fn multiplicative(&mut self) -> PResult {
        let mut left = self.power()?;
        while self.op_is(&["*", "/"]) {
            let op = self.take_op()?.to_string();
            let right = self.power()?;
            left = Self::bin(&op, left, right)?;
        }
        Ok(left)
    }

    /// Right-associative; unary binds tighter than `^` (Sheets: `-2^2` = 4).
    fn power(&mut self) -> PResult {
        self.enter()?;
        let left = self.unary()?;
        let r = if self.op_is(&["^"]) {
            self.take_op()?;
            let right = self.power()?;
            Self::bin("^", left, right)?
        } else {
            left
        };
        self.depth -= 1;
        Ok(r)
    }

    fn unary(&mut self) -> PResult {
        self.enter()?;
        let r = if self.op_is(&["-", "+"]) {
            let op = if self.take_op()? == "-" {
                UnaryOp::Neg
            } else {
                UnaryOp::Pos
            };
            Expr::Unary {
                op,
                arg: Box::new(self.unary()?),
            }
        } else {
            self.postfix()?
        };
        self.depth -= 1;
        Ok(r)
    }

    fn postfix(&mut self) -> PResult {
        let mut e = self.primary()?;
        while self.op_is(&["%"]) {
            self.take_op()?;
            e = Expr::Percent(Box::new(e));
        }
        Ok(e)
    }

    fn primary(&mut self) -> PResult {
        let t = self.toks.get(self.pos).ok_or(VALUE)?;
        self.pos += 1;
        match t.kind {
            TokenKind::Num => Ok(Expr::Num(t.text.parse::<f64>().unwrap_or(f64::NAN))),
            TokenKind::Str => Ok(Expr::Str(t.text.clone())),
            TokenKind::Error => SheetErrorCode::parse(&t.text).map(Expr::Error).ok_or(VALUE),
            TokenKind::LParen => {
                let e = self.comparison()?;
                self.expect(TokenKind::RParen)?;
                Ok(e)
            }
            TokenKind::Ident => self.identifier(t),
            _ => Err(VALUE),
        }
    }

    fn expect(&mut self, kind: TokenKind) -> Result<(), SheetErrorCode> {
        let t = self.toks.get(self.pos);
        self.pos += 1;
        if t.is_some_and(|t| t.kind == kind) {
            Ok(())
        } else {
            Err(VALUE)
        }
    }

    fn identifier(&mut self, t: &Token) -> PResult {
        if self.peek_kind() == Some(TokenKind::LParen) {
            self.pos += 1;
            let mut args = Vec::new();
            if self.peek_kind() == Some(TokenKind::RParen) {
                self.pos += 1;
            } else {
                loop {
                    args.push(self.comparison()?);
                    let n = self.toks.get(self.pos).map(|n| n.kind);
                    self.pos += 1;
                    match n {
                        Some(TokenKind::RParen) => break,
                        Some(TokenKind::Comma) => {}
                        _ => return Err(VALUE),
                    }
                }
            }
            return Ok(Expr::Call {
                name: t.text.to_ascii_uppercase(),
                args,
            });
        }
        let upper = t.text.to_ascii_uppercase();
        let from = to_cell_ref(&t.text);
        if self.peek_kind() == Some(TokenKind::Colon) {
            let next = self.toks.get(self.pos + 1);
            if let (Some(from), Some(next)) = (from, next)
                && next.kind == TokenKind::Ident
                && let Some(to) = to_cell_ref(&next.text)
            {
                self.pos += 2;
                return Ok(Expr::Range {
                    from,
                    to,
                    whole_col: false,
                });
            }
            if let Some(next) = next
                && is_column_text(&t.text)
                && next.kind == TokenKind::Ident
                && is_column_text(&next.text)
            {
                self.pos += 2;
                let c1 = letters_to_col(&t.text.replace('$', ""));
                let c2 = letters_to_col(&next.text.replace('$', ""));
                return Ok(Expr::Range {
                    from: CellRef {
                        addr: CellAddr { row: 0, col: c1 },
                        abs_row: true,
                        abs_col: t.text.starts_with('$'),
                    },
                    to: CellRef {
                        addr: CellAddr {
                            row: MAX_ROWS - 1,
                            col: c2,
                        },
                        abs_row: true,
                        abs_col: next.text.starts_with('$'),
                    },
                    whole_col: true,
                });
            }
            return Err(VALUE);
        }
        if let Some(r) = from {
            return Ok(Expr::Ref(r));
        }
        match upper.as_str() {
            "TRUE" => Ok(Expr::Bool(true)),
            "FALSE" => Ok(Expr::Bool(false)),
            _ => Err(SheetErrorCode::Name),
        }
    }
}

/// Parses a formula body (without the leading `=`). Never fails.
pub fn parse_formula(src: &str) -> Expr {
    let toks = match tokenize(src) {
        Ok(t) => t,
        Err(code) => return Expr::Error(code),
    };
    let mut p = Parser {
        toks: &toks,
        pos: 0,
        depth: 0,
        ops: 0,
    };
    match p.parse_all() {
        Ok(e) => e,
        Err(code) => Expr::Error(code),
    }
}

/// Normalised (min/max) range of a range node's endpoints.
pub fn range_of(from: &CellRef, to: &CellRef, whole_col: bool) -> RangeRef {
    RangeRef {
        from: CellAddr {
            row: from.addr.row.min(to.addr.row),
            col: from.addr.col.min(to.addr.col),
        },
        to: CellAddr {
            row: from.addr.row.max(to.addr.row),
            col: from.addr.col.max(to.addr.col),
        },
        whole_col,
    }
}

pub fn formula_refs(e: &Expr) -> Vec<FormulaRef> {
    fn walk(n: &Expr, out: &mut Vec<FormulaRef>) {
        match n {
            Expr::Ref(r) => out.push(FormulaRef::Cell(r.addr)),
            Expr::Range {
                from,
                to,
                whole_col,
            } => out.push(FormulaRef::Range(range_of(from, to, *whole_col))),
            Expr::Unary { arg, .. } | Expr::Percent(arg) => walk(arg, out),
            Expr::Binary { left, right, .. } => {
                walk(left, out);
                walk(right, out);
            }
            Expr::Call { args, .. } => args.iter().for_each(|a| walk(a, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(e, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn num(v: f64) -> Box<Expr> {
        Box::new(Expr::Num(v))
    }
    fn bin(op: BinaryOp, l: Box<Expr>, r: Box<Expr>) -> Expr {
        Expr::Binary {
            op,
            left: l,
            right: r,
        }
    }

    #[test]
    fn respects_precedence() {
        let want = bin(
            BinaryOp::Add,
            num(1.0),
            Box::new(bin(
                BinaryOp::Mul,
                num(2.0),
                Box::new(bin(BinaryOp::Pow, num(3.0), num(2.0))),
            )),
        );
        assert_eq!(parse_formula("1+2*3^2"), want);
    }

    #[test]
    fn unary_binds_tighter_than_pow() {
        let want = bin(
            BinaryOp::Pow,
            Box::new(Expr::Unary {
                op: UnaryOp::Neg,
                arg: num(2.0),
            }),
            num(2.0),
        );
        assert_eq!(parse_formula("-2^2"), want);
    }

    #[test]
    fn pow_is_right_associative() {
        let e = parse_formula("2^3^2");
        assert!(matches!(e, Expr::Binary { right, .. } if matches!(*right, Expr::Binary { .. })));
    }

    #[test]
    fn parses_calls_ranges_case_insensitive() {
        let Expr::Call { name, args } = parse_formula("sum(A1:B2, 3)") else {
            panic!("not a call");
        };
        assert_eq!(name, "SUM");
        assert_eq!(args.len(), 2);
        assert!(matches!(args[0], Expr::Range { .. }));
    }

    #[test]
    fn parses_whole_columns() {
        let e = parse_formula("B:B");
        assert!(matches!(
            e,
            Expr::Range {
                whole_col: true,
                ..
            }
        ));
        assert_eq!(
            formula_refs(&e),
            vec![FormulaRef::Range(RangeRef {
                from: CellAddr { row: 0, col: 1 },
                to: CellAddr {
                    row: 1_048_575,
                    col: 1
                },
                whole_col: true
            })]
        );
    }

    #[test]
    fn strings_percent_absolute_refs() {
        assert_eq!(parse_formula("\"a\"\"b\""), Expr::Str("a\"b".into()));
        assert_eq!(parse_formula("50%"), Expr::Percent(num(50.0)));
        assert!(matches!(
            parse_formula("$A$1"),
            Expr::Ref(CellRef {
                abs_row: true,
                abs_col: true,
                ..
            })
        ));
        assert!(matches!(
            parse_formula("A1<>B1"),
            Expr::Binary {
                op: BinaryOp::Ne,
                ..
            }
        ));
    }

    #[test]
    fn syntax_errors_become_error_nodes() {
        let v = Expr::Error(SheetErrorCode::Value);
        assert_eq!(parse_formula("SUM(A1:"), v);
        assert_eq!(parse_formula("FOO"), Expr::Error(SheetErrorCode::Name));
        assert_eq!(parse_formula("1+"), v);
        assert_eq!(parse_formula("\"abc"), v);
        assert_eq!(parse_formula(""), v);
        assert_eq!(parse_formula("1 @ 2"), v);
        assert_eq!(parse_formula("é"), v);
    }

    #[test]
    fn collects_refs() {
        assert_eq!(
            formula_refs(&parse_formula("A1+SUM(B1:C3)")),
            vec![
                FormulaRef::Cell(CellAddr { row: 0, col: 0 }),
                FormulaRef::Range(RangeRef {
                    from: CellAddr { row: 0, col: 1 },
                    to: CellAddr { row: 2, col: 2 },
                    whole_col: false
                }),
            ]
        );
    }

    #[test]
    fn accepts_error_literals() {
        assert!(matches!(
            parse_formula("#REF!+1"),
            Expr::Binary { left, .. } if *left == Expr::Error(SheetErrorCode::Ref)
        ));
    }

    #[test]
    fn numbers_lex_like_js() {
        assert_eq!(parse_formula("1.5e3"), Expr::Num(1500.0));
        assert_eq!(parse_formula(".5"), Expr::Num(0.5));
        assert_eq!(parse_formula("1."), Expr::Num(1.0));
        // "1e" lexes as 1 then ident e: not a valid expression
        assert_eq!(parse_formula("1e"), Expr::Error(SheetErrorCode::Value));
    }

    #[test]
    fn absurd_nesting_returns_error_node() {
        let src = format!("{}1{}", "(".repeat(20000), ")".repeat(20000));
        assert_eq!(parse_formula(&src), Expr::Error(SheetErrorCode::Value));
        let pows = vec!["2"; 20000].join("^");
        assert_eq!(parse_formula(&pows), Expr::Error(SheetErrorCode::Value));
        let sums = vec!["1"; 20000].join("+");
        assert_eq!(parse_formula(&sums), Expr::Error(SheetErrorCode::Value));
        assert!(matches!(parse_formula("((1))"), Expr::Num(_)));
    }
}
