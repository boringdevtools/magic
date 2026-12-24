//! `au watch`: puts sound where the user wants it when devices come and go.

use super::pactl::{self, Dir, Snapshot};
use super::rank;
use crate::cmd::common;
use anyhow::{Context, Result, bail};
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

const QUIET: Duration = Duration::from_millis(400);
/// So long after plugging a new default is the sound server's own doing, not the user's.
const UNSETTLED: Duration = Duration::from_secs(3);

/// Volume changes and streams are none of our business.
fn matters(line: &str) -> bool {
    let Some(rest) = line.strip_prefix("Event '") else {
        return false;
    };
    let on = |what: &str| rest.contains(&format!(" on {what} #"));
    if rest.starts_with("change") {
        on("server") || on("card")
    } else {
        on("sink") || on("source") || on("card")
    }
}

fn subscribe() -> Result<Receiver<()>> {
    let mut child = Command::new("pactl")
        .arg("subscribe")
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("run pactl subscribe")?;
    let out = child.stdout.take().context("pactl subscribe")?;
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if matters(&line) && tx.send(()).is_err() {
                break;
            }
        }
        let _ = child.kill();
        let _ = child.wait();
    });
    Ok(rx)
}

fn ids(s: &Snapshot, d: Dir) -> Vec<String> {
    let mut v: Vec<String> = s.of(d).iter().map(|d| d.id.clone()).collect();
    v.sort_unstable();
    v
}

/// One direction as it was at the last look.
struct Side {
    dir: Dir,
    ids: Vec<String>,
    active: Option<String>,
    settled: Instant,
}

impl Side {
    fn new(dir: Dir) -> Self {
        Self {
            dir,
            ids: Vec::new(),
            active: None,
            settled: Instant::now(),
        }
    }

    /// Learns what the user chose with another tool, or puts the best device in use.
    fn look(&mut self, s: &Snapshot, first: bool) -> Result<()> {
        let devices = s.of(self.dir);
        let now = ids(s, self.dir);
        let active = devices.iter().find(|d| d.active);
        let plugged = !first && now != self.ids;
        // Read each time: `au` writes it.
        let mut ranks = super::ranks()?;
        let before = ranks.clone();
        let list = super::side(&mut ranks, self.dir);
        rank::meet(
            list,
            devices,
            active.map(|d| d.id.as_str()),
            plugged,
            self.dir == Dir::Out,
        );
        if plugged {
            self.settled = Instant::now() + UNSETTLED;
        }
        let changed = active.map(|d| &d.id) != self.active.as_ref();
        if let Some(d) = active
            && !first
            && !plugged
            && changed
            && Instant::now() > self.settled
        {
            rank::pick(list, devices, &d.id);
        }
        let best = rank::best(list, devices).cloned();
        if ranks != before {
            super::save(&ranks)?;
        }
        self.ids = now;
        self.active = active.map(|d| d.id.clone());
        if let Some(best) = best
            && !best.active
        {
            pactl::use_device(self.dir, &best)?;
            println!("{} {}", super::word(self.dir), best.label);
            if self.dir == Dir::Out && !first {
                common::notify("audio", &best.label);
            }
            self.active = Some(best.id);
        }
        Ok(())
    }
}

/// A headset that only changes its profile is gone for a moment; its card is not.
fn between_profiles(s: &Snapshot, out: &Side) -> Result<bool> {
    let Some(id) = &out.active else {
        return Ok(false);
    };
    let Some(mac) = id.strip_prefix("bluez_output.") else {
        return Ok(false);
    };
    if s.outputs.iter().any(|d| d.id == *id) {
        return Ok(false);
    }
    let cards = pactl::headsets(&pactl::list("cards")?);
    Ok(cards.iter().any(|h| h.id == mac && h.profile != "off"))
}

pub fn run() -> Result<()> {
    let rx = subscribe()?;
    let (mut out, mut mic) = (Side::new(Dir::Out), Side::new(Dir::In));
    let mut first = true;
    let mut patience = 0;
    loop {
        let s = pactl::snapshot()?;
        let mut again = false;
        if patience < 5 && between_profiles(&s, &out)? {
            patience += 1;
            again = true;
        } else {
            patience = 0;
            for side in [&mut out, &mut mic] {
                if let Err(e) = side.look(&s, first) {
                    eprintln!("au: {e:#}");
                }
            }
            first = false;
        }
        // The server may still change its mind after plugging: look once more when it is done.
        let unsettled = out.settled.max(mic.settled) > Instant::now();
        let wait = match (again, unsettled) {
            (true, _) => Some(Duration::from_millis(700)),
            (_, true) => Some(UNSETTLED),
            _ => None,
        };
        let gone = "the sound server went away";
        match wait {
            None => rx.recv().context(gone)?,
            Some(t) => match rx.recv_timeout(t) {
                Ok(()) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => bail!(gone),
            },
        }
        while rx.recv_timeout(QUIET).is_ok() {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_that_matter() {
        for l in [
            "Event 'new' on sink #60",
            "Event 'remove' on source #60",
            "Event 'change' on card #4",
            "Event 'change' on server #4294967295",
        ] {
            assert!(matters(l), "{l}");
        }
        for l in [
            "Event 'change' on sink #60",
            "Event 'new' on sink-input #7",
            "Event 'new' on client #7",
            "Got SIGINT, exiting.",
        ] {
            assert!(!matters(l), "{l}");
        }
    }
}
