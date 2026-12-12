//! Perf budgets (plan 1.3). Run only with `MSH_BUDGET_BIN=<release msh>` (see `scripts/msh-budget.sh`).
//! Limits are the CI limits (about 3× the targets); the measured medians are printed.
use crate::pty::Pty;
use std::time::{Duration, Instant};

/// Configured symbol; `msh❯ ` until the config is wired into the prompt (T9).
const SYMBOLS: [&str; 2] = ["%% ", "msh❯ "];
const RUNS: usize = 50;

fn bin() -> Option<String> {
    let b = std::env::var("MSH_BUDGET_BIN").ok();
    if b.is_none() {
        eprintln!("skip: MSH_BUDGET_BIN not set");
    }
    b
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.total_cmp(b));
    v[v.len() / 2]
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

struct Sess {
    p: Pty,
    sym: &'static str,
    _dir: tempfile::TempDir,
}

fn start(bin: &str) -> Option<(Sess, f64)> {
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("msh.toml");
    std::fs::write(&cfg, "[prompt]\nparts = []\nsymbol = \"%% \"\n").unwrap();
    let env = [
        ("MSH_CONFIG", cfg.to_str().unwrap()),
        ("MSH_NO_ATUIN", "1"),
        ("TERM", "xterm"),
        ("XDG_STATE_HOME", dir.path().to_str().unwrap()),
    ];
    let t = Instant::now();
    let p = Pty::spawn_cmd(bin, &[], &env, 24, 80)?;
    let sym = loop {
        if let Some(s) = SYMBOLS.iter().find(|s| p.output().contains(**s)) {
            break *s;
        }
        assert!(
            t.elapsed() < Duration::from_secs(10),
            "no prompt: {:?}",
            p.output()
        );
        std::thread::sleep(Duration::from_micros(50));
    };
    Some((Sess { p, sym, _dir: dir }, ms(t.elapsed())))
}

/// Time from `send` until the output holds `n` more prompts than before.
fn round(s: &mut Sess, line: &str, needle: &str, extra: usize) -> f64 {
    let before = s.p.output().matches(needle).count();
    let t = Instant::now();
    s.p.send(line.as_bytes());
    while s.p.output().matches(needle).count() < before + extra {
        assert!(
            t.elapsed() < Duration::from_secs(10),
            "timeout waiting for {needle:?}: {:?}",
            s.p.output()
        );
        std::thread::sleep(Duration::from_micros(50));
    }
    ms(t.elapsed())
}

fn baseline_spawn() -> f64 {
    let mut v = Vec::new();
    for _ in 0..RUNS {
        let t = Instant::now();
        let p = Pty::spawn_cmd("/bin/printf", &["%%%% "], &[], 24, 80).unwrap();
        p.expect("%% ", Duration::from_secs(10)).unwrap();
        v.push(ms(t.elapsed()));
    }
    median(&mut v)
}

#[test]
fn budget_first_prompt() {
    let Some(bin) = bin() else { return };
    let mut v = Vec::new();
    for _ in 0..RUNS {
        let Some((s, t)) = start(&bin) else { return };
        v.push(t);
        drop(s);
    }
    let (m, base) = (median(&mut v), baseline_spawn());
    println!("budget first_prompt {m:.2} ms (spawn baseline {base:.2}) limit 15 (+ baseline)");
    assert!(
        m - base < 15.0,
        "first prompt {m:.2} ms, baseline {base:.2}"
    );
}

#[test]
fn budget_prompt_lag_and_enter_exec() {
    let Some(bin) = bin() else { return };
    let Some((mut s, _)) = start(&bin) else {
        return;
    };
    // `true` is a PATH exec; the reference is the same exec from the test process.
    let mut lag = Vec::new();
    let mut base = Vec::new();
    let mut exec = Vec::new();
    let mut exec_base = Vec::new();
    for _ in 0..RUNS {
        let sym = s.sym;
        lag.push(round(&mut s, "true\r", sym, 1));
        let t = Instant::now();
        std::process::Command::new("/bin/true").status().unwrap();
        base.push(ms(t.elapsed()));
        let n = s.p.output().matches(s.sym).count();
        exec.push(round(&mut s, "printf x\r", "x\u{1b}", 1));
        // wait for the prompt after the output so rounds do not overlap
        while s.p.output().matches(s.sym).count() <= n {
            std::thread::sleep(Duration::from_micros(50));
        }
        let t = Instant::now();
        std::process::Command::new("sh")
            .args(["-c", "printf x"])
            .output()
            .unwrap();
        exec_base.push(ms(t.elapsed()));
    }
    let (l, b) = (median(&mut lag), median(&mut base));
    let (e, eb) = (median(&mut exec), median(&mut exec_base));
    println!(
        "budget prompt_lag {:.2} ms (raw {l:.2}, /bin/true {b:.2}) limit 6",
        l - b
    );
    println!(
        "budget enter_exec {:.2} ms (raw {e:.2}, sh -c {eb:.2}) limit 6",
        e - eb
    );
    assert!(l - b < 6.0, "prompt lag {l:.2} - {b:.2}");
    assert!(e - eb < 6.0, "enter->exec {e:.2} - {eb:.2}");
}

#[test]
fn budget_key_to_repaint() {
    let Some(bin) = bin() else { return };
    let Some((mut s, _)) = start(&bin) else {
        return;
    };
    // 300 bytes in one burst: msh must echo every key; mean per key.
    let keys = "a".repeat(300);
    let before = s.p.output().len();
    let t = Instant::now();
    s.p.send(keys.as_bytes());
    while s.p.output()[before..].matches('a').count() < 300 {
        assert!(t.elapsed() < Duration::from_secs(10), "timeout");
        std::thread::sleep(Duration::from_micros(50));
    }
    let per = ms(t.elapsed()) / 300.0;
    println!("budget key_repaint {per:.3} ms/key limit 1");
    assert!(per < 1.0, "{per:.3} ms per key");
}
