//! Lossless CSV rows (port of `sheet/csv-io.ts`): unchanged rows re-emit byte for byte.

use super::types::CellValue;

/// One sheet row. `raw` is the original line text, kept until the row is edited so unchanged
/// rows re-emit byte for byte.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RowRec {
    pub cells: Vec<String>,
    pub raw: Option<String>,
    /// Original line ending ("" for a final line without one).
    pub eol: String,
    /// Lazily parsed literal values, by column; dropped whenever cells move or change.
    pub vals: Option<Vec<Option<CellValue>>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CsvDoc {
    pub rows: Vec<RowRec>,
    pub trailing_newline: bool,
    /// Most common line ending; used for rows that have none of their own.
    pub eol: String,
}

fn is_delim(c: u8) -> bool {
    c == b',' || c == b'\n' || c == b'\r'
}

pub fn parse_csv_doc(text: &str) -> CsvDoc {
    let bytes = text.as_bytes();
    let n = bytes.len();
    let mut rows: Vec<RowRec> = Vec::new();
    // counts for "\n", "\r\n", "\r"
    let mut counts = [0usize; 3];
    let mut i = 0;
    let mut row_start = 0;
    let mut cells: Vec<String> = Vec::new();

    let mut end_row = |cells: &mut Vec<String>, end: usize, eol: &str, row_start: &mut usize| {
        let mut c = std::mem::take(cells);
        if c.len() == 1 && c[0].is_empty() {
            c.clear();
        }
        rows.push(RowRec {
            cells: c,
            raw: Some(text[*row_start..end].to_string()),
            eol: eol.to_string(),
            vals: None,
        });
        match eol {
            "\n" => counts[0] += 1,
            "\r\n" => counts[1] += 1,
            "\r" => counts[2] += 1,
            _ => {}
        }
        *row_start = end + eol.len();
    };

    while i < n {
        let field;
        if bytes[i] == b'"' {
            i += 1;
            let mut buf = String::new();
            loop {
                match text[i..].find('"') {
                    None => {
                        buf.push_str(&text[i..]);
                        i = n;
                        break;
                    }
                    Some(off) => {
                        let j = i + off;
                        buf.push_str(&text[i..j]);
                        if bytes.get(j + 1) == Some(&b'"') {
                            buf.push('"');
                            i = j + 2;
                        } else {
                            i = j + 1;
                            break;
                        }
                    }
                }
            }
            let mut k = i;
            while k < n && !is_delim(bytes[k]) {
                k += 1;
            }
            field = format!("{buf}{}", &text[i..k]);
            i = k;
        } else {
            let mut k = i;
            while k < n && !is_delim(bytes[k]) {
                k += 1;
            }
            field = text[i..k].to_string();
            i = k;
        }
        cells.push(field);
        if i >= n {
            end_row(&mut cells, n, "", &mut row_start);
            break;
        }
        let c = bytes[i];
        if c == b',' {
            i += 1;
            if i >= n {
                cells.push(String::new());
                end_row(&mut cells, n, "", &mut row_start);
            }
            continue;
        }
        let eol = if c == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
            "\r\n"
        } else if c == b'\r' {
            "\r"
        } else {
            "\n"
        };
        end_row(&mut cells, i, eol, &mut row_start);
        i += eol.len();
    }

    let count = |e: &str| match e {
        "\n" => counts[0],
        "\r\n" => counts[1],
        _ => counts[2],
    };
    let mut dominant = "\n";
    for b in ["\r\n", "\n", "\r"] {
        if count(b) > count(dominant) {
            dominant = b;
        }
    }
    let trailing_newline = rows.last().is_none_or(|r| !r.eol.is_empty());
    CsvDoc {
        rows,
        trailing_newline,
        eol: dominant.to_string(),
    }
}

