//! Polling engine and cursors (session B).
//!
//! Known gap: watching a channel does not see new replies inside its threads (history only lists
//! top-level messages); use thread targets (`C123:ts`) for those.
//!
//! `--exec` is at-most-once: a failing hook only warns, the cursor advances past the message.
mod cursor;
mod emit;
mod filter;

use super::types::{Message, Source, Target};
use anyhow::{Result, bail};
use clap::Args;
use std::cmp::Ordering;
use std::io::{IsTerminal, Write};
use std::sync::atomic::{AtomicBool, Ordering as AO};
use std::time::{Duration, Instant};

#[derive(Args)]
pub struct WatchArgs {
    /// channel or thread targets (`C123`, `C123:ts`)
    #[arg(required = true)]
    pub targets: Vec<String>,
    /// poll interval in seconds (default: config `interval_secs`, 60)
    #[arg(long)]
    pub interval: Option<u64>,
    /// one pass, then exit
    #[arg(long)]
    pub once: bool,
    /// on first sight of a target, emit its last N messages
    #[arg(long, default_value_t = 0)]
    pub backfill: usize,
    /// also emit bot_message messages
    #[arg(long)]
    pub include_bots: bool,
    /// run `sh -c CMD` per message (JSON on stdin; SLACK_* env)
    #[arg(long)]
    pub exec: Option<String>,
    #[command(flatten)]
    pub fmt: super::Fmt,
}

pub struct Opts {
    pub interval: Duration,
    pub once: bool,
    pub backfill: usize,
    pub include_bots: bool,
    pub exec: Option<String>,
    pub pretty: bool,
}

/// Integrator seam: build the real client and return it with our user id.
fn connect(cfg: &super::auth::Config) -> Result<(Box<dyn Source>, String)> {
    Ok((
        Box::new(super::api::Client::from_env()?),
        cfg.user_id.clone(),
    ))
}

/// Minimal parser for unit tests; the CLI uses `auth::parse_target` (aliases, permalinks).
#[cfg(test)]
fn parse_target(s: &str) -> Result<Target> {
    let (ch, ts) = match s.split_once(':') {
        Some((c, t)) => (c, Some(t)),
        None => (s, None),
    };
    let ok_ch = ch.len() > 1
        && ch.starts_with(|c: char| c.is_ascii_uppercase())
        && ch.bytes().all(|b| b.is_ascii_alphanumeric());
    if !ok_ch {
        bail!("target form needs the integrator's parser: {s}");
    }
    if let Some(t) = ts
        && filter::ts_cmp(t, "0").is_none()
    {
        bail!("invalid thread ts in target: {s}");
    }
    Ok(Target {
        channel: ch.to_string(),
        thread_ts: ts.map(str::to_string),
    })
}

static STOP: AtomicBool = AtomicBool::new(false);

/// The crate forbids `unsafe`, so no `sigaction` handler: block SIGINT/SIGTERM (the mask is
/// inherited by the waiter thread, spawned after) and `sigwait` for them in a thread that sets
/// `STOP`. Caveat: `--exec` children inherit the blocked mask.
#[cfg(unix)]
fn install_signals() {
    use nix::sys::signal::{SigSet, SigmaskHow, Signal, pthread_sigmask};
    let mut set = SigSet::empty();
    set.add(Signal::SIGINT);
    set.add(Signal::SIGTERM);
    if pthread_sigmask(SigmaskHow::SIG_BLOCK, Some(&set), None).is_err() {
        return;
    }
    std::thread::spawn(move || {
        if set.wait().is_ok() {
            STOP.store(true, AO::SeqCst);
        }
    });
}

#[cfg(not(unix))]
fn install_signals() {}

pub fn run(a: WatchArgs) -> Result<()> {
    let cfg = super::auth::config()?;
    let (src, user_id) = connect(&cfg)?;
    let targets = a
        .targets
        .iter()
        .map(|t| super::auth::parse_target(t, &cfg))
        .collect::<Result<Vec<_>>>()?;
    let pretty = match a.fmt.format.as_deref() {
        Some("pretty") => true,
        Some("jsonl") => false,
        Some(o) => bail!("unknown format {o:?} (pretty | jsonl)"),
        None => std::io::stdout().is_terminal(),
    };
    let opts = Opts {
        interval: Duration::from_secs(a.interval.unwrap_or(cfg.interval_secs)),
        once: a.once,
        backfill: a.backfill,
        include_bots: a.include_bots,
        exec: a.exec,
        pretty,
    };
    install_signals();
    let mut out = std::io::stdout();
    watch(
        src.as_ref(),
        &user_id,
        &targets,
        &opts,
        &mut out,
        &cursor::default_path()?,
        &STOP,
    )
}

