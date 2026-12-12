//! T9 wiring through a pty: atuin recorder and Ctrl-R, OSC 7 and title, async git repaint; stats and
//! `--check` through plain runs.
use crate::pty::Pty;
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

const T: Duration = Duration::from_secs(10);

const ATUIN: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$LOG"
case "$1" in
uuid) echo SESSION1 ;;
history)
  if [ "$2" = start ]; then
    [ -n "$SLOW" ] && sleep 0.5
    [ -n "$FAILSTART" ] && exit 1
    echo HID
  fi ;;
search) printf '%s\n' "$PICK" >&2 ;;
esac
"#;

struct W {
    p: Pty,
    dir: tempfile::TempDir,
}

fn stub(dir: &std::path::Path, name: &str, body: &str) {
    let p = dir.join("bin").join(name);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, body).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

impl W {
    /// msh in a pty with `cfg` (prompt `msh❯ `, no parts unless `cfg` sets `[prompt]`), stubs in `bin/`.
    fn start(cfg: &str, stubs: &[(&str, &str)], env: &[(&str, &str)]) -> Option<W> {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::fs::create_dir_all(d.join("bin")).unwrap();
        for (n, b) in stubs {
            stub(d, n, b);
        }
        let cfg = if cfg.contains("[prompt]") {
            cfg.to_string()
        } else {
            format!("[prompt]\nparts = []\nsymbol = \"msh❯ \"\n{cfg}")
        };
        std::fs::write(d.join("msh.toml"), cfg).unwrap();
        let s = |p: &str| d.join(p).to_string_lossy().into_owned();
        let (cfgp, state, log) = (s("msh.toml"), s("state"), s("log"));
        let path = format!("{}:/usr/bin:/bin", s("bin"));
        let home = d.to_string_lossy().into_owned();
        let mut e = vec![
            ("MSH_CONFIG", cfgp.as_str()),
            ("TERM", "xterm"),
            ("XDG_STATE_HOME", state.as_str()),
            ("HOME", home.as_str()),
            ("LOG", log.as_str()),
            ("PATH", path.as_str()),
        ];
        e.extend_from_slice(env);
        let p = Pty::spawn(&[], &e, 24, 80)?;
        let w = W { p, dir };
        w.until(0, "❯ ");
        Some(w)
    }

    fn len(&self) -> usize {
        self.p.output().len()
    }

