//! Session state files in `$XDG_RUNTIME_DIR/share-sessions/<pid>.session`.

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub pid: u32,
    pub url: String,
    pub source: String,
    pub started: u64,
}

impl Session {
    pub fn encode(&self) -> String {
        format!(
            "pid={}\nurl={}\nsource={}\nstarted={}\n",
            self.pid,
            self.url,
            self.source.replace('\n', " "),
            self.started
        )
    }

    pub fn decode(s: &str) -> Option<Self> {
        let get = |k: &str| {
            s.lines()
                .find_map(|l| l.strip_prefix(k)?.strip_prefix('='))
                .map(str::to_string)
        };
        Some(Self {
            pid: get("pid")?.parse().ok()?,
            url: get("url")?,
            source: get("source").unwrap_or_default(),
            started: get("started").and_then(|v| v.parse().ok()).unwrap_or(0),
        })
    }
}

pub fn dir() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        Some(d) => PathBuf::from(d).join("share-sessions"),
        None => {
            let user = std::env::var("USER")
                .or_else(|_| std::env::var("USERNAME"))
                .unwrap_or_else(|_| "user".into());
            std::env::temp_dir().join(format!("share-sessions-{user}"))
        }
    }
}

pub fn write(dir: &Path, s: &Session) -> Result<PathBuf> {
    std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    let p = dir.join(format!("{}.session", s.pid));
    std::fs::write(&p, s.encode()).with_context(|| format!("write {}", p.display()))?;
    Ok(p)
}

/// Read sessions; files whose process is gone (per `alive`) are removed.
pub fn list(dir: &Path, alive: impl Fn(u32) -> bool) -> Vec<Session> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().is_none_or(|x| x != "session") {
            continue;
        }
        match std::fs::read_to_string(&p)
            .ok()
            .and_then(|t| Session::decode(&t))
        {
            Some(s) if alive(s.pid) => out.push(s),
            _ => {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
    out.sort_by_key(|s| s.pid);
    out
}

pub fn remove(dir: &Path, pid: u32) {
    let _ = std::fs::remove_file(dir.join(format!("{pid}.session")));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(pid: u32) -> Session {
        Session {
            pid,
            url: format!("http://127.0.0.1:1/?k={pid}"),
            source: "window: a\nb".into(),
            started: 5,
        }
    }

    #[test]
    fn roundtrip() {
        let d = s(7).decode_roundtrip();
        assert_eq!(d.pid, 7);
        assert_eq!(d.source, "window: a b");
        assert!(Session::decode("url=x").is_none());
    }

    impl Session {
        fn decode_roundtrip(&self) -> Session {
            Session::decode(&self.encode()).unwrap()
        }
    }

    #[test]
    fn list_prunes_dead() {
        let d = std::env::temp_dir().join(format!("share-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        write(&d, &s(1)).unwrap();
        write(&d, &s(2)).unwrap();
        std::fs::write(d.join("junk.session"), "garbage").unwrap();
        std::fs::write(d.join("other.txt"), "keep").unwrap();
        let got = list(&d, |pid| pid == 2);
        assert_eq!(got.iter().map(|s| s.pid).collect::<Vec<_>>(), vec![2]);
        assert!(!d.join("1.session").exists());
        assert!(!d.join("junk.session").exists());
        assert!(d.join("other.txt").exists());
        remove(&d, 2);
        assert!(list(&d, |_| true).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }
}