fn key(t: &Target) -> String {
    match &t.thread_ts {
        Some(ts) => format!("{}:{ts}", t.channel),
        None => t.channel.clone(),
    }
}

fn newer(a: &str, b: &str) -> bool {
    filter::ts_cmp(a, b) == Some(Ordering::Greater)
}

fn max_ts(msgs: &[Message]) -> Option<&str> {
    let mut best: Option<&str> = None;
    for m in msgs {
        if best.is_none_or(|b| newer(&m.ts, b)) && filter::ts_cmp(&m.ts, "0").is_some() {
            best = Some(&m.ts);
        }
    }
    best
}

fn fetch(src: &dyn Source, t: &Target, oldest: Option<&str>, limit: usize) -> Result<Vec<Message>> {
    match &t.thread_ts {
        Some(ts) => src.replies(&t.channel, ts, oldest),
        None => src.history(&t.channel, oldest, limit),
    }
}

/// Emit filtered messages (oldest first); returns nothing, warns on per-message failures.
fn emit_batch(
    t: &Target,
    msgs: &[Message],
    user_id: &str,
    o: &Opts,
    out: &mut dyn Write,
) -> Result<()> {
    for m in msgs
        .iter()
        .filter(|m| filter::should_emit(m, user_id, o.include_bots))
    {
        let json = filter::jsonl_line(&t.channel, t.thread_ts.as_deref(), m);
        let line = if o.pretty {
            filter::pretty_line(&t.channel, t.thread_ts.as_deref(), m)
        } else {
            json.clone()
        };
        writeln!(out, "{line}")?;
        out.flush()?;
        if let Some(cmd) = &o.exec {
            let th = filter::thread_of(m, t.thread_ts.as_deref());
            if let Err(e) = emit::run_exec(cmd, &t.channel, th, m, &json) {
                eprintln!("slack watch: exec for {} {}: {e}", t.channel, m.ts);
            }
        }
    }
    Ok(())
}

fn poll_target(
    src: &dyn Source,
    t: &Target,
    user_id: &str,
    o: &Opts,
    out: &mut dyn Write,
    cur: &mut cursor::Cursors,
) -> Result<()> {
    let k = key(t);
    match cur.get(&k).map(str::to_string) {
        None => {
            let msgs = fetch(src, t, None, o.backfill.max(1))?;
            let Some(latest) = max_ts(&msgs).map(str::to_string) else {
                return Ok(()); // empty: no cursor yet, retry next poll
            };
            if o.backfill > 0 {
                let from = msgs.len().saturating_sub(o.backfill);
                emit_batch(t, &msgs[from..], user_id, o, out)?;
            }
            cur.set(&k, &latest);
            cur.save()?;
        }
        Some(c) => {
            let msgs: Vec<Message> = fetch(src, t, Some(&c), 1000)?
                .into_iter()
                .filter(|m| newer(&m.ts, &c))
                .collect();
            let Some(latest) = max_ts(&msgs).map(str::to_string) else {
                return Ok(());
            };
            emit_batch(t, &msgs, user_id, o, out)?;
            cur.set(&k, &latest);
            cur.save()?;
        }
    }
    Ok(())
}

