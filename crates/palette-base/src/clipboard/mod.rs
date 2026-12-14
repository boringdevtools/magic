//! Built-in mode `v` (id `clipboard`): history of text copies (plan palette-7 F3). The watcher
//! in `magic-palette` records into [`store::Store`]; this mode lists it (ephemeral rows, preview =
//! the full text), Enter pastes via `type_text` (the daemon copies when no tool exists), actions
//! pin / copy / delete / clear.

pub mod store;

use std::path::PathBuf;

use palette_core::modes::{ActionReq, Ctx, Mode, ModeMeta, Query, Sink};
use palette_core::proto::{Effect, Item, ItemAction, PreviewFormat, TypeHow};

use store::{Entry, Store};

/// Stable row id: FNV-1a of the text (the text itself can be 64 KiB).
pub fn row_id(text: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("clip:{h:016x}")
}

fn title(text: &str) -> String {
    let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let line = line.trim();
    let cut: String = line.chars().take(100).collect();
    if cut.len() < line.len() || text.trim().lines().count() > 1 {
        format!("{cut}…")
    } else {
        cut
    }
}

fn age(secs: i64) -> String {
    match secs {
        ..60 => "just now".into(),
        60..3600 => format!("{} min ago", secs / 60),
        3600..86_400 => format!("{} h ago", secs / 3600),
        _ => format!("{} d ago", secs / 86_400),
    }
}

/// Rows for `query` (case-insensitive substring), pinned first, store order otherwise.
pub fn rows(entries: &[Entry], query: &str, now: i64) -> Vec<Item> {
    let q = query.trim().to_lowercase();
    let hit = |e: &&Entry| q.is_empty() || e.text.to_lowercase().contains(&q);
    let pinned = entries.iter().filter(|e| e.pinned).filter(hit);
    let rest = entries.iter().filter(|e| !e.pinned).filter(hit);
    pinned
        .chain(rest)
        .enumerate()
        .map(|(i, e)| Item {
            id: row_id(&e.text),
            title: title(&e.text),
            subtitle: Some(format!(
                "{} · {} chars",
                age(now - e.ts),
                e.text.chars().count()
            )),
            section: Some(if e.pinned { "Pinned" } else { "Recent" }.into()),
            // Plugin order: the host must not re-rank or filter what this mode already did.
            score: Some(-(i as f64)),
            ephemeral: true,
            preview: true,
            actions: vec![
                ItemAction {
                    id: "copy".into(),
                    title: "Copy".into(),
                    key: Some("ctrl+c".into()),
                    ..Default::default()
                },
                ItemAction {
                    id: "pin".into(),
                    title: if e.pinned { "Unpin" } else { "Pin" }.into(),
                    key: Some("ctrl+p".into()),
                    ..Default::default()
                },
                ItemAction {
                    id: "delete".into(),
                    title: "Delete".into(),
                    key: Some("ctrl+d".into()),
                    ..Default::default()
                },
                ItemAction {
                    id: "clear".into(),
                    title: "Clear history (keeps pinned)".into(),
                    confirm: Some("Clear the clipboard history?".into()),
                    destructive: true,
                    ..Default::default()
                },
            ],
            ..Item::default()
        })
        .collect()
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

struct Clipboard {
    meta: ModeMeta,
    file: PathBuf,
    /// `[clipboard] history` (false = the file is stale and not shown).
    history: bool,
    max: usize,
    days: u32,
}

impl Clipboard {
    /// Entries still valid by the configured limits (expiry also applies without a new copy).
    fn visible(&self) -> Vec<Entry> {
        let mut s = Store::load(&self.file);
        s.trim(now(), self.max, self.days);
        s.entries
    }
}

impl Clipboard {
    fn find(&self, id: &str) -> Option<Entry> {
        if !self.history {
            return None;
        }
        self.visible().into_iter().find(|e| row_id(&e.text) == id)
    }
}

impl Mode for Clipboard {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }

    fn query(&mut self, q: &Query, sink: Sink) {
        if !self.history {
            return sink.empty("Clipboard history is off ([clipboard] history = false)");
        }
        let rows = rows(&self.visible(), &q.text, now());
        if rows.is_empty() {
            sink.empty(if q.text.trim().is_empty() {
                "Nothing copied yet (history needs a Wayland compositor with data-control)"
            } else {
                "No clipboard entry matches"
            });
        } else {
            sink.items(rows);
        }
    }

    fn preview(&mut self, item: &str, sink: Sink) {
        match self.find(item) {
            Some(e) => sink.preview(item, None, PreviewFormat::Plain, e.text, Vec::new()),
            None => sink.done(None),
        }
    }

    fn action(&mut self, a: &ActionReq, sink: Sink) {
        let id = a.item.as_deref().unwrap_or("");
        let entry = self.find(id);
        match (a.action.as_str(), entry) {
            ("clear", _) => {
                let _ = Store::update(&self.file, Store::clear_unpinned);
                sink.done(Some("Cleared".into()));
            }
            ("pin", Some(e)) => {
                let _ = Store::update(&self.file, |s| s.toggle_pin(&e.text));
                sink.send(palette_core::proto::PluginMsg::Effect {
                    rid: None,
                    effect: Effect::Refresh {
                        mode: "clipboard".into(),
                    },
                });
                sink.done(None);
            }
            ("delete", Some(e)) => {
                let _ = Store::update(&self.file, |s| s.remove(&e.text));
                sink.send(palette_core::proto::PluginMsg::Effect {
                    rid: None,
                    effect: Effect::Refresh {
                        mode: "clipboard".into(),
                    },
                });
                sink.done(None);
            }
            ("copy", Some(e)) => {
                sink.effect(Effect::Copy {
                    text: e.text,
                    keep: false,
                    secret: false,
                });
                sink.done(Some("Copied".into()));
            }
            (_, Some(e)) => {
                sink.effect(Effect::TypeText {
                    text: e.text,
                    how: TypeHow::Paste,
                });
                sink.done(None);
            }
            _ => sink.done(None),
        }
    }
}