fn serialize_row(cells: &[String]) -> String {
    let mut end = cells.len();
    while end > 0 && cells[end - 1].is_empty() {
        end -= 1;
    }
    let mut out = String::new();
    for (i, c) in cells[..end].iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        if c.contains(['"', ',', '\r', '\n']) {
            out.push('"');
            out.push_str(&c.replace('"', "\"\""));
            out.push('"');
        } else {
            out.push_str(c);
        }
    }
    out
}

pub fn has_content(r: &RowRec) -> bool {
    r.cells.iter().any(|c| !c.is_empty())
}

pub fn emit_csv(rows: &[RowRec], trailing_newline: bool, dominant: &str) -> String {
    let mut n = rows.len();
    while n > 0 {
        let r = &rows[n - 1];
        if r.raw.is_some() || has_content(r) {
            break;
        }
        n -= 1;
    }
    let mut out = String::new();
    for (i, r) in rows[..n].iter().enumerate() {
        match &r.raw {
            Some(raw) => out.push_str(raw),
            None => out.push_str(&serialize_row(&r.cells)),
        }
        if i + 1 < n || trailing_newline {
            out.push_str(if r.eol.is_empty() { dominant } else { &r.eol });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cells(r: &RowRec) -> Vec<&str> {
        r.cells.iter().map(String::as_str).collect()
    }

    fn round_trip(text: &str) {
        let d = parse_csv_doc(text);
        assert_eq!(
            emit_csv(&d.rows, d.trailing_newline, &d.eol),
            text,
            "{text:?}"
        );
    }

    #[test]
    fn parses_fields_quotes_and_endings() {
        let d = parse_csv_doc("a,b\r\n\"x,\"\"y\"\"\",\r\n\r\nlast");
        assert_eq!(d.rows.len(), 4);
        assert_eq!(cells(&d.rows[0]), ["a", "b"]);
        assert_eq!(cells(&d.rows[1]), ["x,\"y\"", ""]);
        assert!(d.rows[2].cells.is_empty());
        assert_eq!(cells(&d.rows[3]), ["last"]);
        assert_eq!(d.rows[3].eol, "");
        assert!(!d.trailing_newline);
        assert_eq!(d.eol, "\r\n");
    }

    #[test]
    fn multiline_quoted_and_trailing_comma() {
        let d = parse_csv_doc("\"a\nb\",c\n1,");
        assert_eq!(cells(&d.rows[0]), ["a\nb", "c"]);
        assert_eq!(cells(&d.rows[1]), ["1", ""]);
        assert!(parse_csv_doc("").trailing_newline);
        assert!(parse_csv_doc("").rows.is_empty());
    }

    #[test]
    fn unchanged_rows_round_trip_byte_for_byte() {
        for t in [
            "",
            "a,b\n",
            "a,b",
            "a,b\r\n1,2\r\n",
            "a;b\n\n\n",
            "\"q\"x,\"a\"\"b\"\r1,2",
            "a,\"unterminated\n",
            "é,ü\n1,",
        ] {
            round_trip(t);
        }
    }

    #[test]
    fn edited_rows_are_reserialized() {
        let mut d = parse_csv_doc("a,b\n1,2\n");
        d.rows[1].cells = vec!["x,y".into(), "q\"".into(), String::new()];
        d.rows[1].raw = None;
        assert_eq!(
            emit_csv(&d.rows, d.trailing_newline, &d.eol),
            "a,b\n\"x,y\",\"q\"\"\"\n"
        );
        d.rows.push(RowRec {
            cells: vec![String::new()],
            raw: None,
            eol: String::new(),
            vals: None,
        });
        assert_eq!(emit_csv(&d.rows, true, "\r\n"), "a,b\n\"x,y\",\"q\"\"\"\n");
        d.rows[2].cells = vec!["z".into()];
        assert_eq!(
            emit_csv(&d.rows, true, "\r\n"),
            "a,b\n\"x,y\",\"q\"\"\"\nz\r\n"
        );
        assert!(has_content(&d.rows[2]));
    }
}
