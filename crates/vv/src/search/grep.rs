use regex::RegexBuilder;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use super::walk::{WalkOpts, walk};

/// Bytes sniffed for a NUL before a file counts as binary.
const SNIFF: usize = 8 * 1024;

#[derive(Debug, Clone)]
pub struct GrepOpts {
    pub pattern: String,
    /// Pattern is a regex; else a literal.
    pub regex: bool,
    pub case_sensitive: bool,
    pub hidden: bool,
    /// Files above this size are skipped.
    pub max_file_bytes: u64,
    pub max_hits: usize,
}

impl Default for GrepOpts {
    fn default() -> Self {
        Self {
            pattern: String::new(),
            regex: false,
            case_sensitive: false,
            hidden: false,
            max_file_bytes: 1 << 20,
            max_hits: 500,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub path: PathBuf,
    /// 1-based.
    pub line: usize,
    /// 0-based char column of the match start.
    pub col: usize,
    pub text: String,
}

/// Search UTF-8 text files under `root`. Calls `on_hit` per match line (first match in the line)
/// until `max_hits`, or `cancel` is set (checked per file and line). An invalid regex or empty
/// pattern yields nothing. Returns the number of hits.
pub fn grep(
    root: &Path,
    opts: &GrepOpts,
    cancel: &AtomicBool,
    mut on_hit: impl FnMut(Hit),
) -> usize {
    if opts.pattern.is_empty() {
        return 0;
    }
    let pat = if opts.regex {
        opts.pattern.clone()
    } else {
        regex::escape(&opts.pattern)
    };
    let Ok(re) = RegexBuilder::new(&pat)
        .case_insensitive(!opts.case_sensitive)
        .build()
    else {
        return 0;
    };
    let files = walk(
        root,
        &WalkOpts {
            hidden: opts.hidden,
            ..Default::default()
        },
    );
    let mut n = 0;
    for path in files {
        if cancel.load(Ordering::Relaxed) || n >= opts.max_hits {
            break;
        }
        let Some(text) = read_text(&path, opts.max_file_bytes) else {
            continue;
        };
        for (i, line) in text.lines().enumerate() {
            if cancel.load(Ordering::Relaxed) || n >= opts.max_hits {
                break;
            }
            if let Some(m) = re.find(line) {
                n += 1;
                on_hit(Hit {
                    path: path.clone(),
                    line: i + 1,
                    col: line[..m.start()].chars().count(),
                    text: line.to_string(),
                });
            }
        }
    }
    n
}

fn read_text(path: &Path, max: u64) -> Option<String> {
    let mut f = File::open(path).ok()?;
    if f.metadata().ok()?.len() > max {
        return None;
    }
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    if buf[..buf.len().min(SNIFF)].contains(&0) {
        return None;
    }
    String::from_utf8(buf).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn run(root: &Path, o: &GrepOpts) -> Vec<Hit> {
        let mut v = Vec::new();
        grep(root, o, &AtomicBool::new(false), |h| v.push(h));
        v
    }

    fn opts(p: &str) -> GrepOpts {
        GrepOpts {
            pattern: p.into(),
            ..Default::default()
        }
    }

    #[test]
    fn literal_case_and_position() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("a.txt"), "one\nhéllo World\nWORLD\n").unwrap();
        let h = run(d.path(), &opts("world"));
        assert_eq!(h.len(), 2);
        assert_eq!(
            (h[0].line, h[0].col, h[0].text.as_str()),
            (2, 6, "héllo World")
        );
        let mut o = opts("world");
        o.case_sensitive = true;
        assert!(run(d.path(), &o).is_empty());
    }

    #[test]
    fn literal_escapes_regex_chars() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("a"), "a.c\nabc\n").unwrap();
        assert_eq!(run(d.path(), &opts("a.c")).len(), 1);
        let mut o = opts("a.c");
        o.regex = true;
        assert_eq!(run(d.path(), &o).len(), 2);
        o.pattern = "(".into();
        assert!(run(d.path(), &o).is_empty());
    }

    #[test]
    fn skips_binary_big_nonutf8_and_ignored() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        fs::write(r.join("bin"), b"needle\0x").unwrap();
        fs::write(r.join("bad"), b"needle \xff\xfe").unwrap();
        fs::write(r.join("big"), "needle ".repeat(100)).unwrap();
        fs::create_dir(r.join("node_modules")).unwrap();
        fs::write(r.join("node_modules/n"), "needle").unwrap();
        fs::write(r.join("ok"), "needle").unwrap();
        let mut o = opts("needle");
        o.max_file_bytes = 100;
        let h = run(r, &o);
        assert_eq!(h.len(), 1);
        assert!(h[0].path.ends_with("ok"));
    }

    #[test]
    fn max_hits_and_cancel() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("a"), "x\nx\nx\nx\n").unwrap();
        let mut o = opts("x");
        o.max_hits = 3;
        assert_eq!(run(d.path(), &o).len(), 3);
        let c = AtomicBool::new(true);
        assert_eq!(grep(d.path(), &opts("x"), &c, |_| {}), 0);
        let c = AtomicBool::new(false);
        let mut seen = 0;
        grep(d.path(), &opts("x"), &c, |_| {
            seen += 1;
            c.store(true, Ordering::Relaxed);
        });
        assert_eq!(seen, 1);
    }

    #[test]
    fn empty_pattern() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("a"), "x").unwrap();
        assert!(run(d.path(), &opts("")).is_empty());
    }
}
