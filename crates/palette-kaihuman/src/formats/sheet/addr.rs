//! Cell addresses and A1 notation (port of `sheet/addr.ts`).

/// Zero-based cell address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CellAddr {
    pub row: usize,
    pub col: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RangeRef {
    pub from: CellAddr,
    pub to: CellAddr,
    /// `B:B` style reference: rows are unbounded and clamp to the used range at evaluation.
    pub whole_col: bool,
}

pub const MAX_COLS: usize = 16384;
pub const MAX_ROWS: usize = 1_048_576;

pub fn col_to_letters(col: usize) -> String {
    let mut n = col + 1;
    let mut s = Vec::new();
    while n > 0 {
        let r = (n - 1) % 26;
        s.push(b'A' + r as u8);
        n = (n - 1) / 26;
    }
    s.reverse();
    String::from_utf8(s).unwrap_or_default()
}

/// ASCII letters (any case) to a zero-based column; empty input gives 0 (TS gave -1).
pub fn letters_to_col(letters: &str) -> usize {
    let mut n = 0usize;
    for b in letters.bytes() {
        n = n
            .saturating_mul(26)
            .saturating_add((b.to_ascii_uppercase().wrapping_sub(64)) as usize);
    }
    n.saturating_sub(1)
}

/// `$?[A-Za-z]{1,3}$?\d{1,7}`, case-insensitive; `None` when out of range.
pub fn parse_a1(s: &str) -> Option<CellAddr> {
    let b = s.as_bytes();
    let mut i = 0;
    if b.get(i) == Some(&b'$') {
        i += 1;
    }
    let ls = i;
    while i < b.len() && b[i].is_ascii_alphabetic() {
        i += 1;
    }
    let ll = i - ls;
    if !(1..=3).contains(&ll) {
        return None;
    }
    let letters = &s[ls..i];
    if b.get(i) == Some(&b'$') {
        i += 1;
    }
    let ds = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i != b.len() || !(1..=7).contains(&(i - ds)) {
        return None;
    }
    let col = letters_to_col(letters);
    let row = s[ds..].parse::<usize>().ok()?.checked_sub(1)?;
    if row >= MAX_ROWS || col >= MAX_COLS {
        return None;
    }
    Some(CellAddr { row, col })
}

pub fn to_a1(a: CellAddr) -> String {
    format!("{}{}", col_to_letters(a.col), a.row + 1)
}

/// Packed key used by the dependency graph.
pub fn cell_key(a: CellAddr) -> usize {
    a.row * MAX_COLS + a.col
}

pub fn key_to_addr(k: usize) -> CellAddr {
    CellAddr {
        row: k / MAX_COLS,
        col: k % MAX_COLS,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_columns() {
        assert_eq!(col_to_letters(0), "A");
        assert_eq!(col_to_letters(25), "Z");
        assert_eq!(col_to_letters(26), "AA");
        assert_eq!(col_to_letters(701), "ZZ");
        for i in 0..=2000 {
            assert_eq!(letters_to_col(&col_to_letters(i)), i);
        }
    }

    #[test]
    fn parses_a1() {
        assert_eq!(parse_a1("$B$3"), Some(CellAddr { row: 2, col: 1 }));
        assert_eq!(parse_a1("a1"), Some(CellAddr { row: 0, col: 0 }));
        assert_eq!(parse_a1("A0"), None);
        assert_eq!(parse_a1("hello"), None);
        assert_eq!(parse_a1("A1048577"), None);
        assert_eq!(parse_a1("XFE1"), None);
        assert_eq!(to_a1(CellAddr { row: 9, col: 27 }), "AB10");
    }

    #[test]
    fn keys_round_trip() {
        let a = CellAddr { row: 12, col: 345 };
        assert_eq!(key_to_addr(cell_key(a)), a);
    }
}
