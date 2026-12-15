//! Pure parts of the `find` mode: exclude rules (`*` globs, simple `.gitignore` lines), the
//! folder walk that builds the name index, the name matcher, the text sniff and the line search.

use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Folder names never walked, whatever the settings say.
pub const ALWAYS_EXCLUDED: [&str; 3] = [".git", "node_modules", "target"];
/// Bytes looked at for a NUL before a file counts as binary.
const SNIFF: usize = 8 * 1024;
/// A shown matching line keeps this many characters.
pub const SNIPPET: usize = 120;

/// What the walk leaves out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rules {
    pub hidden: bool,
    /// Name globs (`*` only).
    pub exclude: Vec<String>,
}

/// `*` matches any run of characters (also none); everything else is literal. Case-sensitive,
/// like file names on Linux.
pub fn glob_match(pat: &str, name: &str) -> bool {
    let (p, n): (Vec<char>, Vec<char>) = (pat.chars().collect(), name.chars().collect());
    let (mut pi, mut ni) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while ni < n.len() {
        if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ni;
            pi += 1;
        } else if pi < p.len() && p[pi] == n[ni] {
            pi += 1;
            ni += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ni = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

/// One usable `.gitignore` line: a name glob, maybe only for folders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IgnoreLine {
    pub glob: String,
    pub dir_only: bool,
}

/// The lines of a `.gitignore` this walk understands: name globs, with an optional leading or
/// trailing `/`. Negations (`!`), `**` and patterns with a `/` inside are skipped (kept in).
pub fn parse_gitignore(text: &str) -> Vec<IgnoreLine> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim();
            if l.is_empty() || l.starts_with('#') || l.starts_with('!') || l.contains("**") {
                return None;
            }
            let dir_only = l.ends_with('/');
            let g = l.trim_end_matches('/').trim_start_matches('/');
            (!g.is_empty() && !g.contains('/')).then(|| IgnoreLine {
                glob: g.to_string(),
                dir_only,
            })
        })
        .collect()
}

/// Whether the walk skips an entry named `name`.
pub fn excluded(name: &str, dir: bool, rules: &Rules, ignore: &[IgnoreLine]) -> bool {
    (!rules.hidden && name.starts_with('.'))
        || (dir && ALWAYS_EXCLUDED.contains(&name))
        || rules.exclude.iter().any(|g| glob_match(g, name))
        || ignore
            .iter()
            .any(|l| (dir || !l.dir_only) && glob_match(&l.glob, name))
}

/// One walked file or folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: PathBuf,
    /// The path below its root, lowercased (what names are matched against).
    pub lower: String,
    /// Byte offset of the file name in `lower`.
    pub name_at: usize,
    pub dir: bool,
    pub size: u64,
}

/// Every file and folder under `roots` the rules keep, in walk order, at most `cap`; symlinked
/// folders are not followed (loops), symlinked files are kept. Names sorted per folder. `stop` is asked between folders.
pub fn walk(roots: &[PathBuf], rules: &Rules, cap: usize, stop: &dyn Fn() -> bool) -> Vec<Entry> {
    let mut out = Vec::new();
    for root in roots {
        let mut stack: Vec<(PathBuf, String, Arc<Vec<IgnoreLine>>)> =
            vec![(root.clone(), String::new(), Arc::new(Vec::new()))];
        while let Some((dir, rel, inherited)) = stack.pop() {
            if stop() || out.len() >= cap {
                return out;
            }
            let ignore = match std::fs::read_to_string(dir.join(".gitignore")) {
                Ok(t) => {
                    let mut v = (*inherited).clone();
                    v.extend(parse_gitignore(&t));
                    Arc::new(v)
                }
                Err(_) => inherited,
            };
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            let mut subdirs = Vec::new();
            let mut ents: Vec<std::fs::DirEntry> = rd.flatten().collect();
            ents.sort_by_key(|e| e.file_name());
            for e in ents {
                let Ok(name) = e.file_name().into_string() else {
                    continue; // non-UTF-8 names are left out
                };
                let Ok(kind) = e.file_type() else { continue };
                let path = e.path();
                let (is_dir, size) = if kind.is_symlink() {
                    match std::fs::metadata(&path) {
                        Ok(m) if m.is_file() => (false, m.len()),
                        _ => continue,
                    }
                } else if kind.is_dir() {
                    (true, 0)
                } else if kind.is_file() {
                    (false, e.metadata().map(|m| m.len()).unwrap_or(0))
                } else {
                    continue; // sockets, FIFOs, devices
                };
                if excluded(&name, is_dir, rules, &ignore) {
                    continue;
                }
                let r = if rel.is_empty() {
                    name.clone()
                } else {
                    format!("{rel}/{name}")
                };
                let lower = r.to_lowercase();
                let name_at = lower.rfind('/').map_or(0, |i| i + 1);
                if is_dir {
                    subdirs.push((path.clone(), r));
                }
                out.push(Entry {
                    path,
                    lower,
                    name_at,
                    dir: is_dir,
                    size,
                });
                if out.len() >= cap {
                    return out;
                }
            }
            for (p, r) in subdirs.into_iter().rev() {
                stack.push((p, r, ignore.clone()));
            }
        }
    }
    out
}

