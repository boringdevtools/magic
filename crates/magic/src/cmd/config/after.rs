//! What has to happen so that programs that run use files that a sync has written.

use super::check::cospace;
use super::files::Places;
use crate::cmd::common;
use std::collections::BTreeSet;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct After {
    /// cospace reads its config again, and makes what follows from the theme.
    pub cospace: bool,
    /// Commands that need the desktop around them.
    pub desktop: BTreeSet<&'static str>,
    /// Arguments of `systemctl --user`.
    units: BTreeSet<&'static [&'static str]>,
    /// For the user, who has to do something.
    pub tell: BTreeSet<&'static str>,
}

/// `quit` answers before the daemon is gone.
const PALETTE: &str = "magic palette quit; sleep 2; exec magic-palette daemon";
const MONITORS: &str = "magic monitors auto";
const LOGIN: &str = "a part of the new settings starts to count at the next login";
const APPS: &str = "the list of web apps is new. Run: magic app sync";

fn autostart(bytes: Option<&[u8]>) -> Option<toml::Value> {
    let text = std::str::from_utf8(bytes?).ok()?;
    text.parse::<toml::Table>().ok()?.remove("autostart")
}

impl After {
    /// `old` and `new` are the file before and after; `None` if there is none.
    pub fn add(&mut self, name: &str, old: Option<&[u8]>, new: Option<&[u8]>) {
        self.cospace |= name.starts_with("config/cospace/");
        match name {
            "config/cospace/env" | "config/cospace/hypridle.conf" => _ = self.tell.insert(LOGIN),
            "config/magic/apps.toml" => _ = self.tell.insert(APPS),
            "config/magic/palette/palette.toml" => _ = self.desktop.insert(PALETTE),
            "state/magic/monitors.json" => _ = self.desktop.insert(MONITORS),
            "config/magic/sync.toml" => {
                self.units.insert(&["try-restart", "magic-sync@*.service"]);
            }
            "config/magic/drive.toml" => {
                self.units.insert(&["try-restart", "magic-drive@*.service"]);
            }
            "config/magic/drop.toml" => {
                self.units.insert(&["try-restart", "magic-drop.service"]);
            }
            _ if name.starts_with("config/systemd/user/") => {
                self.units.insert(&["daemon-reload"]);
            }
            _ if name.starts_with("config/cospace/")
                && name.ends_with(".toml")
                && autostart(old) != autostart(new) =>
            {
                self.tell.insert(LOGIN);
            }
            _ => {}
        }
    }

    pub fn join(&mut self, other: After) {
        self.cospace |= other.cospace;
        self.desktop.extend(other.desktop);
        self.units.extend(other.units);
        self.tell.extend(other.tell);
    }

    /// Does it. What is left needs a desktop, and none runs yet: it may be about to start, with the
    /// files of before.
    pub fn run(mut self, places: &Places) -> After {
        for args in std::mem::take(&mut self.units) {
            if common::have("systemctl") {
                _ = common::systemctl(args);
            }
        }
        let Some(program) = cospace(places) else {
            return After::default();
        };
        if self.cospace {
            quiet(&program, &["theme", "refresh"]);
            quiet(&program, &["ctl", "reload"]);
        }
        if !desktop_runs() {
            return self;
        }
        for command in &self.desktop {
            if *command != PALETTE || runs("magic/palette.sock") {
                quiet(&program, &["ctl", "spawn", command]);
            }
        }
        After::default()
    }

    pub fn waits(&self) -> bool {
        self.cospace || !self.desktop.is_empty()
    }
}

fn runs(socket: &str) -> bool {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    dir.is_some_and(|d| UnixStream::connect(d.join(socket)).is_ok())
}

pub fn desktop_runs() -> bool {
    runs("cospace/control.sock")
}

fn quiet(program: &Path, args: &[&str]) {
    _ = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_follows_from_a_file() {
        let after = |name: &str, old: &str, new: &str| {
            let mut a = After::default();
            a.add(name, Some(old.as_bytes()), Some(new.as_bytes()));
            a
        };
        let a = after(
            "config/cospace/desktop.toml",
            "autostart = [\"a\"]\n",
            "x = 1\n",
        );
        assert!(a.cospace && a.tell.contains(LOGIN));
        let a = after("config/cospace/desktop.toml", "x = 1\n", "x = 2\n");
        assert!(a.cospace && a.tell.is_empty() && a.waits());
        let a = after("config/magic/palette/palette.toml", "", "x = 2\n");
        assert!(!a.cospace && a.desktop.contains(PALETTE));
        assert_eq!(after("home/.zshrc", "", "x"), After::default());
    }
}
