//! The braindump editor view as a state machine. Port of REF `palette/braindump-window.ts`.
//!
//! The host runs the editor (`$EDITOR` fallback, palette-4-spike section 4) and sends `editor`
//! events; this module decides what to save, when to sync and what the status line says, and
//! answers through a [`Port`]. Time is injected (`now` on every call), timers are deadlines
//! checked on every event and on `tick` (30 s): idle sync 30 s after the last change, at least
//! every 120 s while typing goes on, retry 60 s after a failed sync, one sync at start. Saving is
//! immediate on `changed` (the host already debounces it by 400 ms).

use palette_core::proto::Item;

use super::store::{Braindump, suggested_filename};
use crate::formats::braindumps::braindump_title;
use crate::formats::ideas::{IdeaEdit, NewIdea, new_idea};

pub const SAVE_DELAY_MS: u64 = 400;
pub const IDLE_SYNC_MS: u64 = 30_000;
pub const MAX_UNSYNCED_MS: u64 = 120_000;
pub const RETRY_MS: u64 = 60_000;
/// `IDEA_AUTHOR`.
pub const IDEA_AUTHOR: &str = "human";
/// The view id (`[[view]] id` in the manifest).
pub const VIEW: &str = "braindump";

/// What the editor shows; `None` fields are left as they are.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    pub text: Option<String>,
    pub status: Option<String>,
    pub title: Option<String>,
    pub list: Option<Vec<Item>>,
}

/// What the editor asks of the world around it (store, GitHub, host effects).
pub trait Port {
    /// `SAVE_BRAINDUMP`: the id, or `None` when empty text deleted it.
    fn save(&mut self, id: Option<&str>, text: &str, now: u64) -> Result<Option<String>, String>;
    /// `SYNC_BRAINDUMPS`: syncs and lists.
    fn sync(&mut self, now: u64) -> Result<Vec<Braindump>, String>;
    /// `LIST_BRAINDUMPS`.
    fn list(&mut self) -> Vec<Braindump>;
    /// `SAVE_IDEA` (create-only).
    fn save_idea(&mut self, path: &str, content: &str) -> Result<(), String>;
    fn copy(&mut self, text: &str);
    fn hide(&mut self);
    /// Save-as: the saved path, `None` when cancelled.
    fn save_file(&mut self, suggested: &str, text: &str) -> Result<Option<String>, String>;
    /// Sends an `editor` message to the host.
    fn show(&mut self, shown: Shown);
}

