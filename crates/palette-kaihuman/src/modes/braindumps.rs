//! Mode `d` (braindumps) and the `braindump` editor view. Port of REF `palette/actions.ts`
//! (`dumpMode`, `braindumpItems`, `deleteBraindump`) and the window glue of `main.rs`.
//!
//! - `d`: "New braindump" first, then the braindumps (search over title and text, plugin order
//!   kept), then old local dumps. Enter opens one in the editor view; Tab lists what else can be
//!   done: Open, Delete… (`confirm` word `DELETE`), Copy all, Save to file…, Make an idea. With
//!   the `$EDITOR` fallback (palette-4-spike section 4) the editor keys cannot reach the editor,
//!   so they are these actions.
//! - Editor events for view `braindump` drive [`Window`] on the serial thread; `tick` / `show`
//!   run its timers (and the start sync), `shutdown` saves and syncs.
//!
//! Item ids (after `braindumps:`): `new`, `b:<id>`, `open|delete|copy|saveas|idea:<id>`,
//! `dump:<id>`, `dump-copy|dump-saveas|dump-delete:<id>`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use palette_core::proto::{Effect, EventName, Item, PluginMsg, PromptStep, StepKind};

use crate::braindump::dumps::{self, dump_title};
use crate::braindump::editor::{
    Port, Shown, VIEW, Window, format_stamp, idea_title_of, make_idea, plural, subtitle,
};
use crate::braindump::store::{Braindump, Store, suggested_filename};
use crate::braindump::sync::sync;
use crate::formats::braindumps::braindump_title;
use crate::gh::paths::is_idea_path;
use crate::plugin::{Act, Cx, EditorMsg, KMode, Query, Req, item_id};

pub const MODE: &str = "braindumps";
const SAVE_AS_WAIT: Duration = Duration::from_secs(600);
const OLD_DUMPS: &str = "Old dumps — on this machine only";

/// Dispatch entry (`plugin::modes_table`).
pub fn new() -> Box<dyn KMode> {
    Box::new(Braindumps::default())
}

#[derive(Default)]
struct Shared {
    win: Option<Window>,
    /// What the next `editor.open` shows: `Some(None)` = a new braindump.
    pending: Option<Option<String>>,
    /// Between `editor.open` and `editor.hidden`.
    open: bool,
}

/// The editor state lives behind this lock and is only touched on the serial thread (editor
/// events, `tick`, and `Cx::on_serial` work queued by `d` actions), so actions never wait behind
/// a sync or a save-as dialog.
#[derive(Default)]
pub struct Braindumps(Arc<Mutex<Shared>>);

fn lock(sh: &Mutex<Shared>) -> std::sync::MutexGuard<'_, Shared> {
    sh.lock().unwrap_or_else(|p| p.into_inner())
}

/// How long a `d` action waits for the serial thread (a sync in progress).
const SERIAL_WAIT: Duration = Duration::from_secs(60);

fn store(cx: &Cx) -> Result<Store, String> {
    Store::new(&cx.env.braindumps_dir(), &cx.repo()?)
}

/// Buffer revision of the built-in editor's last event (`u64::MAX` = none / external editor):
/// text the plugin pushes carries it as `base_rev`, so the host never overwrites typing it has
/// not reported yet. One editor view per plugin process.
static HOST_REV: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);

fn base_rev() -> Option<u64> {
    let r = HOST_REV.load(std::sync::atomic::Ordering::SeqCst);
    (r != u64::MAX).then_some(r)
}

/// The world around the editor: local store, GitHub, host effects.
pub struct LivePort<'a> {
    pub cx: &'a Cx,
}

