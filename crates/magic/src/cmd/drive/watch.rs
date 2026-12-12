//! Scheduling of `drive run` (S2/T9). Pure part: `event_of`, `next`. Plan: drive-3-plan.md T9.

use std::path::Path;

/// Backoff after a failed watcher (seconds), then interval-only.
pub const BACKOFF: u64 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sched {
    pub debounce: u64,
    pub min_gap: u64,
    pub interval: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// First pass after start.
    Start,
    /// Watcher saw a change (also: change during a run).
    Changed,
    /// Watcher timeout = the interval is up: full pass.
    Timeout,
    /// Watcher failed to run.
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Sleep `wait` seconds, then run a pass.
    Sync { wait: u64 },
    /// Sleep `BACKOFF`, then fall back to interval-only passes.
    Backoff,
}

/// `inotifywait` exit code: 0 = event, 2 = `--timeout` hit, else failure.
pub fn event_of(code: Option<i32>) -> Event {
    match code {
        Some(0) => Event::Changed,
        Some(2) => Event::Timeout,
        _ => Event::Failed,
    }
}

/// What to do after `ev`. `since_last` = seconds since the last pass ended. Events inside
/// `debounce` collapse (we wait it out, the pass sees them all); no pass sooner than `min_gap`.
pub fn next(since_last: u64, s: &Sched, ev: Event) -> Step {
    let gap = s.min_gap.saturating_sub(since_last);
    match ev {
        Event::Start => Step::Sync { wait: 0 },
        Event::Changed => Step::Sync {
            wait: s.debounce.max(gap),
        },
        Event::Timeout => Step::Sync { wait: gap },
        Event::Failed => Step::Backoff,
    }
}

/// `inotifywait` argv for `local` (the watch lasts at most `interval` seconds).
pub fn watch_args(local: &Path, interval: u64) -> Vec<String> {
    vec![
        "-q".into(),
        "-r".into(),
        "--timeout".into(),
        interval.to_string(),
        "-e".into(),
        "modify,create,delete,move".into(),
        local.display().to_string(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Sched = Sched {
        debounce: 10,
        min_gap: 60,
        interval: 900,
    };

    #[test]
    fn exit_codes() {
        assert_eq!(event_of(Some(0)), Event::Changed);
        assert_eq!(event_of(Some(2)), Event::Timeout);
        assert_eq!(event_of(Some(1)), Event::Failed);
        assert_eq!(event_of(None), Event::Failed);
    }

    #[test]
    fn step_table() {
        // (since_last, event, step)
        let t = [
            (0, Event::Start, Step::Sync { wait: 0 }),
            (1000, Event::Changed, Step::Sync { wait: 10 }),
            (55, Event::Changed, Step::Sync { wait: 10 }),
            (5, Event::Changed, Step::Sync { wait: 55 }),
            (0, Event::Changed, Step::Sync { wait: 60 }),
            (900, Event::Timeout, Step::Sync { wait: 0 }),
            (30, Event::Timeout, Step::Sync { wait: 30 }),
            (0, Event::Failed, Step::Backoff),
        ];
        for (since, ev, want) in t {
            assert_eq!(next(since, &S, ev), want, "{since} {ev:?}");
        }
    }

    #[test]
    fn argv() {
        assert_eq!(
            watch_args(Path::new("/d"), 900),
            [
                "-q",
                "-r",
                "--timeout",
                "900",
                "-e",
                "modify,create,delete,move",
                "/d"
            ]
        );
    }
}
