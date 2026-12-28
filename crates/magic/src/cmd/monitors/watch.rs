//! `mon watch`: the kernel tells (`udevadm`) when a connector changes, Hyprland when it has read
//! its config again and with that undone an arrangement.

use super::backend::Backend;
use super::layout::{self, Monitor, set_key};
use crate::cmd::common;
use anyhow::{Context, Result, bail};
use std::io::{BufRead, BufReader, Read};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

/// A dock brings its monitors one after the other, and the compositor needs time as well.
const QUIET: Duration = Duration::from_millis(800);
/// Between looks where nothing tells us.
const POLL: Duration = Duration::from_secs(2);
/// The desktop is gone after so many failed looks in a row.
const LOST: u32 = 5;
/// How often a failed arrangement is tried again.
const TRIES: u32 = 3;

/// Between tries to reach cospace, and how many until we look whether the desktop is there.
const AGAIN: Duration = Duration::from_millis(500);
const GONE: u32 = 60;

enum Event {
    Plug,
    Reload,
}

pub fn lid_closed() -> bool {
    let dir = std::fs::read_dir("/proc/acpi/button/lid");
    dir.into_iter().flatten().flatten().any(|d| {
        std::fs::read_to_string(d.path().join("state")).is_ok_and(|t| t.contains("closed"))
    })
}

/// Sends `event(line)` for every line that means something.
fn follow(
    from: impl Read + Send + 'static,
    tx: Sender<Event>,
    event: impl Fn(&str) -> Option<Event> + Send + 'static,
) {
    std::thread::spawn(move || {
        for line in BufReader::new(from).lines().map_while(Result::ok) {
            if let Some(e) = event(&line)
                && tx.send(e).is_err()
            {
                return;
            }
        }
    });
}

fn udev_event(line: &str) -> Option<Event> {
    (line.starts_with("UDEV") && line.contains("/drm/")).then_some(Event::Plug)
}

fn hypr_event(line: &str) -> Option<Event> {
    line.starts_with("configreloaded>>")
        .then_some(Event::Reload)
}

/// cospace places the monitors by its `[[output]]` rules when it starts, also on `cospace restart`,
/// where nothing is plugged. Its socket is silent for one who asks nothing, and ends with it.
fn follow_cospace(path: PathBuf, tx: Sender<Event>) {
    std::thread::spawn(move || {
        let mut away = 0;
        let mut first = true;
        loop {
            if let Ok(mut s) = UnixStream::connect(&path) {
                if !first && tx.send(Event::Reload).is_err() {
                    return;
                }
                (first, away) = (false, 0);
                let _ = std::io::copy(&mut s, &mut std::io::sink());
            } else {
                // Not there when we start: it may still be about to place them.
                first = false;
                away += 1;
                // Gone for good? A look tells.
                if away % GONE == 0 && tx.send(Event::Reload).is_err() {
                    return;
                }
            }
            std::thread::sleep(AGAIN);
        }
    });
}

/// False: nobody tells about plugging, look yourself.
fn sources(b: Backend, tx: &Sender<Event>) -> bool {
    if b == Backend::Wlr && super::backend::is_cospace() {
        let dir = std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_default();
        follow_cospace(PathBuf::from(dir).join("cospace/control.sock"), tx.clone());
    }
    if b == Backend::Hyprland {
        let var = |k| std::env::var(k).unwrap_or_default();
        let path = format!(
            "{}/hypr/{}/.socket2.sock",
            var("XDG_RUNTIME_DIR"),
            var("HYPRLAND_INSTANCE_SIGNATURE")
        );
        match UnixStream::connect(&path) {
            Ok(s) => follow(s, tx.clone(), hypr_event),
            Err(e) => eprintln!("mon: no events from Hyprland ({path}: {e})"),
        }
    }
    if std::env::var_os("MAGIC_MON_POLL").is_some() {
        return false;
    }
    let udev = Command::new("udevadm")
        .args(["monitor", "--udev", "--subsystem-match=drm"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn();
    match udev {
        Ok(mut c) => {
            if let Some(out) = c.stdout.take() {
                follow(out, tx.clone(), udev_event);
            }
            true
        }
        Err(_) => false,
    }
}

pub fn run(b: Backend) -> Result<()> {
    let (tx, rx) = channel();
    let told = sources(b, &tx);
    let mut set: Option<String> = None;
    let mut failed = 0;
    let mut event = None;
    let mut tries = 0;
    loop {
        match b.list() {
            Ok(ms) if !ms.is_empty() => {
                failed = 0;
                let key = set_key(&ms);
                let new = set.as_ref() != Some(&key);
                let plugged = new && set.is_some();
                if (new || event.is_some())
                    && let Err(e) = react(b, &ms, plugged)
                {
                    eprintln!("mon: {e:#}");
                    tries += 1;
                    if tries < TRIES {
                        std::thread::sleep(POLL);
                        continue;
                    }
                }
                tries = 0;
                set = Some(key);
            }
            // None at all for a moment, while the last one is replaced.
            Ok(_) => {}
            Err(e) => {
                failed += 1;
                if failed >= LOST {
                    return Err(e).context("the desktop does not answer any more");
                }
                std::thread::sleep(POLL);
                continue;
            }
        }
        event = wait(&rx, told)?;
    }
}

/// The next event, once it is quiet. `None`: only time passed.
fn wait(rx: &Receiver<Event>, told: bool) -> Result<Option<Event>> {
    let gone = "nothing tells about monitors any more";
    let mut event = if told {
        rx.recv().context(gone)?
    } else {
        match rx.recv_timeout(POLL) {
            Ok(e) => e,
            Err(RecvTimeoutError::Timeout) => return Ok(None),
            Err(RecvTimeoutError::Disconnected) => bail!(gone),
        }
    };
    while let Ok(e) = rx.recv_timeout(QUIET) {
        if let Event::Plug = event {
            event = e;
        }
    }
    Ok(Some(event))
}

fn react(b: Backend, ms: &[Monitor], plugged: bool) -> Result<()> {
    // Read each time: `mon` writes it.
    let mem = super::memory()?;
    let dark = !ms.iter().any(|m| m.on);
    // A set that nobody arranged is only touched when something was plugged.
    if !mem.knows(ms) && !plugged && !dark {
        return Ok(());
    }
    let Some(want) = layout::automatic(ms, &mem, lid_closed()) else {
        return Ok(());
    };
    let done = super::arrange(b, &want, &mem);
    if done.is_err() && !b.list()?.iter().any(|m| m.on) {
        b.rescue()?;
        eprintln!("mon: no monitor came on, reloaded the config of the desktop");
        return Ok(());
    }
    let got = done?;
    for l in super::lines(&got) {
        println!("{l}");
    }
    if plugged {
        let on: Vec<&str> = got
            .iter()
            .filter(|m| m.on)
            .map(|m| m.label.as_str())
            .collect();
        common::notify("monitors", &on.join(" + "));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plugging_and_reloads_count() {
        assert!(matches!(
            udev_event("UDEV  [123.4] change   /devices/pci0000:00/0000:00:02.0/drm/card1 (drm)"),
            Some(Event::Plug)
        ));
        assert!(udev_event("UDEV - the event which udev sends out").is_none());
        assert!(matches!(
            hypr_event("configreloaded>>"),
            Some(Event::Reload)
        ));
        assert!(hypr_event("monitoradded>>DP-3").is_none());
    }
}
