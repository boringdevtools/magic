//! cobra `__complete` protocol: pure `argv` / `parse`, IO `run` with a timeout (T8).
use super::Cand;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// cobra `ShellCompDirective` bit set.
#[derive(Debug, PartialEq, Clone, Copy, Default)]
pub struct Directive(pub u32);

impl Directive {
    pub fn error(self) -> bool {
        self.0 & 1 != 0
    }
    pub fn no_space(self) -> bool {
        self.0 & 2 != 0
    }
    pub fn no_file(self) -> bool {
        self.0 & 4 != 0
    }
    pub fn dirs_only(self) -> bool {
        self.0 & 16 != 0
    }
}

/// `kubectl get po` → `["__complete", "get", "po"]` (program name excluded; empty last word = `""`).
pub fn argv(words: &[String], word: &str) -> Vec<String> {
    let mut v = vec!["__complete".to_string()];
    v.extend(words.iter().skip(1).cloned());
    v.push(word.to_string());
    v
}

/// `value\tdescription` lines, then `:<directive>`; other lines (stderr noise) are skipped.
pub fn parse(out: &str) -> (Vec<Cand>, Directive) {
    let mut items = vec![];
    let mut dir = Directive::default();
    for line in out.lines() {
        if let Some(n) = line.strip_prefix(':') {
            if let Ok(n) = n.trim().parse() {
                dir = Directive(n);
            }
            continue;
        }
        if line.is_empty() {
            continue;
        }
        let (v, d) = line.split_once('\t').unwrap_or((line, ""));
        items.push(Cand {
            text: v.to_string(),
            desc: d.to_string(),
            dir: false,
        });
    }
    (items, dir)
}

/// Runs `<prog> __complete …`; `None` on spawn failure, timeout (child killed) or non-zero exit.
pub fn run(prog: &str, args: &[String], cwd: Option<&Path>, timeout: Duration) -> Option<String> {
    let mut cmd = Command::new(prog);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(c) = cwd {
        cmd.current_dir(c);
    }
    let mut child = cmd.spawn().ok()?;
    let mut so = child.stdout.take()?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut s = String::new();
        let _ = so.read_to_string(&mut s);
        let _ = tx.send(s);
    });
    let end = Instant::now() + timeout;
    let ok = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st.success(),
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(2)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let left = end.saturating_duration_since(Instant::now());
    let out = rx.recv_timeout(left.max(Duration::from_millis(50))).ok()?;
    ok.then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn w(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn argv_shapes() {
        assert_eq!(
            argv(&w(&["kubectl", "get"]), "po"),
            w(&["__complete", "get", "po"])
        );
        assert_eq!(argv(&w(&["kubectl"]), ""), w(&["__complete", ""]));
    }

    #[test]
    fn parse_out() {
        let (c, d) = parse("pods\tlist pods\npoddisruptionbudgets\n:4\n");
        assert_eq!(c.len(), 2);
        assert_eq!(
            (c[0].text.as_str(), c[0].desc.as_str()),
            ("pods", "list pods")
        );
        assert!(d.no_file() && !d.error());
        assert!(parse(":16\n").1.dirs_only());
        assert!(parse(":1\n").1.error());
    }

    fn stub(dir: &Path, body: &str) -> String {
        let p = dir.join("stub");
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p.to_string_lossy().into()
    }

    #[test]
    fn run_ok_and_timeout() {
        let d = tempfile::tempdir().unwrap();
        let s = stub(d.path(), "printf 'a\\tb\\n:0\\n'");
        let out = run(&s, &[], None, Duration::from_millis(500)).unwrap();
        assert_eq!(parse(&out).0.len(), 1);
        let s = stub(d.path(), "exec sleep 2");
        let t = Instant::now();
        assert!(run(&s, &[], None, Duration::from_millis(500)).is_none());
        assert!(t.elapsed() < Duration::from_millis(1200));
    }
}