/// The watch loop. Per-target errors warn and the loop continues.
pub fn watch(
    src: &dyn Source,
    user_id: &str,
    targets: &[Target],
    o: &Opts,
    out: &mut dyn Write,
    state_path: &std::path::Path,
    stop: &AtomicBool,
) -> Result<()> {
    let mut cur = cursor::Cursors::load(state_path)?;
    loop {
        for t in targets {
            if let Err(e) = poll_target(src, t, user_id, o, out, &mut cur) {
                eprintln!("slack watch: {}: {e:#}", key(t));
            }
            if stop.load(AO::SeqCst) {
                break;
            }
        }
        if o.once || stop.load(AO::SeqCst) {
            return Ok(());
        }
        let end = Instant::now() + o.interval;
        while Instant::now() < end && !stop.load(AO::SeqCst) {
            std::thread::sleep((end - Instant::now()).min(Duration::from_millis(500)));
        }
        if stop.load(AO::SeqCst) {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Fake {
        calls: RefCell<Vec<String>>,
        msgs: RefCell<Vec<Message>>,
        fail: bool,
    }

    impl Fake {
        fn with(msgs: Vec<Message>) -> Self {
            Self {
                msgs: RefCell::new(msgs),
                ..Default::default()
            }
        }
        fn select(&self, oldest: Option<&str>, limit: Option<usize>) -> Vec<Message> {
            let mut v: Vec<Message> = self
                .msgs
                .borrow()
                .iter()
                .filter(|m| oldest.is_none_or(|o| newer(&m.ts, o)))
                .cloned()
                .collect();
            if let Some(l) = limit {
                let from = v.len().saturating_sub(l);
                v = v.split_off(from);
            }
            v
        }
    }

    impl Source for Fake {
        fn history(&self, ch: &str, oldest: Option<&str>, limit: usize) -> Result<Vec<Message>> {
            self.calls
                .borrow_mut()
                .push(format!("history {ch} {oldest:?} {limit}"));
            if self.fail {
                bail!("boom");
            }
            Ok(self.select(oldest, if oldest.is_none() { Some(limit) } else { None }))
        }
        fn replies(&self, ch: &str, th: &str, oldest: Option<&str>) -> Result<Vec<Message>> {
            self.calls
                .borrow_mut()
                .push(format!("replies {ch} {th} {oldest:?}"));
            if self.fail {
                bail!("boom");
            }
            Ok(self.select(oldest, None))
        }
    }

    // Send/Sync are not needed: Source has no bounds.

    fn m(ts: &str, user: &str, text: &str) -> Message {
        Message {
            ts: ts.into(),
            user: Some(user.into()),
            text: text.into(),
            ..Default::default()
        }
    }

    fn opts() -> Opts {
        Opts {
            interval: Duration::from_millis(10),
            once: true,
            backfill: 0,
            include_bots: false,
            exec: None,
            pretty: false,
        }
    }

    fn chan() -> Target {
        parse_target("C1").unwrap()
    }

    fn go(src: &Fake, t: &[Target], o: &Opts, state: &std::path::Path) -> String {
        let mut out = Vec::new();
        watch(src, "U1", t, o, &mut out, state, &AtomicBool::new(false)).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn targets_parse() {
        assert_eq!(
            parse_target("C123:1.5").unwrap(),
            Target {
                channel: "C123".into(),
                thread_ts: Some("1.5".into())
            }
        );
        assert_eq!(parse_target("C123").unwrap().thread_ts, None);
        assert!(
            parse_target("#alias")
                .unwrap_err()
                .to_string()
                .contains("integrator")
        );
        assert!(parse_target("https://x.slack.com/archives/C1/p1").is_err());
        assert!(parse_target("C1:zz").is_err());
    }

    #[test]
    fn cold_start_emits_nothing_then_only_new() {
        let d = tempfile::tempdir().unwrap();
        let st = d.path().join("s.json");
        let f = Fake::with(vec![m("1.000001", "U2", "old")]);
        assert_eq!(go(&f, &[chan()], &opts(), &st), "");
        assert!(f.calls.borrow()[0].ends_with("None 1"));
        f.msgs.borrow_mut().push(m("2.000001", "U2", "new"));
        f.msgs.borrow_mut().push(m("3.000001", "U1", "mine"));
        let out = go(&f, &[chan()], &opts(), &st);
        assert_eq!(out.lines().count(), 1);
        assert!(out.contains("\"new\""));
        // cursor advanced past filtered message too
        assert_eq!(go(&f, &[chan()], &opts(), &st), "");
        let c = cursor::Cursors::load(&st).unwrap();
        assert_eq!(c.get("C1"), Some("3.000001"));
    }

    #[test]
    fn backfill_last_n_filtered() {
        let d = tempfile::tempdir().unwrap();
        let mut j = m("3.1", "U2", "join");
        j.subtype = Some("channel_join".into());
        let f = Fake::with(vec![m("1.1", "U2", "a"), m("2.1", "U2", "b"), j]);
        let o = Opts {
            backfill: 2,
            ..opts()
        };
        let out = go(&f, &[chan()], &o, &d.path().join("s.json"));
        assert_eq!(out.lines().count(), 1);
        assert!(out.contains("\"b\""));
    }

    #[test]
    fn empty_channel_stores_no_cursor() {
        let d = tempfile::tempdir().unwrap();
        let st = d.path().join("s.json");
        let f = Fake::default();
        go(&f, &[chan()], &opts(), &st);
        assert!(cursor::Cursors::load(&st).unwrap().get("C1").is_none());
    }

    #[test]
    fn broadcast_and_bots() {
        let d = tempfile::tempdir().unwrap();
        let st = d.path().join("s.json");
        let f = Fake::with(vec![m("1.1", "U2", "seed")]);
        go(&f, &[chan()], &opts(), &st);
        let mut b = m("2.1", "U2", "bc");
        b.subtype = Some("thread_broadcast".into());
        let mut bot = m("3.1", "U2", "robot");
        bot.subtype = Some("bot_message".into());
        f.msgs.borrow_mut().extend([b, bot]);
        let out = go(&f, &[chan()], &opts(), &st);
        assert_eq!(out.lines().count(), 1);
        assert!(out.contains("bc"));
    }

    #[test]
    fn thread_target_uses_replies() {
        let d = tempfile::tempdir().unwrap();
        let st = d.path().join("s.json");
        let t = parse_target("C1:1.0").unwrap();
        let f = Fake::with(vec![m("1.0", "U2", "parent")]);
        go(&f, std::slice::from_ref(&t), &opts(), &st);
        f.msgs.borrow_mut().push(m("2.0", "U2", "reply"));
        let out = go(&f, &[t], &opts(), &st);
        assert!(
            f.calls
                .borrow()
                .iter()
                .all(|c| c.starts_with("replies C1 1.0"))
        );
        let v: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
        assert_eq!(v["thread_ts"], "1.0");
        assert!(cursor::Cursors::load(&st).unwrap().get("C1:1.0").is_some());
    }

    #[test]
    fn source_error_continues() {
        let d = tempfile::tempdir().unwrap();
        let f = Fake {
            fail: true,
            ..Default::default()
        };
        let out = go(
            &f,
            &[chan(), parse_target("C2").unwrap()],
            &opts(),
            &d.path().join("s.json"),
        );
        assert_eq!(out, "");
        assert_eq!(f.calls.borrow().len(), 2);
    }

    #[test]
    fn stop_flag_ends_loop() {
        let d = tempfile::tempdir().unwrap();
        let f = Fake::default();
        let o = Opts {
            once: false,
            interval: Duration::from_secs(30),
            ..opts()
        };
        let stop = AtomicBool::new(true);
        let mut out = Vec::new();
        watch(
            &f,
            "U1",
            &[chan()],
            &o,
            &mut out,
            &d.path().join("s.json"),
            &stop,
        )
        .unwrap();
    }

    #[test]
    fn exec_gets_env_and_stdin_and_failure_advances() {
        let d = tempfile::tempdir().unwrap();
        let st = d.path().join("s.json");
        let log = d.path().join("log");
        let f = Fake::with(vec![m("1.1", "U2", "seed")]);
        go(&f, &[chan()], &opts(), &st);
        f.msgs.borrow_mut().push(m("2.1", "U3", "hello"));
        let o = Opts {
            exec: Some(format!(
                "cat >> {0}; echo \"$SLACK_CHANNEL|$SLACK_THREAD_TS|$SLACK_TS|$SLACK_USER|$SLACK_TEXT\" >> {0}; exit 3",
                log.display()
            )),
            ..opts()
        };
        go(&f, &[chan()], &o, &st);
        let s = std::fs::read_to_string(&log).unwrap();
        assert!(s.contains("\"text\":\"hello\""));
        assert!(s.contains("C1||2.1|U3|hello"));
        assert_eq!(cursor::Cursors::load(&st).unwrap().get("C1"), Some("2.1"));
    }
}
