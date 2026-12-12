//! Fallback counters file (T9).
use crate::ast::Reason;
use nix::fcntl::{Flock, FlockArg};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Short name of a fallback reason.
pub fn reason_name(r: &Reason) -> &'static str {
    match r {
        Reason::Keyword => "keyword",
        Reason::Group => "group",
        Reason::Subshell => "subshell",
        Reason::Heredoc => "heredoc",
        Reason::Arith => "arith",
        Reason::Param => "param",
        Reason::Redirect => "redirect",
        Reason::ShBuiltin => "sh-builtin",
    }
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Counts {
    pub lines: u64,
    pub fallback: u64,
    pub reasons: BTreeMap<String, u64>,
}

impl Counts {
    /// Parse `lines N`, `fallback N`, `reason:<name> N`; other lines are ignored.
    pub fn parse(text: &str) -> Counts {
        let mut c = Counts::default();
        for l in text.lines() {
            let mut it = l.split_whitespace();
            let (Some(k), Some(v), None) = (it.next(), it.next(), it.next()) else {
                continue;
            };
            let Ok(n) = v.parse::<u64>() else { continue };
            if k == "lines" {
                c.lines = n;
            } else if k == "fallback" {
                c.fallback = n;
            } else if let Some(r) = k.strip_prefix("reason:")
                && !r.is_empty()
            {
                c.reasons.insert(r.to_string(), n);
            }
        }
        c
    }

    pub fn to_text(&self) -> String {
        let mut s = format!("lines {}\nfallback {}\n", self.lines, self.fallback);
        for (k, v) in &self.reasons {
            s.push_str(&format!("reason:{k} {v}\n"));
        }
        s
    }

    pub fn add(&mut self, other: &Counts) {
        self.lines += other.lines;
        self.fallback += other.fallback;
        for (k, v) in &other.reasons {
            *self.reasons.entry(k.clone()).or_default() += v;
        }
    }

    /// One line; `Some(reason)` = it went to the fallback.
    pub fn record(&mut self, reason: Option<&str>) {
        self.lines += 1;
        if let Some(r) = reason {
            self.fallback += 1;
            *self.reasons.entry(r.to_string()).or_default() += 1;
        }
    }

    pub fn is_empty(&self) -> bool {
        self.lines == 0 && self.fallback == 0 && self.reasons.is_empty()
    }

    pub fn report(&self) -> String {
        let pct = if self.lines == 0 {
            0.0
        } else {
            self.fallback as f64 * 100.0 / self.lines as f64
        };
        let mut s = format!(
            "lines {}\nfallback {pct:.1}% ({}/{})\n",
            self.lines, self.fallback, self.lines
        );
        let mut v: Vec<(&String, &u64)> = self.reasons.iter().collect();
        v.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        for (k, n) in v.into_iter().take(5) {
            s.push_str(&format!("  {k} {n}\n"));
        }
        s
    }
}

/// `$XDG_STATE_HOME/magic/msh/stats` (else `$HOME/.local/state/...`).
pub fn path(env: &BTreeMap<String, String>) -> PathBuf {
    let base = match env.get("XDG_STATE_HOME").filter(|s| !s.is_empty()) {
        Some(x) => PathBuf::from(x),
        None => {
            PathBuf::from(env.get("HOME").map(String::as_str).unwrap_or("")).join(".local/state")
        }
    };
    base.join("magic/msh/stats")
}

fn suffixed(p: &Path, suffix: &str) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// Add `delta` to the file under an exclusive lock on `<path>.lock`.
pub fn flush(path: &Path, delta: &Counts) -> std::io::Result<()> {
    if delta.is_empty() {
        return Ok(());
    }
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(suffixed(path, ".lock"))?;
    let _guard =
        Flock::lock(lock, FlockArg::LockExclusive).map_err(|(_, e)| std::io::Error::from(e))?;
    let mut c = std::fs::read_to_string(path)
        .map(|t| Counts::parse(&t))
        .unwrap_or_default();
    c.add(delta);
    let tmp = suffixed(path, ".tmp");
    std::fs::write(&tmp, c.to_text())?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Counts {
        let mut c = Counts::default();
        for _ in 0..3 {
            c.record(None);
        }
        c.record(Some("keyword"));
        c.record(Some("heredoc"));
        c
    }

    #[test]
    fn text_round_trip() {
        let c = sample();
        let t = c.to_text();
        assert!(t.contains("lines 5\n"));
        assert!(t.contains("fallback 2\n"));
        assert!(t.contains("reason:keyword 1\n"));
        assert!(t.contains("reason:heredoc 1\n"));
        assert_eq!(Counts::parse(&t), c);
        assert_eq!(
            Counts::parse("junk\nlines x\nlines 4 5\nlines 2"),
            Counts {
                lines: 2,
                ..Default::default()
            }
        );
    }

    #[test]
    fn report_text() {
        let r = sample().report();
        assert!(r.starts_with("lines 5\nfallback 40.0% (2/5)\n"), "{r}");
        assert!(r.contains("  heredoc 1\n  keyword 1\n"));
        assert_eq!(Counts::default().report(), "lines 0\nfallback 0.0% (0/0)\n");
    }

    #[test]
    fn path_and_names() {
        let mut e = BTreeMap::new();
        e.insert("HOME".to_string(), "/h".to_string());
        assert_eq!(path(&e), PathBuf::from("/h/.local/state/magic/msh/stats"));
        e.insert("XDG_STATE_HOME".to_string(), "/s".to_string());
        assert_eq!(path(&e), PathBuf::from("/s/magic/msh/stats"));
        assert_eq!(reason_name(&Reason::ShBuiltin), "sh-builtin");
    }

    #[test]
    fn flushes_add_up() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a/b/stats");
        flush(&p, &Counts::default()).unwrap();
        assert!(!p.exists());
        flush(&p, &sample()).unwrap();
        flush(&p, &sample()).unwrap();
        let c = Counts::parse(&std::fs::read_to_string(&p).unwrap());
        assert_eq!(c.lines, 10);
        assert_eq!(c.fallback, 4);
        assert_eq!(c.reasons["keyword"], 2);
    }

    #[test]
    fn concurrent_flushes_exact() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("stats");
        let hs: Vec<_> = (0..2)
            .map(|_| {
                let p = p.clone();
                std::thread::spawn(move || {
                    for _ in 0..50 {
                        let mut c = Counts::default();
                        c.record(Some("group"));
                        flush(&p, &c).unwrap();
                    }
                })
            })
            .collect();
        for h in hs {
            h.join().unwrap();
        }
        let c = Counts::parse(&std::fs::read_to_string(&p).unwrap());
        assert_eq!((c.lines, c.fallback, c.reasons["group"]), (100, 100, 100));
    }
}