impl Port for LivePort<'_> {
    fn save(&mut self, id: Option<&str>, text: &str, now: u64) -> Result<Option<String>, String> {
        store(self.cx)?.save(id, text, now)
    }

    fn sync(&mut self, now: u64) -> Result<Vec<Braindump>, String> {
        let s = store(self.cx)?;
        let gh = self.cx.gh()?;
        sync(&s, &gh, now)?;
        Ok(s.list())
    }

    fn list(&mut self) -> Vec<Braindump> {
        store(self.cx).map(|s| s.list()).unwrap_or_default()
    }

    fn save_idea(&mut self, path: &str, content: &str) -> Result<(), String> {
        if !is_idea_path(path) {
            return Err(format!("Refusing to write {path}"));
        }
        self.cx.gh()?.write(
            path,
            content,
            None,
            "Promote a braindump to an idea via the palette",
        )
    }

    fn copy(&mut self, text: &str) {
        self.cx.effect(Effect::Copy {
            text: text.into(),
            keep: true,
        });
    }

    fn hide(&mut self) {
        self.cx.effect(Effect::Hide);
    }

    fn save_file(&mut self, suggested: &str, text: &str) -> Result<Option<String>, String> {
        let v = self.cx.effect_wait(
            Effect::SaveAs {
                suggested: suggested.into(),
                text: text.into(),
            },
            SAVE_AS_WAIT,
        )?;
        Ok(v.and_then(|v| v.as_str().map(String::from)))
    }

    fn show(&mut self, s: Shown) {
        let has_text = s.text.is_some();
        self.cx.send(&PluginMsg::Editor {
            view: VIEW.into(),
            text: s.text,
            status: s.status,
            title: s.title,
            list: s.list,
            ext: palette_core::proto::EditorExt {
                base_rev: has_text.then(base_rev).flatten(),
                ..Default::default()
            },
        });
    }
}

fn id_of(mode_rest: &str) -> String {
    item_id(MODE, mode_rest)
}

fn matches(text: &str, query: &str) -> bool {
    let q = query.trim().to_lowercase();
    q.is_empty()
        || q.split_whitespace()
            .all(|w| text.to_lowercase().contains(w))
}

/// The `d` rows, in order (`score` set so the host keeps it).
pub fn rows(braindumps: &[Braindump], old: &[dumps::Dump], query: &str) -> Vec<Item> {
    let mut items = vec![];
    let mut new = Item::new(id_of("new"), "New braindump");
    new.subtitle =
        Some("Opens the braindump editor — saved as you type, in the repo once you stop".into());
    items.push(new);
    for d in braindumps.iter().filter(|d| matches(&d.text, query)) {
        let mut it = Item::new(id_of(&format!("b:{}", d.id)), braindump_title(&d.text));
        it.subtitle = Some(subtitle(d));
        it.children = true;
        items.push(it);
    }
    for d in old.iter().filter(|d| matches(&d.text, query)) {
        let mut it = Item::new(id_of(&format!("dump:{}", d.id)), dump_title(&d.text));
        it.subtitle = Some(format!(
            "{} · {}",
            format_stamp(d.updated_at),
            plural(d.text.split('\n').count(), "line")
        ));
        it.section = Some(OLD_DUMPS.into());
        it.children = true;
        items.push(it);
    }
    let n = items.len();
    for (i, it) in items.iter_mut().enumerate() {
        it.score = Some((n - i) as f64);
    }
    items
}

fn child(rest: &str, title: &str, subtitle: Option<&str>) -> Item {
    let mut it = Item::new(id_of(rest), title);
    it.subtitle = subtitle.map(String::from);
    it
}

/// Tab on a braindump / old dump.
pub fn children_of(rest: &str) -> Option<Vec<Item>> {
    if let Some(id) = rest.strip_prefix("b:") {
        return Some(vec![
            child(&format!("open:{id}"), "Open in the braindump editor", None),
            child(
                &format!("delete:{id}"),
                "Delete…",
                Some("Here and in the repo — git history keeps it"),
            ),
            child(&format!("copy:{id}"), "Copy all", None),
            child(&format!("saveas:{id}"), "Save to file…", None),
            child(
                &format!("idea:{id}"),
                "Make an idea of it",
                Some("First line = title; the braindump is deleted"),
            ),
        ]);
    }
    let id = rest.strip_prefix("dump:")?;
    Some(vec![
        child(&format!("dump-copy:{id}"), "Copy all", None),
        child(&format!("dump-saveas:{id}"), "Save to file…", None),
        child(
            &format!("dump-delete:{id}"),
            "Delete…",
            Some("From this machine — it was never anywhere else"),
        ),
    ])
}

