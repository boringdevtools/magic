//! Output (kh plan section 4), frozen after T0. jsonl when stdout is not a tty or `--json`;
//! an aligned table on a tty or with `--plain`. No colour codes. Errors go to stderr: JSON
//! when stderr is not a tty (or `--json`), else `kh: <message>`.

use std::io::Write;

use palette_kaihuman::error::KhError;
use palette_kaihuman::ops::Outcome;
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Json,
    Table,
}

#[derive(Clone, Debug)]
pub struct Out {
    pub mode: Mode,
    /// `-q`: no table chatter (`note`); results and errors still print.
    pub quiet: bool,
    /// Errors as JSON on stderr.
    pub json_errors: bool,
}

#[allow(dead_code, reason = "seams the wave-1 noun lanes use")]
impl Out {
    /// `--json` wins over `--plain`; neither: by whether stdout / stderr are terminals.
    pub fn new(json: bool, plain: bool, quiet: bool, stdout_tty: bool, stderr_tty: bool) -> Self {
        let mode = if json || (!plain && !stdout_tty) {
            Mode::Json
        } else {
            Mode::Table
        };
        Out {
            mode,
            quiet,
            json_errors: json || !stderr_tty,
        }
    }

    pub fn is_json(&self) -> bool {
        self.mode == Mode::Json
    }

    fn line(&self, s: &str) {
        let mut o = std::io::stdout().lock();
        let _ = writeln!(o, "{s}");
    }

    /// One JSON object per line, or `key: value` lines.
    pub fn object(&self, v: &Value) {
        match self.mode {
            Mode::Json => self.line(&v.to_string()),
            Mode::Table => {
                let Some(map) = v.as_object() else {
                    return self.line(&cell(v));
                };
                let w = map.keys().map(|k| k.len()).max().unwrap_or(0);
                for (k, v) in map {
                    self.line(&format!("{k:w$}  {}", cell(v)));
                }
            }
        }
    }

    /// The result of a write (or a one-object read).
    pub fn outcome(&self, o: &Outcome) {
        match self.mode {
            Mode::Json => self.object(&serde_json::to_value(o).unwrap_or(Value::Null)),
            Mode::Table => {
                let mut parts = vec![
                    if o.ok { "ok" } else { "failed" }.to_string(),
                    o.action.clone(),
                ];
                parts.extend(o.path.clone());
                parts.extend(o.id.as_ref().map(|i| format!("id={i}")));
                parts.extend(o.commit.as_ref().map(|c| format!("commit={}", short(c))));
                for (k, v) in &o.data {
                    parts.push(format!("{k}={}", cell(v)));
                }
                self.line(&parts.join("  "));
            }
        }
    }

    /// One object per item, or an aligned table of `cols` (missing fields = empty).
    pub fn list(&self, items: &[Value], cols: &[&str]) {
        match self.mode {
            Mode::Json => {
                for i in items {
                    self.line(&i.to_string());
                }
            }
            Mode::Table => {
                let rows: Vec<Vec<String>> = items
                    .iter()
                    .map(|i| cols.iter().map(|c| cell(&i[*c])).collect())
                    .collect();
                let widths: Vec<usize> = cols
                    .iter()
                    .enumerate()
                    .map(|(n, c)| {
                        rows.iter()
                            .map(|r| r[n].chars().count())
                            .chain([c.len()])
                            .max()
                            .unwrap_or(0)
                    })
                    .collect();
                let fmt = |cells: Vec<String>| {
                    let last = cells.len().saturating_sub(1);
                    cells
                        .into_iter()
                        .enumerate()
                        .map(|(n, s)| {
                            if n == last {
                                s
                            } else {
                                let pad = widths[n].saturating_sub(s.chars().count());
                                format!("{s}{}", " ".repeat(pad))
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("  ")
                };
                if !self.quiet {
                    self.line(&fmt(cols.iter().map(|c| c.to_uppercase()).collect()));
                }
                for r in rows {
                    self.line(&fmt(r));
                }
            }
        }
    }

    /// A human note on stderr (tty mode only, not with `-q`).
    pub fn note(&self, msg: &str) {
        if self.mode == Mode::Table && !self.quiet {
            let _ = writeln!(std::io::stderr().lock(), "{msg}");
        }
    }

    pub fn error(&self, e: &KhError) {
        let mut err = std::io::stderr().lock();
        let _ = if self.json_errors {
            writeln!(err, "{}", e.to_json())
        } else {
            writeln!(err, "kh: {}", e.message())
        };
    }
}

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

/// A table cell: strings bare, null empty, arrays comma-joined, anything else as JSON.
pub fn cell(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.replace('\n', " "),
        Value::Array(a) => a.iter().map(cell).collect::<Vec<_>>().join(","),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_follows_flags_then_ttys() {
        assert_eq!(Out::new(false, false, false, false, false).mode, Mode::Json);
        assert_eq!(Out::new(false, false, false, true, true).mode, Mode::Table);
        assert_eq!(Out::new(true, true, false, true, true).mode, Mode::Json);
        assert_eq!(Out::new(false, true, false, false, false).mode, Mode::Table);
        assert!(Out::new(false, false, false, true, false).json_errors);
        assert!(!Out::new(false, false, false, false, true).json_errors);
    }

    #[test]
    fn cells() {
        assert_eq!(cell(&serde_json::json!(null)), "");
        assert_eq!(cell(&serde_json::json!("a\nb")), "a b");
        assert_eq!(cell(&serde_json::json!(["x", 1])), "x,1");
        assert_eq!(cell(&serde_json::json!(true)), "true");
    }
}