/// Registry constructor (signature frozen).
pub fn new(ctx: Ctx) -> Box<dyn Mode> {
    let file = ctx.paths.state.join("clipboard.json");
    let cfg = std::fs::read_to_string(ctx.paths.settings_file())
        .ok()
        .and_then(|t| palette_core::settings::Settings::parse(&t).ok())
        .map(|s| s.clipboard)
        .unwrap_or_default();
    Box::new(Clipboard {
        meta: ctx.meta,
        file,
        history: cfg.history != Some(false),
        max: cfg
            .max
            .filter(|m| (1..=1000).contains(m))
            .map_or(store::DEFAULT_MAX, |m| m as usize),
        days: cfg.days.unwrap_or(store::DEFAULT_DAYS),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use palette_core::modes::Answer;
    use palette_core::proto::PluginMsg;

    fn mode(dir: &std::path::Path) -> Clipboard {
        Clipboard {
            meta: ModeMeta::default(),
            file: dir.join("clipboard.json"),
            history: true,
            max: store::DEFAULT_MAX,
            days: store::DEFAULT_DAYS,
        }
    }

    #[test]
    fn clip_mode_hides_expired_without_new_copy() {
        let d = tempfile::tempdir().unwrap();
        let mut m = mode(d.path());
        Store::update(&m.file, |s| {
            s.add("old", 1, 9, 7);
            s.add("fresh", now(), 9, 7);
        })
        .unwrap();
        let (sink, rx) = Sink::pair(1, "clipboard");
        m.query(&Query::default(), sink);
        let titles: Vec<String> = msgs(&rx)
            .into_iter()
            .flat_map(|p| match p {
                PluginMsg::Items { items, .. } => items.into_iter().map(|i| i.title).collect(),
                _ => Vec::new(),
            })
            .collect();
        assert_eq!(titles, ["fresh"]);
        m.history = false;
        let (sink, rx) = Sink::pair(2, "clipboard");
        m.query(&Query::default(), sink);
        assert!(
            !msgs(&rx)
                .iter()
                .any(|p| matches!(p, PluginMsg::Items { items, .. } if !items.is_empty()))
        );
    }

    fn msgs(rx: &std::sync::mpsc::Receiver<Answer>) -> Vec<PluginMsg> {
        rx.try_iter().map(|a| a.msg).collect()
    }

    #[test]
    fn rows_are_ephemeral_pinned_first_and_filtered() {
        let mut s = Store::default();
        s.add("alpha one", 10, 9, 7);
        s.add("beta two\nsecond line", 20, 9, 7);
        s.add("gamma", 30, 9, 7);
        s.toggle_pin("alpha one");
        let r = rows(&s.entries, "", 100);
        assert_eq!(r[0].title, "alpha one");
        assert_eq!(r[0].section.as_deref(), Some("Pinned"));
        assert!(
            r.iter()
                .all(|i| i.ephemeral && i.preview && i.score.is_some())
        );
        assert_eq!(r[2].title, "beta two…");
        let f = rows(&s.entries, "TWO", 100);
        assert_eq!(f.len(), 1);
        assert!(
            f[0].actions
                .iter()
                .any(|a| a.id == "clear" && a.destructive)
        );
    }

    #[test]
    fn preview_actions_and_enter() {
        let d = tempfile::tempdir().unwrap();
        let mut m = mode(d.path());
        Store::update(&m.file, |s| {
            s.add("full text\nof the copy", now() - 2, 9, 7);
            s.add("other", now() - 1, 9, 7);
        })
        .unwrap();
        let id = row_id("full text\nof the copy");
        let (sink, rx) = Sink::pair(1, "clipboard");
        m.preview(&id, sink);
        match &msgs(&rx)[0] {
            PluginMsg::Preview { text, .. } => assert_eq!(text, "full text\nof the copy"),
            o => panic!("{o:?}"),
        }
        let act = |m: &mut Clipboard, a: &str| {
            let (sink, rx) = Sink::pair(2, "clipboard");
            m.action(
                &ActionReq {
                    id: 2,
                    action: a.into(),
                    item: Some(id.clone()),
                    ..Default::default()
                },
                sink,
            );
            msgs(&rx)
        };
        let m1 = act(&mut m, "default");
        assert!(matches!(
            &m1[0],
            PluginMsg::Effect {
                effect: Effect::TypeText {
                    how: TypeHow::Paste,
                    ..
                },
                ..
            }
        ));
        act(&mut m, "pin");
        assert!(Store::load(&m.file).entries.iter().any(|e| e.pinned));
        act(&mut m, "delete");
        assert_eq!(Store::load(&m.file).entries.len(), 1);
        act(&mut m, "clear");
        assert!(Store::load(&m.file).entries.is_empty());
    }
}