fn confirmed(inputs: &std::collections::BTreeMap<String, String>) -> bool {
    inputs
        .get("confirm")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("DELETE"))
}

fn confirm_step(title: &str) -> Vec<PromptStep> {
    vec![PromptStep {
        name: "confirm".into(),
        label: format!("Type DELETE to delete “{title}”"),
        kind: StepKind::Confirm,
        placeholder: None,
        value: None,
        choices: vec![],
        word: Some("DELETE".into()),
    }]
}

/// The editor's save-as, off the serial thread; the status line follows the answer.
fn export(cx: &Cx, text: &str) {
    let saved = LivePort { cx }.save_file(&suggested_filename(text), text);
    let status = match saved {
        Ok(Some(path)) => format!("saved to {}", saved_name(&path)),
        Ok(None) => return,
        Err(e) => format!("not saved to file — {e}"),
    };
    LivePort { cx }.show(Shown {
        status: Some(status),
        ..Shown::default()
    });
}

fn saved_name(path: &str) -> String {
    path.rsplit(['/', '\\']).next().unwrap_or(path).to_string()
}

impl Braindumps {
    /// Opens a braindump (or a new one) in the editor view: queued on the serial thread before
    /// `open_view`, so the host's `editor.open` finds it.
    fn open(&self, cx: &Cx, id: Option<String>) {
        let shared = self.0.clone();
        cx.on_serial(move |cx| {
            let mut sh = lock(&shared);
            if sh.open {
                let now = cx.now_ms();
                let w = sh.win.get_or_insert_with(Window::new);
                w.open(&mut LivePort { cx }, id.as_deref(), now);
            } else {
                sh.pending = Some(id);
            }
        });
        cx.effect(Effect::OpenView { view: VIEW.into() });
    }

    /// Empties `id` here on the serial thread (so an autosave of the open editor cannot bring
    /// it back), the editor starting over if it showed it.
    fn remove_here(&self, cx: &Cx, id: &str) -> Result<Store, String> {
        let shared = self.0.clone();
        let id = id.to_string();
        cx.on_serial_wait(SERIAL_WAIT, move |cx| {
            let mut sh = lock(&shared);
            if let Some(w) = sh.win.as_mut() {
                w.forget(&id);
            }
            let s = store(cx)?;
            s.save(Some(&id), "", cx.now_ms())?;
            Ok(s)
        })?
    }

    fn text_of(cx: &Cx, id: &str) -> Result<String, String> {
        store(cx)?
            .get(id)
            .ok_or_else(|| "that braindump is gone".to_string())
    }

    fn dump_text(cx: &Cx, id: &str) -> Result<String, String> {
        dumps::list(&cx.env.dumps_dir())
            .into_iter()
            .find(|d| d.id == id)
            .map(|d| d.text)
            .ok_or_else(|| "that dump is gone".to_string())
    }

    fn save_as(cx: &Cx, req: &Req, text: &str) -> Result<(), String> {
        let path = LivePort { cx }.save_file(&suggested_filename(text), text)?;
        req.done(Some(match path {
            Some(p) => format!("Saved to {}", saved_name(&p)),
            None => "Not saved".into(),
        }));
        Ok(())
    }

    /// Deleted here, then synced so the repo follows at once (only the version last seen).
    fn delete(&self, cx: &Cx, req: &Req, id: &str) -> Result<(), String> {
        let title = braindump_title(&Self::text_of(cx, id)?);
        let s = self.remove_here(cx, id)?;
        let synced = cx.gh().and_then(|gh| sync(&s, &gh, cx.now_ms()));
        req.done(Some(match synced {
            Ok(()) => format!("Deleted {title}"),
            Err(e) => format!("Deleted {title} here; the repo follows on the next sync ({e})"),
        }));
        Ok(())
    }

