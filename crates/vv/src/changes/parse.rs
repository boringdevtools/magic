//! Pure parsing of `git status --porcelain=v2 --branch -z --untracked-files=all`.

use super::repo::{Change, Kind, Status};

fn kind_of(xy: &str) -> Kind {
    if xy.contains('D') {
        Kind::Deleted
    } else if xy.contains('A') {
        Kind::Added
    } else if xy.contains('T') {
        Kind::TypeChange
    } else {
        Kind::Modified
    }
}

/// Record what porcelain's `XY` says about the index for `path`.
fn index_state(st: &mut Status, xy: &str, path: &str) {
    let mut c = xy.chars();
    if c.next().is_some_and(|x| x != '.') {
        st.staged.push(path.to_string());
        if c.next().is_some_and(|y| y != '.') {
            st.partial.push(path.to_string());
        }
    }
}

/// `op` is not part of porcelain output: it stays `None`.
pub fn parse_status(raw: &[u8]) -> Status {
    let text = String::from_utf8_lossy(raw);
    let mut st = Status::default();
    let mut fields = text.split('\0');
    while let Some(f) = fields.next() {
        if let Some(h) = f.strip_prefix("# ") {
            if let Some(o) = h.strip_prefix("branch.oid ") {
                st.oid = (o != "(initial)").then(|| o.to_string());
            } else if let Some(b) = h.strip_prefix("branch.head ") {
                st.branch = (b != "(detached)").then(|| b.to_string());
            } else if let Some(u) = h.strip_prefix("branch.upstream ") {
                st.upstream = Some(u.to_string());
            } else if let Some(ab) = h.strip_prefix("branch.ab ") {
                for p in ab.split(' ') {
                    if let Some(n) = p.strip_prefix('+') {
                        st.ahead = n.parse().unwrap_or(0);
                    } else if let Some(n) = p.strip_prefix('-') {
                        st.behind = n.parse().unwrap_or(0);
                    }
                }
            }
        } else if let Some(p) = f.strip_prefix("? ") {
            st.changes.push(Change {
                path: p.to_string(),
                kind: Kind::Untracked,
            });
        } else if let Some(r) = f.strip_prefix("1 ") {
            let mut it = r.splitn(8, ' ');
            let xy = it.next().unwrap_or("");
            if let Some(path) = it.nth(6) {
                index_state(&mut st, xy, path);
                st.changes.push(Change {
                    path: path.to_string(),
                    kind: kind_of(xy),
                });
            }
        } else if let Some(r) = f.strip_prefix("2 ") {
            let from = fields.next().unwrap_or("").to_string();
            let mut it = r.splitn(9, ' ');
            let xy = it.next().unwrap_or("");
            let score = it.nth(6).unwrap_or("");
            if let Some(path) = it.next() {
                index_state(&mut st, xy, path);
                // A copy leaves its source alone: for us the path is just new.
                let kind = if score.starts_with('C') {
                    Kind::Added
                } else {
                    Kind::Renamed { from }
                };
                st.changes.push(Change {
                    path: path.to_string(),
                    kind,
                });
            }
        } else if let Some(r) = f.strip_prefix("u ") {
            let mut it = r.splitn(10, ' ');
            if let Some(path) = it.nth(9) {
                st.changes.push(Change {
                    path: path.to_string(),
                    kind: Kind::Conflicted,
                });
            }
        }
    }
    st
}

pub fn has_conflict_markers(text: &str) -> bool {
    text.lines()
        .any(|l| l.starts_with("<<<<<<< ") || l == "=======" || l.starts_with(">>>>>>> "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(p: &str, k: Kind) -> Change {
        Change {
            path: p.into(),
            kind: k,
        }
    }

    #[test]
    fn branch_headers() {
        let s = parse_status(
            b"# branch.oid abc\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +2 -3\0",
        );
        assert_eq!(s.branch.as_deref(), Some("main"));
        assert_eq!(s.upstream.as_deref(), Some("origin/main"));
        assert_eq!((s.ahead, s.behind), (2, 3));
        assert!(s.op.is_none());
    }

    #[test]
    fn detached_and_no_upstream() {
        let s = parse_status(b"# branch.oid abc\0# branch.head (detached)\0");
        assert_eq!(s.branch, None);
        assert_eq!(s.upstream, None);
    }

    #[test]
    fn entries() {
        let raw = b"# branch.head main\0\
1 .M N... 100644 100644 100644 aaa bbb src/a b.rs\0\
1 A. N... 000000 100644 100644 000 bbb new.rs\0\
1 .D N... 100644 100644 000000 aaa bbb gone.rs\0\
1 .T N... 100644 120000 120000 aaa bbb link\0\
2 R. N... 100644 100644 100644 aaa bbb R100 to name.rs\0from name.rs\0\
u UU N... 100644 100644 100644 100644 a b c conflict.rs\0\
? dir/untracked file.txt\0\
! ignored.log\0";
        let s = parse_status(raw);
        assert_eq!(
            s.changes,
            vec![
                ch("src/a b.rs", Kind::Modified),
                ch("new.rs", Kind::Added),
                ch("gone.rs", Kind::Deleted),
                ch("link", Kind::TypeChange),
                ch(
                    "to name.rs",
                    Kind::Renamed {
                        from: "from name.rs".into()
                    }
                ),
                ch("conflict.rs", Kind::Conflicted),
                ch("dir/untracked file.txt", Kind::Untracked),
            ]
        );
    }

    #[test]
    fn oid_staged_partial() {
        assert_eq!(parse_status(b"# branch.oid (initial)\0").oid, None);
        assert_eq!(
            parse_status(b"# branch.oid abc\0").oid.as_deref(),
            Some("abc")
        );
        let s = parse_status(
            b"1 .M N... 1 1 1 a b unstaged\0\
1 M. N... 1 1 1 a b staged\0\
1 MM N... 1 1 1 a b both\0\
2 R. N... 1 1 1 a b R100 new\0old\0\
u UU N... 1 1 1 1 a b c conflict\0\
? u\0",
        );
        assert_eq!(s.staged, ["staged", "both", "new"]);
        assert_eq!(s.partial, ["both"]);
    }

    #[test]
    fn markers() {
        assert!(has_conflict_markers(
            "a\n<<<<<<< HEAD\nx\n=======\ny\n>>>>>>> o\n"
        ));
        assert!(has_conflict_markers("a\n=======\n"));
        assert!(!has_conflict_markers("a\n==== \n<<<<<<<x\n"));
        assert!(!has_conflict_markers(""));
    }
}