/// Lowercased whitespace-separated words of a query.
pub fn terms(query: &str) -> Vec<String> {
    query.split_whitespace().map(str::to_lowercase).collect()
}

/// Every term in the entry's path below its root; higher is better: terms in the file name,
/// a name that starts with the first term, shorter paths.
pub fn name_score(e: &Entry, terms: &[String]) -> Option<u32> {
    if terms.is_empty() {
        return None;
    }
    let name = &e.lower[e.name_at..];
    let mut score = 1000u32;
    for t in terms {
        if name.contains(t.as_str()) {
            score += 100;
        } else if !e.lower.contains(t.as_str()) {
            return None;
        }
    }
    if name.starts_with(terms[0].as_str()) {
        score += 50;
    }
    if name == terms[0] || name.split('.').next() == Some(terms[0].as_str()) {
        score += 50;
    }
    Some(score.saturating_sub(e.lower.len().min(200) as u32))
}

/// The text of a file read whole, or `None` when it looks binary: a NUL in the first 8 KiB or
/// not UTF-8.
pub fn sniff_text(bytes: &[u8]) -> Option<&str> {
    if bytes[..bytes.len().min(SNIFF)].contains(&0) {
        return None;
    }
    std::str::from_utf8(bytes).ok()
}

/// One matching line: 1-based number and a snippet around the match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineHit {
    pub line: usize,
    pub text: String,
}

/// At most `max` lines of `text` holding `needle` (already lowercased), ignoring case.
pub fn find_lines(text: &str, needle: &str, max: usize) -> Vec<LineHit> {
    let mut out = Vec::new();
    if needle.is_empty() || max == 0 {
        return out;
    }
    if needle.is_ascii() {
        // ASCII lowercasing keeps byte offsets, so one pass over the whole text.
        let lower = text.to_ascii_lowercase();
        let (mut from, mut line_no, mut counted) = (0usize, 1usize, 0usize);
        while let Some(at) = lower[from..].find(needle) {
            let at = from + at;
            line_no += lower.as_bytes()[counted..at]
                .iter()
                .filter(|b| **b == b'\n')
                .count();
            counted = at;
            let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
            let end = text[at..].find('\n').map_or(text.len(), |i| at + i);
            out.push(LineHit {
                line: line_no,
                text: snippet(&text[start..end], at - start),
            });
            if out.len() >= max {
                break;
            }
            from = end.min(text.len());
            if from >= text.len() {
                break;
            }
        }
    } else {
        for (i, l) in text.lines().enumerate() {
            let low = l.to_lowercase();
            if let Some(at) = low.find(needle) {
                // `at` is an offset into the lowercased line; good enough to place the window.
                let at = l.char_indices().map(|(b, _)| b).find(|b| *b >= at);
                out.push(LineHit {
                    line: i + 1,
                    text: snippet(l, at.unwrap_or(0)),
                });
                if out.len() >= max {
                    break;
                }
            }
        }
    }
    out
}