    #[track_caller]
    fn until(&self, from: usize, needle: &str) -> Duration {
        let start = Instant::now();
        while !self.p.output()[from..].contains(needle) {
            assert!(
                start.elapsed() < T,
                "waiting for {needle:?}; got {:?}",
                &self.p.output()[from..]
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        start.elapsed()
    }

    /// Send `b` and wait until `needle` and then a prompt appear after it.
    #[track_caller]
    fn line(&mut self, b: &str, needle: &str) -> Duration {
        let n = self.len();
        self.p.send(b.as_bytes());
        let start = Instant::now();
        loop {
            let o = self.p.output();
            if o[n..]
                .find(needle)
                .is_some_and(|i| o[n + i + needle.len()..].contains("msh❯ "))
            {
                return start.elapsed();
            }
            assert!(
                start.elapsed() < T,
                "waiting for {needle:?}; got {:?}",
                &o[n..]
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("log")).unwrap_or_default()
    }

    #[track_caller]
    fn log_until(&self, needle: &str) -> String {
        let start = Instant::now();
        loop {
            let l = self.log();
            if l.contains(needle) {
                return l;
            }
            assert!(start.elapsed() < T, "log has no {needle:?}: {l:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

#[test]
fn atuin_records_start_and_end() {
    let Some(mut w) = W::start("", &[("atuin", ATUIN)], &[]) else {
        return;
    };
    w.line("\r", "\n"); // empty Enter: no atuin call
    w.line("echo hi\r", "hi");
    let log = w.log_until("history end");
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines[0], "uuid");
    assert_eq!(lines[1], "history start -- echo hi");
    assert!(
        lines[2].starts_with("history end --exit 0 --duration=") && lines[2].ends_with(" -- HID"),
        "{log}"
    );
}

#[test]
fn atuin_slow_start_does_not_delay_prompt() {
    let Some(mut w) = W::start("", &[("atuin", ATUIN)], &[("SLOW", "1")]) else {
        return;
    };
    w.log_until("uuid");
    let d = w.line("true\r", "\n");
    eprintln!("prompt after `true` with a 500 ms atuin start: {d:?}");
    // plan: ≤ 15 ms over the normal lag in release; a debug pty run only proves it does not wait
    assert!(d < Duration::from_millis(400), "{d:?}");
}

#[test]
fn atuin_failure_disables_with_one_warning() {
    let Some(mut w) = W::start("", &[("atuin", ATUIN)], &[("FAILSTART", "1")]) else {
        return;
    };
    w.line("echo a\r", "a");
    w.until(0, "atuin disabled");
    w.line("echo b\r", "b");
    w.line("echo c\r", "c");
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(w.p.output().matches("atuin disabled").count(), 1);
    assert_eq!(w.log().matches("history start").count(), 1, "{}", w.log());
}

#[test]
fn atuin_ctrl_r_accept_and_edit() {
    let pick = [("PICK", "__atuin_accept__:echo picked")];
    let Some(mut w) = W::start("", &[("atuin", ATUIN)], &pick) else {
        return;
    };
    w.line("\x12", "picked");
    assert!(w.log_until("search").contains("search -i -- \n"));
    let Some(mut w) = W::start("", &[("atuin", ATUIN)], &[("PICK", "echo plain")]) else {
        return;
    };
    let n = w.len();
    w.p.send(b"\x12");
    w.until(n, "echo plain");
    assert!(!w.p.output()[n..].contains("\nplain"));
    w.line("\r", "plain");
}

#[test]
fn atuin_off_makes_no_call() {
    for (cfg, env) in [
        ("[history]\natuin = \"off\"\n", vec![]),
        ("", vec![("MSH_NO_ATUIN", "1")]),
    ] {
        let Some(mut w) = W::start(cfg, &[("atuin", ATUIN)], &env) else {
            return;
        };
        w.line("echo x\r", "x");
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(w.log(), "", "{cfg}");
    }
}

#[test]
fn term_osc7_and_title() {
    let no = [("MSH_NO_ATUIN", "1")];
    let Some(mut w) = W::start("", &[], &no) else {
        return;
    };
    let dir = w.dir.path().join("a b");
    std::fs::create_dir(&dir).unwrap();
    let host = nix::unistd::gethostname().unwrap();
    let enc = dir.to_str().unwrap().replace(' ', "%20");
    let n = w.len();
    w.line(&format!("cd '{}'\r", dir.display()), "\n");
    let osc = format!("\x1b]7;file://{}{enc}\x1b\\", host.to_string_lossy());
    w.until(n, &osc);
    w.until(n, "\x1b]2;msh: ~/a b\x1b\\");
    let n = w.len();
    w.line("sleep 0\r", "\n");
    w.until(n, "\x1b]2;sleep\x1b\\");

    let off = "[term]\ntitle = false\nosc7 = false\n";
    let Some(mut w) = W::start(off, &[], &no) else {
        return;
    };
    w.line("cd /tmp\r", "\n");
    assert!(!w.p.output().contains("\x1b]7;") && !w.p.output().contains("\x1b]2;"));
}

const GIT_CFG: &str = "[prompt]\nparts = [\"git\"]\nsymbol = \"msh❯ \"\ngit_timeout_ms = 1000\n\
[prompt.style]\ngit = \"\"\n";

/// Stub git: answers after 300 ms; the n-th call reports n untracked files.
const GIT: &str = r#"#!/bin/sh
n=$(cat "$LOG.n" 2>/dev/null || echo 0); n=$((n+1)); echo $n > "$LOG.n"
sleep 0.3
echo '# branch.head feat/x'
i=0; while [ $i -lt $n ]; do echo "? f$i"; i=$((i+1)); done
"#;

#[test]
fn git_counts_repaint_async_and_stale_ignored() {
    let no = [("MSH_NO_ATUIN", "1")];
    let Some(mut w) = W::start(GIT_CFG, &[("git", GIT)], &no) else {
        return;
    };
    let repo = w.dir.path().join("r");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/feat/x\n").unwrap();
    // msh starts in the test's cwd (maybe a repo): leave it, let its git call finish, reset the counter
    w.line(&format!("cd {}\r", w.dir.path().display()), "\n");
    std::thread::sleep(Duration::from_millis(500));
    let _ = std::fs::remove_file(w.dir.path().join("log.n"));
    // first repo prompt: answered (?1) while typed text stays on the symbol row
    let n = w.len();
    w.p.send(format!("cd {}\r", repo.display()).as_bytes());
    w.until(n, "feat/x");
    w.p.send(b"abc");
    w.until(n, "feat/x ?1");
    let rows = {
        let start = Instant::now();
        loop {
            let rows = w.p.screen().rows();
            if rows.iter().any(|r| r == "feat/x ?1") && rows.iter().any(|r| r == "msh❯ abc") {
                break rows;
            }
            assert!(start.elapsed() < T, "{rows:#?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    assert!(rows.iter().any(|r| r == "msh❯ abc"));
    // Enter before the answer: generation 3's (?2) answer is stale at generation 4 (?3 shown)
    w.p.send(b"\x15\r");
    std::thread::sleep(Duration::from_millis(50));
    let n = w.len();
    w.p.send(b"\r");
    w.until(n, "feat/x ?3");
    assert!(
        !w.p.output()[n..].contains("x ?2"),
        "{:?}",
        &w.p.output()[n..]
    );
}

// ---- plain runs: stats, --check

fn msh_in(dir: &std::path::Path, args: &[&str], stdin: &str) -> (String, String, i32) {
    use std::io::Write;
    let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_msh"));
    c.args(args)
        .current_dir(dir)
        .env("HOME", dir)
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("MSH_CONFIG", dir.join("msh.toml"))
        .env("MSH_NO_ATUIN", "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut ch = c.spawn().unwrap();
    ch.stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    let o = ch.wait_with_output().unwrap();
    let s = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (s(&o.stdout), s(&o.stderr), o.status.code().unwrap_or(-1))
}

#[test]
fn stats_counts_lines_and_reasons() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("msh.toml"), "").unwrap();
    let script = "true\necho a\n\nls >/dev/null\nfor x in 1; do :; done\ncat <<EOF\nhi\nEOF\n";
    let (_, err, code) = msh_in(d.path(), &[], script);
    assert_eq!(code, 0, "{err}");
    let f = d.path().join("state/magic/msh/stats");
    let text = std::fs::read_to_string(&f).unwrap();
    for l in [
        "lines 5",
        "fallback 2",
        "reason:keyword 1",
        "reason:heredoc 1",
    ] {
        assert!(text.lines().any(|x| x == l), "{l} in {text}");
    }
    let (out, ..) = msh_in(d.path(), &["--stats"], "");
    assert!(out.contains("fallback 40.0% (2/5)"), "{out}");
    // a second shell adds to the same file
    msh_in(d.path(), &[], "true\n");
    let text = std::fs::read_to_string(&f).unwrap();
    assert!(text.lines().any(|x| x == "lines 6"), "{text}");
}

#[test]
fn check_example_and_bad_alias() {
    let d = tempfile::tempdir().unwrap();
    let example = concat!(env!("CARGO_MANIFEST_DIR"), "/msh.example.toml");
    std::fs::copy(example, d.path().join("msh.toml")).unwrap();
    let (_, err, code) = msh_in(d.path(), &["--check"], "");
    assert_eq!(code, 0, "{err}");
    std::fs::write(d.path().join("msh.toml"), "[alias]\nbad = '| x'\n").unwrap();
    let (_, err, code) = msh_in(d.path(), &["--check"], "");
    assert_eq!(code, 1);
    assert!(err.contains("alias bad"), "{err}");
}

/// Done criterion: the full example config in a pty shows the prompt, a completion menu and a
/// history suggestion.
#[test]
fn example_config_prompt_menu_suggestion() {
    let example = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/msh.example.toml"));
    let Some(mut w) = W::start(&example.unwrap(), &[], &[("MSH_NO_ATUIN", "1")]) else {
        return;
    };
    let n = w.len();
    w.p.send(b"echo hello world\r");
    w.until(n, "hello world\r\n");
    w.until(n, "❯ ");
    let n = w.len();
    w.p.send(b"echo h");
    w.until(n, "ello world"); // suggestion from history
    w.p.send(b"\x15ls src/");
    let n = w.len();
    w.p.send(b"\t");
    w.until(n, "src/ast.rs"); // menu below the line
    let rows = w.p.screen().rows();
    assert!(rows.iter().any(|r| r.contains("crates/msh")), "{rows:#?}"); // dir part
}