    fn promote(&self, cx: &Cx, req: &Req, id: &str) -> Result<(), String> {
        let text = Self::text_of(cx, id)?;
        let title = idea_title_of(&text);
        if title.is_empty() {
            return Err("nothing to make an idea of".into());
        }
        let now = cx.now_ms();
        let slug = make_idea(&mut LivePort { cx }, &text, title, now)
            .map_err(|e| format!("not made an idea — {e}; the braindump is kept"))?;
        let s = self.remove_here(cx, id)?;
        let synced = cx.gh().and_then(|gh| sync(&s, &gh, cx.now_ms()));
        req.done(Some(match synced {
            Ok(()) => format!("idea {slug} made, braindump deleted"),
            Err(e) => format!("idea {slug} made, braindump deleted here ({e})"),
        }));
        Ok(())
    }
}

impl KMode for Braindumps {
    fn query(&self, cx: &Cx, req: &Req, q: &Query) -> Result<(), String> {
        let list = store(cx)?.list();
        let old = dumps::list(&cx.env.dumps_dir());
        req.items(rows(&list, &old, &q.text), false);
        Ok(())
    }

    fn children(&self, _cx: &Cx, req: &Req, item: &str) -> Result<(), String> {
        let items = children_of(item).ok_or("nothing below this item")?;
        req.items(items, false);
        Ok(())
    }

    fn action(&self, cx: &Cx, req: &Req, act: &Act) -> Result<(), String> {
        let rest = act.item.as_deref().unwrap_or("");
        let (kind, id) = rest.split_once(':').unwrap_or((rest, ""));
        match (kind, act.action.as_str()) {
            ("new", _) => {
                self.open(cx, None);
                req.done(None);
            }
            ("b" | "open", _) => {
                Self::text_of(cx, id)?;
                self.open(cx, Some(id.to_string()));
                req.done(None);
            }
            ("delete" | "dump-delete", "default") => {
                let title = if kind == "delete" {
                    braindump_title(&Self::text_of(cx, id)?)
                } else {
                    dump_title(&Self::dump_text(cx, id)?)
                };
                req.prompt(
                    &format!("Delete {title}"),
                    "delete",
                    Some(id_of(rest)),
                    confirm_step(&title),
                );
            }
            ("delete", "delete") => {
                if !confirmed(&act.inputs) {
                    req.done(Some("Left alone".into()));
                    return Ok(());
                }
                self.delete(cx, req, id)?;
            }
            ("dump-delete", "delete") => {
                if !confirmed(&act.inputs) {
                    req.done(Some("Left alone".into()));
                    return Ok(());
                }
                let title = dump_title(&Self::dump_text(cx, id)?);
                dumps::save(&cx.env.dumps_dir(), Some(id), "", cx.now_ms())?;
                req.done(Some(format!("Deleted {title}")));
            }
            ("copy" | "dump-copy" | "dump", _) => {
                let text = if kind == "copy" {
                    Self::text_of(cx, id)?
                } else {
                    Self::dump_text(cx, id)?
                };
                LivePort { cx }.copy(&text);
                req.done(Some("Copied".into()));
            }
            ("saveas", _) => Self::save_as(cx, req, &Self::text_of(cx, id)?)?,
            ("dump-saveas", _) => Self::save_as(cx, req, &Self::dump_text(cx, id)?)?,
            ("idea", _) => self.promote(cx, req, id)?,
            _ => return Err(format!("unknown action {} on {rest}", act.action)),
        }
        Ok(())
    }