/// The line trimmed to [`SNIPPET`] characters around byte offset `at` (`…` where cut).
fn snippet(line: &str, at: usize) -> String {
    let line = line.trim_end_matches('\r');
    let lead = line.len() - line.trim_start().len();
    let line = line.trim();
    let at = at.saturating_sub(lead).min(line.len());
    let chars = line.chars().count();
    if chars <= SNIPPET {
        return line.to_string();
    }
    let mut b = at;
    while !line.is_char_boundary(b) {
        b -= 1;
    }
    let at_char = line[..b].chars().count();
    let start = at_char.saturating_sub(SNIPPET / 3).min(chars - SNIPPET);
    let mut s: String = line.chars().skip(start).take(SNIPPET).collect();
    if start + SNIPPET < chars {
        s.push('…');
    }
    if start > 0 {
        s.insert(0, '…');
    }
    s
}

/// `~/x` -> `<home>/x`; other paths as given.
pub fn expand(dir: &str, home: &Path) -> PathBuf {
    match dir.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None if dir == "~" => home.to_path_buf(),
        None => PathBuf::from(dir),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_glob_matches_star_only() {
        assert!(glob_match("*.log", "a.log"));
        assert!(glob_match("*.log", ".log"));
        assert!(!glob_match("*.log", "a.logs"));
        assert!(glob_match("build*", "build"));
        assert!(glob_match("a*b*c", "aXbYc"));
        assert!(!glob_match("a*b*c", "aXbY"));
        assert!(glob_match("dist", "dist"));
        assert!(!glob_match("dist", "Dist"));
        assert!(glob_match("*", "x"));
    }

    #[test]
    fn find_gitignore_keeps_simple_lines() {
        let got = parse_gitignore("# c\n\n/dist/\n*.tmp\n!keep.tmp\nsrc/gen\n**/x\ncache/\n");
        assert_eq!(
            got,
            vec![
                IgnoreLine {
                    glob: "dist".into(),
                    dir_only: true
                },
                IgnoreLine {
                    glob: "*.tmp".into(),
                    dir_only: false
                },
                IgnoreLine {
                    glob: "cache".into(),
                    dir_only: true
                },
            ]
        );
    }

    #[test]
    fn find_excluded_rules() {
        let r = Rules::default();
        let ig = parse_gitignore("out/\n*.bak");
        assert!(excluded(".git", true, &r, &[]));
        assert!(excluded(".env", false, &r, &[]), "hidden");
        assert!(excluded("node_modules", true, &r, &[]));
        assert!(excluded("target", true, &r, &[]));
        assert!(!excluded("target", false, &r, &[]), "a file named target");
        assert!(excluded("out", true, &r, &ig));
        assert!(!excluded("out", false, &r, &ig), "dir-only line");
        assert!(excluded("a.bak", false, &r, &ig));
        let shown = Rules {
            hidden: true,
            exclude: vec!["*.log".into()],
        };
        assert!(!excluded(".env", false, &shown, &[]));
        assert!(excluded(".git", true, &shown, &[]), "always");
        assert!(excluded("x.log", false, &shown, &[]));
    }

    fn tree(files: &[(&str, &[u8])]) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        for (p, c) in files {
            let f = d.path().join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, c).unwrap();
        }
        d
    }

    #[test]
    fn find_walk_applies_rules_and_gitignore() {
        let d = tree(&[
            ("notes/Plan.md", b"x"),
            ("notes/.hidden.md", b"x"),
            ("proj/.gitignore", b"build/\n*.o\n"),
            ("proj/build/out.txt", b"x"),
            ("proj/main.o", b"x"),
            ("proj/main.c", b"x"),
            ("proj/node_modules/a.js", b"x"),
            ("proj/.git/HEAD", b"x"),
            ("other/build/kept.txt", b"x"),
        ]);
        let got = walk(&[d.path().into()], &Rules::default(), 1000, &|| false);
        let mut rel: Vec<&str> = got.iter().map(|e| e.lower.as_str()).collect();
        rel.sort();
        assert_eq!(
            rel,
            [
                "notes",
                "notes/plan.md",
                "other",
                "other/build",
                "other/build/kept.txt",
                "proj",
                "proj/main.c"
            ]
        );
        let plan = got.iter().find(|e| e.lower == "notes/plan.md").unwrap();
        assert_eq!(&plan.lower[plan.name_at..], "plan.md");
        assert!(!plan.dir && plan.size == 1);
        // Cap and stop.
        assert_eq!(
            walk(&[d.path().into()], &Rules::default(), 2, &|| false).len(),
            2
        );
        assert!(walk(&[d.path().into()], &Rules::default(), 100, &|| true).is_empty());
    }

    fn entry(rel: &str) -> Entry {
        let lower = rel.to_lowercase();
        Entry {
            path: rel.into(),
            name_at: lower.rfind('/').map_or(0, |i| i + 1),
            lower,
            dir: false,
            size: 1,
        }
    }

    #[test]
    fn find_name_score_ranks_names_over_folders() {
        let t = terms("Plan");
        let name = name_score(&entry("work/plan.md"), &t).unwrap();
        let folder = name_score(&entry("plans/x.md"), &t).unwrap();
        let inside = name_score(&entry("work/myplan.md"), &t).unwrap();
        assert!(name > inside && inside > folder, "{name} {inside} {folder}");
        assert_eq!(name_score(&entry("work/x.md"), &t), None);
        // Every term must be somewhere in the path.
        let t2 = terms("work PLAN");
        assert!(name_score(&entry("work/plan.md"), &t2).is_some());
        assert!(name_score(&entry("home/plan.md"), &t2).is_none());
        assert_eq!(name_score(&entry("a"), &[]), None);
    }

    #[test]
    fn find_sniff_rejects_binary() {
        assert_eq!(sniff_text(b"hello\nworld"), Some("hello\nworld"));
        assert_eq!(sniff_text(b"a\0b"), None);
        assert_eq!(sniff_text(&[0xff, 0xfe, b'a']), None);
        assert_eq!(sniff_text("grüße".as_bytes()), Some("grüße"));
        let mut late = vec![b'a'; SNIFF + 10];
        late.push(0);
        assert!(sniff_text(&late).is_some(), "NUL after the sniff window");
    }

    #[test]
    fn find_lines_numbers_and_snippets() {
        let text = "alpha\n  Beta gamma\r\nbeta again\nnone\nBETA";
        let hits = find_lines(text, "beta", 10);
        let lines: Vec<(usize, &str)> = hits.iter().map(|h| (h.line, h.text.as_str())).collect();
        assert_eq!(lines, [(2, "Beta gamma"), (3, "beta again"), (5, "BETA")]);
        assert_eq!(find_lines(text, "beta", 1).len(), 1);
        assert!(find_lines(text, "zeta", 5).is_empty());
        // One hit per line even with two matches on it.
        assert_eq!(find_lines("ab ab\nab", "ab", 9).len(), 2);
        // Non-ASCII needle.
        let u = find_lines("x\nStraße Grüße\n", "grüße", 3);
        assert_eq!((u[0].line, u[0].text.as_str()), (2, "Straße Grüße"));
        // Long line: a window around the match.
        let long = format!("{}needle{}", "a".repeat(300), "b".repeat(300));
        let h = &find_lines(&long, "needle", 1)[0];
        assert!(h.text.contains("needle") && h.text.starts_with('…') && h.text.ends_with('…'));
        assert!(h.text.chars().count() <= SNIPPET + 2);
    }

    #[test]
    fn find_expand_home() {
        let h = Path::new("/h");
        assert_eq!(expand("~/notes", h), PathBuf::from("/h/notes"));
        assert_eq!(expand("~", h), PathBuf::from("/h"));
        assert_eq!(expand("/srv/x", h), PathBuf::from("/srv/x"));
    }
}
