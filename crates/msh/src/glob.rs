//! `matches(pat, name)`, `expand(pat, read_dir)` with an injectable dir reader (T4).
//! D3: no match -> pattern passed literally; bytewise sorted; leading `.` matched only literally;
//! no `**`, no `{a,b}`. A backslash escapes the next pattern char.

fn unescape(pat: &str) -> String {
    let mut out = String::new();
    let mut it = pat.chars();
    while let Some(c) = it.next() {
        if c == '\\'
            && let Some(n) = it.next()
        {
            out.push(n);
            continue;
        }
        out.push(c);
    }
    out
}

fn has_meta(seg: &str) -> bool {
    let mut it = seg.chars();
    while let Some(c) = it.next() {
        match c {
            '\\' => {
                it.next();
            }
            '*' | '?' | '[' => return true,
            _ => {}
        }
    }
    false
}

/// Match one path segment. A leading `.` in `name` needs a literal `.` in `pat`.
pub fn matches(pat: &str, name: &str) -> bool {
    if name.starts_with('.') && !(pat.starts_with('.') || pat.starts_with("\\.")) {
        return false;
    }
    let p: Vec<char> = pat.chars().collect();
    let n: Vec<char> = name.chars().collect();
    fnmatch(&p, &n)
}

fn fnmatch(p: &[char], n: &[char]) -> bool {
    let Some(&c) = p.first() else {
        return n.is_empty();
    };
    match c {
        '*' => {
            let rest = &p[1..];
            (0..=n.len()).any(|i| fnmatch(rest, &n[i..]))
        }
        '?' => !n.is_empty() && fnmatch(&p[1..], &n[1..]),
        '[' => match class(p) {
            Some((len, set, neg)) => {
                !n.is_empty() && set.contains(n[0]) != neg && fnmatch(&p[len..], &n[1..])
            }
            None => !n.is_empty() && n[0] == '[' && fnmatch(&p[1..], &n[1..]),
        },
        '\\' if p.len() > 1 => !n.is_empty() && n[0] == p[1] && fnmatch(&p[2..], &n[1..]),
        _ => !n.is_empty() && n[0] == c && fnmatch(&p[1..], &n[1..]),
    }
}

struct Set(Vec<(char, char)>);
impl Set {
    fn contains(&self, c: char) -> bool {
        self.0.iter().any(|&(a, b)| a <= c && c <= b)
    }
}

/// Parse `[...]` at `p[0]`: (consumed len, set, negated); None when unterminated.
fn class(p: &[char]) -> Option<(usize, Set, bool)> {
    let mut i = 1;
    let neg = matches!(p.get(i), Some('!' | '^'));
    if neg {
        i += 1;
    }
    let mut ranges = Vec::new();
    let mut first = true;
    loop {
        let c = *p.get(i)?;
        if c == ']' && !first {
            return Some((i + 1, Set(ranges), neg));
        }
        first = false;
        let lo = if c == '\\' {
            i += 1;
            *p.get(i)?
        } else {
            c
        };
        i += 1;
        if p.get(i) == Some(&'-') && p.get(i + 1).is_some_and(|&x| x != ']') {
            let hi = p[i + 1];
            ranges.push((lo, hi));
            i += 2;
        } else {
            ranges.push((lo, lo));
        }
    }
}

fn join(base: &str, name: &str) -> String {
    if base.is_empty() {
        name.to_string()
    } else if base.ends_with('/') {
        format!("{base}{name}")
    } else {
        format!("{base}/{name}")
    }
}

/// Expand `pat` (`/`-separated, `\` escapes). `read_dir(dir)` lists entry names (no `.`/`..`).
pub fn expand(pat: &str, read_dir: &dyn Fn(&str) -> Vec<String>) -> Vec<String> {
    let mut paths = vec![if pat.starts_with('/') {
        "/".to_string()
    } else {
        String::new()
    }];
    let segs: Vec<&str> = pat.split('/').filter(|s| !s.is_empty()).collect();
    for (k, seg) in segs.iter().enumerate() {
        let last = k + 1 == segs.len();
        let mut next = Vec::new();
        for base in &paths {
            let dir = if base.is_empty() { "." } else { base.as_str() };
            if has_meta(seg) {
                for name in read_dir(dir) {
                    if matches(seg, &name) {
                        next.push(join(base, &name));
                    }
                }
            } else {
                let lit = unescape(seg);
                let ok = !last || lit == "." || lit == ".." || read_dir(dir).contains(&lit);
                if ok {
                    next.push(join(base, &lit));
                }
            }
        }
        paths = next;
        if paths.is_empty() {
            break;
        }
    }
    if paths.is_empty() || segs.is_empty() {
        return vec![unescape(pat)];
    }
    paths.sort();
    paths.dedup();
    paths
}

/// `read_dir` backed by the file system.
pub fn fs_read_dir(dir: &str) -> Vec<String> {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok()?.file_name().into_string().ok())
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tmp_files(files: &[&str]) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        for f in files {
            let p = d.path().join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "").unwrap();
        }
        d
    }

    fn ex(d: &tempfile::TempDir, pat: &str) -> Vec<String> {
        let root = d.path().to_str().unwrap().to_string();
        let rd = move |dir: &str| fs_read_dir(&join(&root, dir.trim_start_matches("./")));
        // relative patterns: prefix with the tempdir through the reader
        expand(pat, &|dir| {
            if dir == "." { rd("") } else { rd(dir) }
        })
    }

    #[test]
    fn star_skips_dotfiles() {
        let d = tmp_files(&["a.rs", "b.rs", ".h.rs"]);
        assert_eq!(ex(&d, "*.rs"), ["a.rs", "b.rs"]);
        assert_eq!(ex(&d, ".*.rs"), [".h.rs"]);
    }

    #[test]
    fn class_and_question() {
        let d = tmp_files(&["a.rs", "b.rs", "c.rs", "ab.rs"]);
        assert_eq!(ex(&d, "[ab].rs"), ["a.rs", "b.rs"]);
        assert_eq!(ex(&d, "?.rs"), ["a.rs", "b.rs", "c.rs"]);
        assert_eq!(ex(&d, "[!a].rs"), ["b.rs", "c.rs"]);
        assert_eq!(ex(&d, "[a-b].rs"), ["a.rs", "b.rs"]);
    }

    #[test]
    fn no_match_is_literal() {
        let d = tmp_files(&["a.rs"]);
        assert_eq!(ex(&d, "x*"), ["x*"]);
    }

    #[test]
    fn one_dir_level() {
        let d = tmp_files(&["src/a.rs", "src/b.rs", "src/.c.rs", "top.rs"]);
        assert_eq!(ex(&d, "src/*.rs"), ["src/a.rs", "src/b.rs"]);
        assert_eq!(ex(&d, "*/a.rs"), ["src/a.rs"]);
    }

    #[test]
    fn escaped_is_literal() {
        let d = tmp_files(&["a.rs", "*.rs"]);
        assert_eq!(ex(&d, "\\*.rs"), ["*.rs"]);
        assert!(!matches("\\*", "x"));
    }

    #[test]
    fn matches_unit() {
        assert!(matches("a*c", "abbc"));
        assert!(!matches("a*c", "abbd"));
        assert!(matches("[", "["));
        assert!(!matches("*", ".x"));
        assert!(matches("*", "x"));
    }
}
