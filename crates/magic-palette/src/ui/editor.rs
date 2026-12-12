//! Editor view, host side (T0.4 decision: no Blitz text area; `$VISUAL` / `$EDITOR` in a
//! terminal on a host-owned file, see `docs/plans/palette-4-spike.md` section 4).
//!
//! Pure state for one open editor: what the file held when last read, the change waiting for
//! its 400 ms debounce, and whether a plugin `editor.text` may overwrite the file. The process
//! and the file polling live in `shell/toplevel.rs`; the app turns [`Out`] into the protocol's
//! `editor` host messages (`changed` / `hidden`).
//! Owner: T3.3 (docs/plans/palette-3-plan.md).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// `editor.changed` debounce (protocol section 3).
pub const DEBOUNCE: Duration = Duration::from_millis(400);

/// What the session reports to the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Out {
    /// Debounced edit: send `editor{event:"changed", text}`.
    Changed(String),
    /// The editor exited: send `editor{event:"hidden", text}` (the final file text).
    Hidden(String),
}

/// Answer to a plugin `editor.text` while the editor is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Push {
    /// Same text as the file: nothing to do.
    Same,
    /// The file is unchanged since the last read: write this text.
    Write,
    /// The user changed the file since the last read: keep theirs, show this toast.
    Dropped(&'static str),
}

/// Toast when a plugin text would clobber the user's edits.
pub const KEPT_YOURS: &str = "editor: kept your edits (plugin text not applied)";

#[derive(Debug)]
pub struct Session {
    /// `<plugin>.<view>`.
    pub view: String,
    /// Window title (manifest), e.g. `kaihuman-braindump`.
    pub title: String,
    pub path: PathBuf,
    /// File text as last read or written by the host.
    seen: String,
    /// Edited text waiting for the debounce, and when it may go out.
    pending: Option<(String, Instant)>,
    /// Text of the last `changed` sent (no duplicate events).
    sent: String,
}

impl Session {
    /// `text` = what the host wrote to `path` before starting the editor.
    pub fn new(view: &str, title: &str, path: PathBuf, text: &str) -> Session {
        Session {
            view: view.into(),
            title: title.into(),
            path,
            seen: text.into(),
            pending: None,
            sent: text.into(),
        }
    }

    /// The file was read (it changed on disk) at `now`.
    pub fn on_disk(&mut self, text: String, now: Instant) {
        if text == self.seen {
            return;
        }
        self.seen = text.clone();
        self.pending = Some((text, now + DEBOUNCE));
    }

    /// Due output at `now` (call on every poll).
    pub fn poll(&mut self, now: Instant) -> Option<Out> {
        match &self.pending {
            Some((_, due)) if *due <= now => {
                let (text, _) = self.pending.take()?;
                if text == self.sent {
                    return None;
                }
                self.sent = text.clone();
                Some(Out::Changed(text))
            }
            _ => None,
        }
    }

    /// When the next [`Session::poll`] can produce something.
    pub fn deadline(&self) -> Option<Instant> {
        self.pending.as_ref().map(|(_, d)| *d)
    }

    /// The editor exited; `text` = the file as read now.
    pub fn exited(&mut self, text: String) -> Out {
        self.seen = text.clone();
        self.pending = None;
        self.sent = text.clone();
        Out::Hidden(text)
    }

    /// File text as last read or written by the host.
    pub fn seen(&self) -> &str {
        &self.seen
    }

    /// The plugin sent `editor.text` while open; `disk` = the file as read now.
    pub fn push(&mut self, text: &str, disk: &str) -> Push {
        if disk != self.seen {
            // Edited since the last read (the poll has not seen it yet).
            return Push::Dropped(KEPT_YOURS);
        }
        if text == disk {
            return Push::Same;
        }
        if self.pending.is_some() {
            return Push::Dropped(KEPT_YOURS);
        }
        self.seen = text.into();
        self.sent = text.into();
        Push::Write
    }
}

/// The file an editor view edits: `<state>/editor/<view>.md`, the view name made file-safe.
pub fn file_for(state_dir: &Path, view: &str) -> PathBuf {
    let safe: String = view
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let safe = safe.trim_start_matches('.');
    let name = if safe.is_empty() { "editor" } else { safe };
    state_dir.join("editor").join(format!("{name}.md"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(t: Instant, n: u64) -> Instant {
        t + Duration::from_millis(n)
    }

    #[test]
    fn editor_debounce_table() {
        let t = Instant::now();
        let mut s = Session::new("kaihuman.braindump", "kaihuman-braindump", "/x".into(), "a");
        // Same text as written: nothing.
        s.on_disk("a".into(), t);
        assert_eq!(s.poll(ms(t, 1000)), None);
        // Two edits 200 ms apart: one changed, 400 ms after the last.
        s.on_disk("ab".into(), t);
        s.on_disk("abc".into(), ms(t, 200));
        assert_eq!(s.deadline(), Some(ms(t, 600)));
        assert_eq!(s.poll(ms(t, 599)), None);
        assert_eq!(s.poll(ms(t, 600)), Some(Out::Changed("abc".into())));
        assert_eq!(s.poll(ms(t, 2000)), None);
        // Edit and revert inside the window: no event (equals the last sent).
        s.on_disk("abcd".into(), ms(t, 3000));
        s.on_disk("abc".into(), ms(t, 3100));
        assert_eq!(s.poll(ms(t, 4000)), None);
        // Exit flushes the final text as hidden, pending dropped.
        s.on_disk("final".into(), ms(t, 5000));
        assert_eq!(s.exited("final".into()), Out::Hidden("final".into()));
        assert_eq!(s.poll(ms(t, 9000)), None);
    }

    #[test]
    fn editor_plugin_push_table() {
        let t = Instant::now();
        let mut s = Session::new("p.v", "T", "/x".into(), "one");
        assert_eq!(s.push("one", "one"), Push::Same);
        assert_eq!(s.push("two", "one"), Push::Write);
        // After the write the file holds "two"; the poll reading it is not a user edit.
        s.on_disk("two".into(), t);
        assert_eq!(s.poll(ms(t, 1000)), None);
        // User edited on disk, poll not yet run: keep theirs.
        assert_eq!(s.push("three", "mine"), Push::Dropped(KEPT_YOURS));
        // User edit seen but still debouncing: keep theirs.
        s.on_disk("mine".into(), ms(t, 2000));
        assert_eq!(s.push("three", "mine"), Push::Dropped(KEPT_YOURS));
        assert_eq!(s.poll(ms(t, 2400)), Some(Out::Changed("mine".into())));
        assert_eq!(s.push("three", "mine"), Push::Write);
    }

    #[test]
    fn editor_file_names() {
        let d = Path::new("/s");
        assert_eq!(
            file_for(d, "kaihuman.braindump"),
            PathBuf::from("/s/editor/kaihuman.braindump.md")
        );
        assert_eq!(file_for(d, "../x/y"), PathBuf::from("/s/editor/_x_y.md"));
        assert_eq!(file_for(d, ""), PathBuf::from("/s/editor/editor.md"));
    }
}