    fn editor(&self, cx: &Cx, ev: &EditorMsg) {
        if ev.view != VIEW {
            return;
        }
        let now = cx.now_ms();
        if cx.has_cap(palette_core::proto::CAP_EDITOR_BUILTIN) {
            let r = ev.rev.unwrap_or(u64::MAX);
            HOST_REV.store(r, std::sync::atomic::Ordering::SeqCst);
        }
        let mut port = LivePort { cx };
        let mut sh = lock(&self.0);
        let pending = if matches!(ev.event, palette_core::proto::EditorEvent::Open) {
            sh.open = true;
            sh.pending.take()
        } else {
            if matches!(ev.event, palette_core::proto::EditorEvent::Hidden) {
                sh.open = false;
            }
            None
        };
        let w = sh.win.get_or_insert_with(Window::new);
        use palette_core::proto::EditorEvent as E;
        // Keys and picks carry the text as it is now; the last `changed` is up to 400 ms old.
        if matches!(ev.event, E::Key | E::Pick)
            && let Some(t) = ev.text.as_deref()
            && t != w.text
        {
            w.changed(&mut port, t, now);
        }
        match ev.event {
            E::Open => match pending {
                Some(id) => w.open(&mut port, id.as_deref(), now),
                None => w.show(&mut port, now),
            },
            E::Changed => w.changed(&mut port, ev.text.as_deref().unwrap_or(""), now),
            // Built-in editor Ctrl+S: save and sync now, as when leaving (the window stays).
            E::Save => w.hidden(&mut port, ev.text.as_deref(), now),
            E::Key => match ev.key.as_deref().unwrap_or("") {
                // The save-as dialog can take minutes: never on the serial thread.
                "ctrl+s" | "ctrl+shift+s" if !w.text.trim().is_empty() => {
                    let (cx, text) = (cx.clone(), w.text.clone());
                    std::thread::spawn(move || export(&cx, &text));
                }
                k => w.key(&mut port, k, now),
            },
            E::Pick => {
                if let Some(id) = ev.item.as_deref() {
                    w.pick(&mut port, id, now);
                }
            }
            E::Hidden => w.hidden(&mut port, ev.text.as_deref(), now),
        }
    }

    fn event(&self, cx: &Cx, name: EventName) {
        if matches!(name, EventName::Tick | EventName::Show) {
            let now = cx.now_ms();
            let mut sh = lock(&self.0);
            // No repo chosen: nothing to sync, no error rows every 30 s.
            if cx.repo().is_err() {
                return;
            }
            sh.win
                .get_or_insert_with(Window::new)
                .tick(&mut LivePort { cx }, now);
        }
    }

    fn shutdown(&self, cx: &Cx) {
        let now = cx.now_ms();
        let mut sh = lock(&self.0);
        if let Some(w) = sh.win.as_mut() {
            w.hidden(&mut LivePort { cx }, None, now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dump(id: &str, text: &str, synced: bool) -> Braindump {
        Braindump {
            id: id.into(),
            text: text.into(),
            updated_at: 0,
            synced,
        }
    }

    #[test]
    fn rows_new_first_then_braindumps_then_old_dumps() {
        let b = [
            dump("2", "# Release plan\nship", true),
            dump("1", "groceries", false),
        ];
        let old = [dumps::Dump {
            id: "9".into(),
            text: "old note".into(),
            updated_at: 0,
        }];
        let r = rows(&b, &old, "");
        let ids: Vec<&str> = r.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "braindumps:new",
                "braindumps:b:2",
                "braindumps:b:1",
                "braindumps:dump:9"
            ]
        );
        assert_eq!(r[1].title, "Release plan");
        assert!(
            r[2].subtitle
                .as_deref()
                .unwrap()
                .ends_with("1 line · not synced yet")
        );
        assert_eq!(r[3].section.as_deref(), Some(OLD_DUMPS));
        assert!(
            r.windows(2).all(|w| w[0].score > w[1].score),
            "plugin order kept"
        );
        // Search covers the whole text; New stays.
        let ids: Vec<String> = rows(&b, &old, "SHIP").into_iter().map(|i| i.id).collect();
        assert_eq!(ids, ["braindumps:new", "braindumps:b:2"]);
    }

    #[test]
    fn children_offer_open_delete_and_the_editor_keys() {
        let c = children_of("b:5").unwrap();
        let ids: Vec<&str> = c.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "braindumps:open:5",
                "braindumps:delete:5",
                "braindumps:copy:5",
                "braindumps:saveas:5",
                "braindumps:idea:5"
            ]
        );
        assert_eq!(children_of("dump:9").unwrap().len(), 3);
        assert!(children_of("new").is_none());
    }

    #[test]
    fn delete_needs_the_word() {
        let mut i = std::collections::BTreeMap::new();
        assert!(!confirmed(&i));
        i.insert("confirm".into(), " delete ".into());
        assert!(confirmed(&i));
        i.insert("confirm".into(), "yes".into());
        assert!(!confirmed(&i));
        assert_eq!(confirm_step("x")[0].word.as_deref(), Some("DELETE"));
        assert_eq!(saved_name("C:\\a\\b.md"), "b.md");
    }
}