/// `2026-09-23 10:30` in local time (`formatStamp`).
pub fn format_stamp(ms: u64) -> String {
    jiff::Timestamp::from_millisecond(ms as i64)
        .map(|t| {
            t.to_zoned(jiff::tz::TimeZone::system())
                .strftime("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

fn time(ms: u64) -> String {
    format_stamp(ms).get(11..).unwrap_or_default().to_string()
}

pub fn plural(count: usize, one: &str) -> String {
    format!("{count} {one}{}", if count == 1 { "" } else { "s" })
}

/// An idea's title from a braindump: its first line, without a heading's `#`s.
pub fn idea_title_of(text: &str) -> String {
    text.split('\n')
        .map(|l| l.trim_start().trim_start_matches('#').trim())
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .to_string()
}

/// `dump.subtitle`: `<stamp> · N lines[ · not synced yet]`.
pub fn subtitle(dump: &Braindump) -> String {
    format!(
        "{} · {}{}",
        format_stamp(dump.updated_at),
        plural(dump.text.split('\n').count(), "line"),
        if dump.synced {
            ""
        } else {
            " · not synced yet"
        }
    )
}

/// The switcher rows (`list`): ids are plain braindump ids, `pick` sends one back.
pub fn list_items(dumps: &[Braindump]) -> Vec<Item> {
    dumps
        .iter()
        .map(|d| {
            let mut it = Item::new(d.id.clone(), braindump_title(&d.text));
            it.subtitle = Some(subtitle(d));
            it
        })
        .collect()
}

/// Writes a new idea from a braindump (`title` = its first line, all of `text` = the idea's
/// braindump, author `human`), create-only. Answers the slug.
pub fn make_idea(
    port: &mut dyn Port,
    text: &str,
    title: String,
    now: u64,
) -> Result<String, String> {
    let t = jiff::Timestamp::from_millisecond(now as i64).map_err(|e| e.to_string())?;
    let edit = IdeaEdit {
        now: t.to_zoned(jiff::tz::TimeZone::system()),
        author: IDEA_AUTHOR.into(),
    };
    let input = NewIdea {
        title,
        braindump: Some(text.to_string()),
        note: Some("Promoted from a braindump.".into()),
        ..NewIdea::default()
    };
    let idea = new_idea(&input, &edit).map_err(|e| e.to_string())?;
    port.save_idea(&idea.path, &idea.content)?;
    Ok(idea.slug.as_str().to_string())
}

/// The editor's state.
#[derive(Debug, Default)]
pub struct Window {
    /// The braindump showing; its id arrives with its first save.
    pub current: Option<String>,
    /// The text as the editor last reported it.
    pub text: String,
    /// What the last save wrote for `current`; `None` after a failed save.
    saved: Option<String>,
    unsynced_since: Option<u64>,
    idle_due: Option<u64>,
    retry_due: Option<u64>,
    pub status: String,
    started: bool,
}

impl Window {
    pub fn new() -> Self {
        Window {
            saved: Some(String::new()),
            ..Window::default()
        }
    }

    fn title(&self) -> String {
        if self.text.trim().is_empty() {
            "New braindump".into()
        } else {
            braindump_title(&self.text)
        }
    }

    fn set_status(&mut self, s: impl Into<String>) {
        self.status = s.into();
    }

    fn emit(&self, port: &mut dyn Port, text: bool) {
        port.show(Shown {
            text: text.then(|| self.text.clone()),
            status: Some(self.status.clone()),
            title: Some(self.title()),
            list: None,
        });
    }

    /// One sync for anything an earlier session left; the first event of any kind starts it.
    fn ensure_started(&mut self, port: &mut dyn Port, now: u64) {
        if !self.started {
            self.started = true;
            self.sync(port, now);
        }
    }

    fn save(&mut self, port: &mut dyn Port, now: u64) {
        if self.saved.as_deref() == Some(self.text.as_str()) {
            return;
        }
        self.saved = Some(self.text.clone());
        match port.save(self.current.as_deref(), &self.text, now) {
            Ok(id) => {
                // Empty text deleted it; typing again starts a new one.
                self.current = id;
                self.set_status("saved here");
            }
            Err(e) => {
                self.saved = None;
                self.set_status(format!("not saved — {e}"));
            }
        }
    }

    fn sync(&mut self, port: &mut dyn Port, now: u64) -> bool {
        self.idle_due = None;
        self.retry_due = None;
        self.unsynced_since = None;
        self.save(port, now);
        let mut replaced = false;
        match port.sync(now) {
            Ok(dumps) => {
                // A sync may have taken an edit made elsewhere; show it unless typed since.
                let fresh = dumps.iter().find(|d| Some(&d.id) == self.current.as_ref());
                if let Some(fresh) = fresh
                    && self.saved.as_deref() == Some(self.text.as_str())
                    && fresh.text != self.text
                {
                    self.text = fresh.text.clone();
                    self.saved = Some(fresh.text.clone());
                    replaced = true;
                }
                self.set_status(format!("synced {}", time(now)));
            }
            Err(e) => {
                self.set_status(format!("not synced — {e}; trying again in a minute"));
                self.retry_due = Some(now + RETRY_MS);
            }
        }
        replaced
    }

    /// Due timers: idle sync, retry.
    fn poll(&mut self, port: &mut dyn Port, now: u64) -> bool {
        let due = |d: Option<u64>| d.is_some_and(|d| d <= now);
        if due(self.idle_due) || due(self.retry_due) {
            return self.sync(port, now);
        }
        false
    }

    /// `event.tick` (and `show`): start sync, due timers.
    pub fn tick(&mut self, port: &mut dyn Port, now: u64) {
        let (was, before) = (self.started, self.status.clone());
        self.ensure_started(port, now);
        let replaced = self.poll(port, now);
        if !was || replaced || self.status != before {
            self.emit(port, replaced);
        }
    }

    /// `editor.changed`: the text as typed (debounced by the host).
    pub fn changed(&mut self, port: &mut dyn Port, text: &str, now: u64) {
        self.ensure_started(port, now);
        self.text = text.to_string();
        self.save(port, now);
        self.idle_due = Some(now + IDLE_SYNC_MS);
        let mut replaced = false;
        match self.unsynced_since {
            None => self.unsynced_since = Some(now),
            Some(since) if now.saturating_sub(since) >= MAX_UNSYNCED_MS => {
                replaced = self.sync(port, now);
            }
            Some(_) => replaced = self.poll(port, now),
        }
        self.emit(port, replaced);
    }

    /// Leaving a braindump: saved at once, sent if anything is not on GitHub yet.
    fn leave(&mut self, port: &mut dyn Port, now: u64) -> bool {
        self.save(port, now);
        if self.unsynced_since.is_some() {
            return self.sync(port, now);
        }
        false
    }

    /// `editor.hidden` with the final text: saves and syncs.
    pub fn hidden(&mut self, port: &mut dyn Port, text: Option<&str>, now: u64) {
        self.ensure_started(port, now);
        if let Some(t) = text
            && t != self.text
        {
            self.text = t.to_string();
            if self.unsynced_since.is_none() {
                self.unsynced_since = Some(now);
            }
        }
        let replaced = self.leave(port, now);
        self.emit(port, replaced);
    }

    fn load(&mut self, id: Option<String>, text: String) {
        self.status = if id.is_some() {
            String::new()
        } else {
            "new".into()
        };
        self.current = id;
        self.saved = Some(text.clone());
        self.text = text;
    }

    /// Shows a braindump, or (no `id`) a new one unless the one showing is still empty.
    pub fn open(&mut self, port: &mut dyn Port, id: Option<&str>, now: u64) {
        self.ensure_started(port, now);
        if id.is_none() && self.current.is_none() && self.text.is_empty() {
            self.emit(port, true);
            return;
        }
        self.leave(port, now);
        match id {
            None => self.load(None, String::new()),
            Some(id) => {
                let found = port.list().into_iter().find(|d| d.id == id);
                match found {
                    Some(d) => self.load(Some(d.id), d.text),
                    None => {
                        self.load(None, String::new());
                        self.set_status("that braindump is gone — this is a new one");
                    }
                }
            }
        }
        self.emit(port, true);
    }

    /// `editor.key` (`[[view]].keys`): Ctrl+N new, Ctrl+O switcher, Ctrl+Enter copy all and
    /// hide, Ctrl+I promote, Ctrl+S / Ctrl+Shift+S save as.
    pub fn key(&mut self, port: &mut dyn Port, key: &str, now: u64) {
        match key {
            "ctrl+n" => self.open(port, None, now),
            "ctrl+o" => {
                self.save(port, now);
                let list = list_items(&port.list());
                port.show(Shown {
                    list: Some(list),
                    status: Some(self.status.clone()),
                    ..Shown::default()
                });
            }
            "ctrl+enter" => {
                port.copy(&self.text);
                port.hide();
                let replaced = self.leave(port, now);
                self.emit(port, replaced);
            }
            "ctrl+i" => self.promote(port, now),
            "ctrl+s" | "ctrl+shift+s" => self.export(port),
            _ => {}
        }
    }

    /// Shows what is there (the editor opened without a braindump asked for).
    pub fn show(&mut self, port: &mut dyn Port, now: u64) {
        self.ensure_started(port, now);
        self.emit(port, true);
    }

    /// A braindump deleted from outside (the `d` mode): if it is the one showing, start over.
    pub fn forget(&mut self, id: &str) {
        if self.current.as_deref() == Some(id) {
            self.load(None, String::new());
        }
    }

    /// `editor.pick`: a switcher row.
    pub fn pick(&mut self, port: &mut dyn Port, id: &str, now: u64) {
        self.open(port, Some(id), now);
    }

    /// Writes the text to a file the person picks; the braindump is neither saved nor synced.
    pub fn export(&mut self, port: &mut dyn Port) {
        if self.text.trim().is_empty() {
            self.set_status("nothing to save");
        } else {
            match port.save_file(&suggested_filename(&self.text), &self.text) {
                Ok(Some(path)) => {
                    let name = path.rsplit(['/', '\\']).next().unwrap_or(&path).to_string();
                    self.set_status(format!("saved to {name}"));
                }
                Ok(None) => {}
                Err(e) => self.set_status(format!("not saved to file — {e}")),
            }
        }
        self.emit(port, false);
    }

    /// The braindump becomes a new idea (first line = title, all of it = the idea's braindump),
    /// then it is deleted here and, on the sync, in the repo. An existing slug refuses the write
    /// and the braindump stays.
    pub fn promote(&mut self, port: &mut dyn Port, now: u64) {
        let title = idea_title_of(&self.text);
        if title.is_empty() {
            self.set_status("nothing to make an idea of");
            self.emit(port, false);
            return;
        }
        let made = make_idea(port, &self.text, title, now);
        let slug = match made {
            Ok(slug) => slug,
            Err(e) => {
                self.set_status(format!("not made an idea — {e}; the braindump is kept"));
                self.emit(port, false);
                return;
            }
        };
        self.text.clear();
        self.save(port, now);
        self.load(None, String::new());
        self.sync(port, now);
        self.status = format!("idea {slug} made, braindump deleted · {}", self.status);
        self.emit(port, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// The braindump requests in memory, as the TS test's port.
    #[derive(Default)]
    struct Fake {
        stored: BTreeMap<String, String>,
        next_id: u64,
        sync_error: Option<String>,
        saves: Vec<(Option<String>, String)>,
        syncs: usize,
        ideas: BTreeMap<String, String>,
        copied: Vec<String>,
        hides: usize,
        save_file: Option<Result<Option<String>, String>>,
        files_asked: Vec<(String, String)>,
        shown: Shown,
        shows: usize,
    }

    impl Fake {
        fn new() -> Self {
            Fake {
                next_id: 100,
                ..Fake::default()
            }
        }
        fn listed(&self) -> Vec<Braindump> {
            self.stored
                .iter()
                .map(|(id, text)| Braindump {
                    id: id.clone(),
                    text: text.clone(),
                    updated_at: 0,
                    synced: true,
                })
                .collect()
        }
    }

    impl Port for Fake {
        fn save(
            &mut self,
            id: Option<&str>,
            text: &str,
            _now: u64,
        ) -> Result<Option<String>, String> {
            self.saves.push((id.map(String::from), text.into()));
            if text.is_empty() {
                if let Some(id) = id {
                    self.stored.remove(id);
                }
                return Ok(None);
            }
            let id = id.map(String::from).unwrap_or_else(|| {
                self.next_id += 1;
                (self.next_id - 1).to_string()
            });
            self.stored.insert(id.clone(), text.into());
            Ok(Some(id))
        }
        fn sync(&mut self, _now: u64) -> Result<Vec<Braindump>, String> {
            self.syncs += 1;
            match &self.sync_error {
                Some(e) => Err(e.clone()),
                None => Ok(self.listed()),
            }
        }
        fn list(&mut self) -> Vec<Braindump> {
            self.listed()
        }
        fn save_idea(&mut self, path: &str, content: &str) -> Result<(), String> {
            if self.ideas.contains_key(path) {
                return Err(format!("Failed to update {path}: 422"));
            }
            self.ideas.insert(path.into(), content.into());
            Ok(())
        }
        fn copy(&mut self, text: &str) {
            self.copied.push(text.into());
        }
        fn hide(&mut self) {
            self.hides += 1;
        }
        fn save_file(&mut self, suggested: &str, text: &str) -> Result<Option<String>, String> {
            self.files_asked.push((suggested.into(), text.into()));
            self.save_file
                .take()
                .unwrap_or(Ok(Some("/home/me/notes/dump.md".into())))
        }
        fn show(&mut self, s: Shown) {
            self.shows += 1;
            if s.text.is_some() {
                self.shown.text = s.text;
            }
            if s.status.is_some() {
                self.shown.status = s.status;
            }
            if s.title.is_some() {
                self.shown.title = s.title;
            }
            if s.list.is_some() {
                self.shown.list = s.list;
            }
        }
    }

    const T0: u64 = 1_700_000_000_000;

    /// A started window (the TS `beforeEach`: one sync on start).
    fn win() -> (Window, Fake) {
        let mut w = Window::new();
        let mut p = Fake::new();
        w.tick(&mut p, T0);
        (w, p)
    }

    fn status(p: &Fake) -> String {
        p.shown.status.clone().unwrap_or_default()
    }

    fn is_synced_stamp(s: &str) -> bool {
        let t = s.strip_prefix("synced ").unwrap_or("");
        t.len() == 5 && t.as_bytes()[2] == b':' && t.bytes().filter(u8::is_ascii_digit).count() == 4
    }

    #[test]
    fn syncs_once_on_start() {
        let (_w, p) = win();
        assert_eq!(p.syncs, 1);
        assert_eq!(p.shown.title.as_deref(), Some("New braindump"));
    }

    #[test]
    fn saves_creating_the_braindump_once_and_writing_to_it_after() {
        let (mut w, mut p) = win();
        w.changed(&mut p, "ab", T0 + 400);
        w.changed(&mut p, "ab\nc", T0 + 800);
        assert_eq!(
            p.saves,
            [
                (None, "ab".to_string()),
                (Some("100".into()), "ab\nc".to_string())
            ]
        );
        assert_eq!(p.shown.title.as_deref(), Some("ab"));
        assert_eq!(status(&p), "saved here");
    }

    #[test]
    fn syncs_after_30_s_without_typing() {
        let (mut w, mut p) = win();
        w.changed(&mut p, "idea", T0);
        w.tick(&mut p, T0 + IDLE_SYNC_MS - 1);
        assert_eq!(p.syncs, 1);
        w.tick(&mut p, T0 + IDLE_SYNC_MS);
        assert_eq!(p.syncs, 2);
        assert_eq!(p.stored["100"], "idea");
        assert!(is_synced_stamp(&status(&p)), "{}", status(&p));
    }

    #[test]
    fn syncs_at_least_every_2_minutes_while_typing_goes_on() {
        let (mut w, mut p) = win();
        let mut elapsed = 0;
        while elapsed <= MAX_UNSYNCED_MS {
            w.changed(&mut p, &format!("words {elapsed}"), T0 + elapsed);
            w.tick(&mut p, T0 + elapsed + 10_000 - 1);
            elapsed += 10_000;
        }
        assert_eq!(p.syncs, 2);
    }

    #[test]
    fn hides_saving_and_syncing_what_was_typed() {
        let (mut w, mut p) = win();
        w.hidden(&mut p, Some("before the meeting"), T0 + 1);
        assert_eq!(p.stored["100"], "before the meeting");
        assert_eq!(p.syncs, 2);
    }

    #[test]
    fn hides_without_a_sync_when_nothing_changed() {
        let (mut w, mut p) = win();
        w.hidden(&mut p, Some(""), T0 + 1);
        assert_eq!(p.syncs, 1);
        w.changed(&mut p, "x", T0 + 2);
        w.hidden(&mut p, None, T0 + 3);
        assert_eq!(p.syncs, 2, "hidden after a change syncs");
    }

    #[test]
    fn copies_everything_on_ctrl_enter_and_hides() {
        let (mut w, mut p) = win();
        w.changed(&mut p, "copy me", T0);
        w.key(&mut p, "ctrl+enter", T0 + 1);
        assert_eq!(p.copied, ["copy me"]);
        assert_eq!(p.hides, 1);
        assert_eq!(p.syncs, 2);
    }

    #[test]
    fn save_to_file_says_where_and_never_touches_the_braindump() {
        let (mut w, mut p) = win();
        w.changed(&mut p, "# Keep this", T0);
        let (saves, syncs) = (p.saves.len(), p.syncs);
        for k in ["ctrl+s", "ctrl+shift+s"] {
            w.key(&mut p, k, T0 + 1);
            assert_eq!(status(&p), "saved to dump.md");
        }
        assert_eq!(
            p.files_asked[0],
            ("keep-this.md".into(), "# Keep this".into())
        );
        assert_eq!((p.saves.len(), p.syncs), (saves, syncs));
        p.save_file = Some(Ok(Some("C:\\Users\\me\\a.txt".into())));
        w.key(&mut p, "ctrl+s", T0 + 2);
        assert_eq!(status(&p), "saved to a.txt");
        // Cancelled: the earlier state stays.
        p.save_file = Some(Ok(None));
        w.key(&mut p, "ctrl+s", T0 + 3);
        assert_eq!(status(&p), "saved to a.txt");
        p.save_file = Some(Err("disk full".into()));
        w.key(&mut p, "ctrl+s", T0 + 4);
        assert_eq!(status(&p), "not saved to file — disk full");
    }

    #[test]
    fn does_not_ask_for_a_file_when_there_is_nothing_to_save() {
        let (mut w, mut p) = win();
        w.key(&mut p, "ctrl+s", T0);
        assert!(p.files_asked.is_empty());
        assert_eq!(status(&p), "nothing to save");
    }

    #[test]
    fn keeps_an_empty_new_braindump_and_starts_over_once_typed_in() {
        let (mut w, mut p) = win();
        w.open(&mut p, None, T0);
        assert!(p.saves.is_empty());
        w.changed(&mut p, "first", T0 + 1);
        w.open(&mut p, None, T0 + 2);
        assert_eq!(p.shown.text.as_deref(), Some(""));
        assert_eq!(p.stored["100"], "first");
        w.changed(&mut p, "second", T0 + 3);
        assert_eq!(p.stored.values().collect::<Vec<_>>(), ["first", "second"]);
    }

    #[test]
    fn opens_an_existing_braindump() {
        let (mut w, mut p) = win();
        p.stored.insert("7".into(), "kept\nnotes".into());
        w.open(&mut p, Some("7"), T0);
        assert_eq!(p.shown.text.as_deref(), Some("kept\nnotes"));
        w.changed(&mut p, "kept\nnotes\nmore", T0 + 1);
        assert_eq!(p.stored["7"], "kept\nnotes\nmore");
    }

    #[test]
    fn says_so_when_the_braindump_is_gone() {
        let (mut w, mut p) = win();
        w.changed(&mut p, "x", T0);
        w.open(&mut p, Some("404"), T0 + 1);
        assert_eq!(p.shown.text.as_deref(), Some(""));
        assert!(status(&p).contains("gone"));
    }

    #[test]
    fn deletes_a_braindump_emptied_by_hand() {
        let (mut w, mut p) = win();
        p.stored.insert("7".into(), "x".into());
        w.open(&mut p, Some("7"), T0);
        w.changed(&mut p, "", T0 + 1);
        assert!(!p.stored.contains_key("7"));
    }

    #[test]
    fn lists_on_ctrl_o_and_opens_the_picked_one() {
        let (mut w, mut p) = win();
        p.stored.insert("1".into(), "groceries\nmilk".into());
        p.stored.insert("2".into(), "release plan".into());
        w.key(&mut p, "ctrl+o", T0);
        let titles: Vec<String> = p
            .shown
            .list
            .clone()
            .unwrap()
            .into_iter()
            .map(|i| i.title)
            .collect();
        assert_eq!(titles, ["groceries", "release plan"]);
        let sub = p.shown.list.as_ref().unwrap()[0].subtitle.clone().unwrap();
        assert!(sub.ends_with(" · 2 lines"), "{sub}");
        w.pick(&mut p, "2", T0 + 1);
        assert_eq!(p.shown.text.as_deref(), Some("release plan"));
    }

    #[test]
    fn says_why_a_sync_failed_and_tries_again_a_minute_later() {
        let (mut w, mut p) = win();
        p.sync_error = Some("Could not reach GitHub: offline".into());
        w.hidden(&mut p, Some("on the train"), T0);
        assert_eq!(
            status(&p),
            "not synced — Could not reach GitHub: offline; trying again in a minute"
        );
        p.sync_error = None;
        w.tick(&mut p, T0 + RETRY_MS - 1);
        assert!(status(&p).starts_with("not synced"));
        w.tick(&mut p, T0 + RETRY_MS);
        assert!(status(&p).starts_with("synced"), "{}", status(&p));
    }

    #[test]
    fn shows_an_edit_a_sync_brought_in_unless_typed_since() {
        let (mut w, mut p) = win();
        w.changed(&mut p, "mine", T0);
        p.stored.insert("100".into(), "edited elsewhere".into());
        w.hidden(&mut p, None, T0 + 1);
        assert_eq!(p.shown.text.as_deref(), Some("edited elsewhere"));
        assert_eq!(w.text, "edited elsewhere");
    }

    #[test]
    fn a_failed_save_is_retried_with_whatever_is_there() {
        struct Failing(Fake, bool);
        impl Port for Failing {
            fn save(
                &mut self,
                id: Option<&str>,
                text: &str,
                now: u64,
            ) -> Result<Option<String>, String> {
                if self.1 {
                    return Err("disk full".into());
                }
                self.0.save(id, text, now)
            }
            fn sync(&mut self, now: u64) -> Result<Vec<Braindump>, String> {
                self.0.sync(now)
            }
            fn list(&mut self) -> Vec<Braindump> {
                self.0.list()
            }
            fn save_idea(&mut self, p: &str, c: &str) -> Result<(), String> {
                self.0.save_idea(p, c)
            }
            fn copy(&mut self, t: &str) {
                self.0.copy(t)
            }
            fn hide(&mut self) {
                self.0.hide()
            }
            fn save_file(&mut self, s: &str, t: &str) -> Result<Option<String>, String> {
                self.0.save_file(s, t)
            }
            fn show(&mut self, s: Shown) {
                self.0.show(s)
            }
        }
        let mut w = Window::new();
        let mut p = Failing(Fake::new(), true);
        w.changed(&mut p, "x", T0);
        assert_eq!(p.0.shown.status.as_deref(), Some("not saved — disk full"));
        p.1 = false;
        w.hidden(&mut p, None, T0 + 1);
        assert_eq!(p.0.stored["100"], "x");
    }

    #[test]
    fn idea_title_is_the_first_line_without_heading_marks() {
        assert_eq!(
            idea_title_of("\n  ## Offline palette \nmore"),
            "Offline palette"
        );
        assert_eq!(idea_title_of(" \n "), "");
    }

    #[test]
    fn makes_an_idea_on_ctrl_i_then_deletes_the_braindump() {
        let (mut w, mut p) = win();
        w.changed(&mut p, "# Offline palette\nIt should work on a plane.", T0);
        assert!(p.stored.contains_key("100"));
        w.key(&mut p, "ctrl+i", T0 + 1);
        let content = p.ideas[".kh/ideas/offline-palette.md"].clone();
        let idea = crate::formats::ideas::parse_idea(&content);
        assert_eq!(idea.title, "Offline palette");
        assert_eq!(idea.status.as_str(), "seed");
        assert_eq!(
            idea.braindump,
            "### Offline palette\nIt should work on a plane."
        );
        assert_eq!(idea.log[0].author, "human");
        assert_eq!(idea.log[0].text, "Promoted from a braindump.");
        assert!(p.stored.is_empty());
        assert_eq!(
            p.saves.last().unwrap(),
            &(Some("100".into()), String::new())
        );
        assert_eq!(p.syncs, 2);
        assert_eq!(p.shown.text.as_deref(), Some(""));
        let s = status(&p);
        let rest = s
            .strip_prefix("idea offline-palette made, braindump deleted · ")
            .unwrap_or_else(|| panic!("{s}"));
        assert!(is_synced_stamp(rest), "{s}");
    }

    #[test]
    fn keeps_the_braindump_when_the_idea_exists_already() {
        let (mut w, mut p) = win();
        p.ideas
            .insert(".kh/ideas/offline-palette.md".into(), "theirs".into());
        w.changed(&mut p, "Offline palette", T0);
        w.key(&mut p, "ctrl+i", T0 + 1);
        assert_eq!(p.ideas[".kh/ideas/offline-palette.md"], "theirs");
        assert_eq!(w.text, "Offline palette");
        assert_eq!(
            status(&p),
            "not made an idea — Failed to update .kh/ideas/offline-palette.md: 422; the braindump is kept"
        );
        assert_eq!(p.stored["100"], "Offline palette");
    }

    #[test]
    fn does_nothing_with_an_empty_braindump() {
        let (mut w, mut p) = win();
        w.key(&mut p, "ctrl+i", T0);
        assert!(p.ideas.is_empty());
        assert_eq!(status(&p), "nothing to make an idea of");
    }
}
