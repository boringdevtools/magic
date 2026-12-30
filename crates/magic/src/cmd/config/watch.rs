//! What the service waits for: a change here, the computer waking up, somebody unlocking it, the
//! network coming back, or time going by.

use super::files::Places;
use crate::cmd::common::have;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// A file, as seen by the watch with this number.
    File(u64),
    Wake,
    Lock,
    Unlock,
    Network,
}

/// A line of `gdbus monitor`, of logind or NetworkManager.
fn event(line: &str) -> Option<Event> {
    let has = |what: &str| line.contains(what);
    if has("login1.Manager.PrepareForSleep (false") {
        Some(Event::Wake)
    } else if has("login1.Session.Unlock (") || has("'LockedHint': <false>") {
        Some(Event::Unlock)
    } else if has("login1.Session.Lock (") || has("'LockedHint': <true>") {
        Some(Event::Lock)
    } else if has("NetworkManager.StateChanged (uint32 70") {
        Some(Event::Network)
    } else {
        None
    }
}

/// Follows the system in the background, for good.
pub fn follow_system(tx: &Sender<Event>) {
    if !have("gdbus") {
        eprintln!("magic config: does not notice when the computer wakes up (install glib2)");
        return;
    }
    for service in ["org.freedesktop.login1", "org.freedesktop.NetworkManager"] {
        let tx = tx.clone();
        std::thread::spawn(move || {
            loop {
                let child = Command::new("gdbus")
                    .args(["monitor", "--system", "--dest", service])
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn();
                if let Ok(mut child) = child {
                    let out = child.stdout.take().into_iter();
                    for line in out.flat_map(|o| BufReader::new(o).lines().map_while(Result::ok)) {
                        if let Some(e) = event(&line)
                            && tx.send(e).is_err()
                        {
                            return;
                        }
                    }
                    _ = child.wait();
                }
                std::thread::sleep(Duration::from_secs(30));
            }
        });
    }
}

/// `inotifywait` until the first change; it ends with this.
pub struct Files(Option<Arc<Mutex<Child>>>);

impl Files {
    pub fn watch(places: &Places, roots: &[String], number: u64, tx: &Sender<Event>) -> Files {
        let roots: Vec<_> = roots
            .iter()
            .filter_map(|r| places.to_home(r))
            // A file that is replaced is a new one: its folder tells.
            .filter(|p| p.exists())
            .collect();
        if roots.is_empty() || !have("inotifywait") {
            return Files(None);
        }
        let child = Command::new("inotifywait")
            .args(["--quiet", "--quiet", "--recursive"])
            .args(["--exclude", r"/\.git(/|$)"])
            .args([
                "--event",
                "close_write,move,create,delete,move_self,delete_self,attrib",
            ])
            .arg("--")
            .args(roots)
            .stdin(Stdio::null())
            // It says nothing, but the end of the pipe tells that it ended, without asking again and again.
            .stdout(Stdio::piped())
            .spawn();
        let Ok(mut child) = child else {
            return Files(None);
        };
        let mut end = child.stdout.take();
        let child = Arc::new(Mutex::new(child));
        let (own, tx) = (Arc::clone(&child), tx.clone());
        std::thread::spawn(move || {
            if let Some(end) = &mut end {
                _ = std::io::copy(end, &mut std::io::sink());
            }
            let status = own.lock().map(|mut c| c.wait());
            if let Ok(Ok(status)) = status
                && status.code() == Some(0)
            {
                _ = tx.send(Event::File(number));
            }
        });
        Files(Some(child))
    }

    pub fn told(&self) -> bool {
        self.0.is_some()
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        if let Some(child) = &self.0
            && let Ok(mut child) = child.lock()
        {
            _ = child.kill();
            _ = child.wait();
        }
    }
}

/// Whether another version of this program was installed since it started.
pub fn replaced() -> bool {
    let exe = std::fs::read_link("/proc/self/exe");
    exe.is_ok_and(|e| e.as_os_str().as_encoded_bytes().ends_with(b" (deleted)"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_of_gdbus() {
        for (line, e) in [
            (
                "/org/freedesktop/login1: org.freedesktop.login1.Manager.PrepareForSleep (false,)",
                Some(Event::Wake),
            ),
            (
                "/org/freedesktop/login1: org.freedesktop.login1.Manager.PrepareForSleep (true,)",
                None,
            ),
            (
                "/org/freedesktop/login1/session/_32: org.freedesktop.DBus.Properties.PropertiesChanged ('org.freedesktop.login1.Session', {'LockedHint': <false>}, @as [])",
                Some(Event::Unlock),
            ),
            (
                "/org/freedesktop/login1/session/_32: org.freedesktop.login1.Session.Lock ()",
                Some(Event::Lock),
            ),
            (
                "/org/freedesktop/NetworkManager: org.freedesktop.NetworkManager.StateChanged (uint32 70,)",
                Some(Event::Network),
            ),
            (
                "/org/freedesktop/NetworkManager: org.freedesktop.NetworkManager.StateChanged (uint32 20,)",
                None,
            ),
        ] {
            assert_eq!(event(line), e, "{line}");
        }
    }
}
