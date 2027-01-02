//! Built-in mode `v` (id `clipboard`): history of text and image copies (plan palette-7 F3). The
//! watcher in `magic-palette` records into [`store::Store`]; this mode lists it (ephemeral rows,
//! preview = the full text, or the image + metadata), Enter pastes via `type_text` (the daemon
//! copies when no tool exists; images, files and formatted text: copy with their MIME types + the
//! paste key, in-process), or all marked entries one below the other. Actions: copy, paste plain,
//! mark, edit, new, name, pin, delete, pause, clear; images also open / save as, links open.

mod edit;
mod parts;
pub mod store;

pub use parts::{HTML, URIS, paths_of};

use std::path::{Path, PathBuf};

use palette_core::modes::{ActionReq, Ctx, Mode, ModeMeta, Query, Sink};
use palette_core::proto::{
    Badge, Effect, Item, ItemAction, PreviewFormat, PromptStep, StepKind, Tone, TypeHow,
};

use palette_core::fx::clip;
use palette_core::fx::type_text::{self, PasteKey};
use store::{Entry, Img, Store};

/// The row on top while nothing is kept.
const PAUSED: &str = "clip:paused";
/// A preview message may have 64 KiB.
const PREVIEW: usize = 60 * 1024;

/// Stable row id: FNV-1a of the text (the text itself can be 64 KiB).
pub fn row_id(text: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("clip:{h:016x}")
}

/// `report.pdf`, or `3 files: a.pdf, b.pdf, c.pdf`.
fn files_title(paths: &str) -> String {
    let name = |p: &str| {
        p.rsplit('/')
            .find(|n| !n.is_empty())
            .unwrap_or("/")
            .to_string()
    };
    let names: Vec<String> = paths.lines().map(name).collect();
    match names.as_slice() {
        [one] => one.clone(),
        all => title(&format!("{} files: {}", all.len(), all.join(", "))),
    }
}

/// The whole text is one address.
fn link(e: &Entry) -> Option<&str> {
    let t = e.text.trim();
    let web = ["https://", "http://"]
        .iter()
        .any(|s| t.strip_prefix(s).is_some_and(|rest| !rest.is_empty()));
    (web && !e.files && !t.contains(char::is_whitespace)).then_some(t)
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

/// `Image 1920×1080 · PNG · 240 KB`.
pub fn image_title(i: &Img) -> String {
    let kind = store::image_ext(&i.mime)
        .map_or("IMG", |e| if e == "jpg" { "JPEG" } else { e })
        .to_ascii_uppercase();
    let dims = if i.w > 0 && i.h > 0 {
        format!(" {}×{}", i.w, i.h)
    } else {
        String::new()
    };
    format!("Image{dims} · {kind} · {}", human_size(i.size))
}

fn human_size(b: u64) -> String {
    match b {
        ..1024 => format!("{b} B"),
        1024..1_048_576 => format!("{} KB", (b + 512) / 1024),
        _ => format!("{:.1} MB", b as f64 / 1_048_576.0),
    }
}

fn row_key(e: &Entry) -> String {
    match &e.img {
        Some(i) => format!("clip:img:{}", &i.hash[..16]),
        None => row_id(&e.text),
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

fn entry_title(e: &Entry) -> String {
    match (&e.name, &e.img) {
        (Some(name), _) => name.clone(),
        (None, Some(img)) => image_title(img),
        (None, None) if e.files => files_title(&e.text),
        (None, None) => title(&e.text),
    }
}

/// `pinned · 5 min ago · 12 chars`; a named entry says here what it is.
fn subtitle(e: &Entry, now: i64) -> String {
    let what = match (&e.name, &e.img) {
        (Some(_), Some(img)) => image_title(img),
        (None, Some(_)) => String::new(),
        (Some(_), None) if e.files => files_title(&e.text),
        (Some(_), None) => title(&e.text),
        (None, None) if e.files => {
            let dir = Path::new(e.text.lines().next().unwrap_or("")).parent();
            dir.map_or(String::new(), |d| d.display().to_string())
        }
        (None, None) => format!("{} chars", e.text.chars().count()),
    };
    let pinned = if e.pinned { "pinned" } else { "" };
    let all = [pinned.to_string(), age(now - e.ts), what];
    let all: Vec<String> = all.into_iter().filter(|p| !p.is_empty()).collect();
    all.join(" · ")
}

/// Rows for `query` (case-insensitive substring), most recently copied first (by `ts`, pinned
/// entries included; ties keep store order). `marked` = [`Entry::key`]s in the order of marking.
pub fn rows(entries: &[Entry], query: &str, now: i64, marked: &[String]) -> Vec<Item> {
    let q = query.trim().to_lowercase();
    let hit = |e: &&Entry| {
        let named = e
            .name
            .as_ref()
            .is_some_and(|n| n.to_lowercase().contains(&q));
        q.is_empty()
            || named
            || match &e.img {
                Some(i) => {
                    image_title(i).to_lowercase().replace('×', "x").contains(&q)
                        || image_title(i).to_lowercase().contains(&q)
                }
                None => e.text.to_lowercase().contains(&q),
            }
    };
    let mut hits: Vec<&Entry> = entries.iter().filter(hit).collect();
    hits.sort_by_key(|e| std::cmp::Reverse(e.ts));
    hits.into_iter()
        .enumerate()
        .map(|(i, e)| {
            let mark = marked.iter().position(|k| *k == e.key());
            Item {
                id: row_key(e),
                title: entry_title(e),
                subtitle: Some(subtitle(e, now)),
                section: Some("Recent".into()),
                badge: mark.map(|n| Badge {
                    text: (n + 1).to_string(),
                    tone: Tone::Info,
                }),
                // Plugin order: the host must not re-rank or filter what this mode already did.
                score: Some(-(i as f64)),
                ephemeral: true,
                preview: true,
                actions: actions(e, mark.is_some()),
                ..Item::default()
            }
        })
        .collect()
}

fn actions(e: &Entry, marked: bool) -> Vec<ItemAction> {
    let act = |id: &str, title: &str, key: &str| ItemAction {
        id: id.into(),
        title: title.into(),
        key: (!key.is_empty()).then(|| key.into()),
        ..Default::default()
    };
    let mut v = vec![act("copy", "Copy", "ctrl+c")];
    if e.html.is_some() {
        v.push(act("plain", "Paste without formatting", "shift+enter"));
    } else if e.files {
        v.push(act("plain", "Paste the path", "shift+enter"));
    }
    if e.img.is_none() {
        let title = if marked {
            "Take the mark away"
        } else {
            "Mark, to paste several at once"
        };
        v.push(act("mark", title, "ctrl+m"));
        if link(e).is_some() {
            v.push(act("link", "Open link", "ctrl+o"));
        }
        if !e.files {
            v.push(act("edit", "Edit", "ctrl+e"));
        }
    }
    v.push(act("new", "Write a new entry", "ctrl+n"));
    v.push(act("name", "Name…", "ctrl+t"));
    v.push(act("pin", if e.pinned { "Unpin" } else { "Pin" }, "ctrl+p"));
    v.push(act("delete", "Delete", "ctrl+d"));
    if e.img.is_some() {
        v.push(act("open", "Open image", "ctrl+o"));
        v.push(act("save", "Save as… (download dir)", "ctrl+s"));
    }
    v.push(act("pause", "Stop keeping what I copy", ""));
    v.push(ItemAction {
        confirm: Some("Clear the clipboard history?".into()),
        destructive: true,
        ..act("clear", "Clear history (keeps pinned)", "")
    });
    v
}

fn paused_row() -> Item {
    Item {
        id: PAUSED.into(),
        title: "What you copy is not kept now".into(),
        subtitle: Some("Enter: keep it again".into()),
        score: Some(1.0),
        ephemeral: true,
        ..Item::default()
    }
}

/// Preview markdown of an image entry: the picture (the UI serves `file://` blobs of the store
/// dir only) and its metadata.
pub fn image_preview(file: &Path, i: &Img, now: i64, ts: i64) -> String {
    format!(
        "![{}]({})\n\n- {}\n- copied {}\n- file `{}…{}`",
        image_title(i),
        parts::uri(file),
        image_title(i),
        age(now - ts),
        &i.hash[..12],
        file.extension()
            .map_or(String::new(), |e| format!(".{}", e.to_string_lossy()))
    )
}

/// `clipboard-2026-12-15T10-30-00.png` from the copy time (UTC).
fn save_name(i: &Img, ts: i64) -> String {
    let t = jiff::Timestamp::from_second(ts)
        .map(|t| t.strftime("%Y-%m-%dT%H-%M-%S").to_string())
        .unwrap_or_else(|_| i.hash[..12].to_string());
    format!(
        "clipboard-{t}.{}",
        store::image_ext(&i.mime).unwrap_or("img")
    )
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
    paste: PasteKey,
    /// [`Entry::key`]s in the order of marking; they paste together.
    marked: Vec<String>,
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
        self.visible().into_iter().find(|e| row_key(e) == id)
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
        let mut rows = rows(&self.visible(), &q.text, now(), &self.marked);
        if q.text.trim().is_empty() && store::paused(&self.file) {
            rows.insert(0, paused_row());
        }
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
            Some(Entry {
                img: Some(i), ts, ..
            }) => {
                let md = image_preview(&store::blob_path(&self.file, &i), &i, now(), ts);
                sink.preview(item, None, PreviewFormat::Md, md, Vec::new())
            }
            Some(mut e) => {
                if e.text.len() > PREVIEW {
                    e.text.truncate(e.text.floor_char_boundary(PREVIEW));
                    e.text.push('…');
                }
                sink.preview(item, None, PreviewFormat::Plain, e.text, Vec::new())
            }
            None => sink.done(None),
        }
    }

    /// Marks are of one visit: later nobody remembers them.
    fn closed(&mut self) {
        self.marked.clear();
    }

    fn action(&mut self, a: &ActionReq, sink: Sink) {
        let id = a.item.as_deref().unwrap_or("");
        if id == PAUSED {
            return match store::set_paused(&self.file, false) {
                Ok(()) => sink.done(Some("What you copy is kept again".into())),
                Err(e) => sink.error(e.to_string()),
            };
        }
        let entry = self.find(id);
        // A toast keeps the palette open and lists again.
        let changed = |done: std::io::Result<()>, toast: &str| match done {
            Ok(()) => sink.done(Some(toast.into())),
            Err(e) => sink.error(format!("could not save: {e}")),
        };
        match (a.action.as_str(), entry) {
            ("clear", _) => changed(Store::update(&self.file, Store::clear_unpinned), "Cleared"),
            ("pause", _) => changed(
                store::set_paused(&self.file, true),
                "What you copy is not kept any more",
            ),
            ("new", _) => {
                edit::start(&self.file, None, String::new(), self.max, self.days);
                sink.done(None);
            }
            ("default" | "copy", _) if !self.marked.is_empty() => {
                let text = self.marked_text();
                self.give(a.action == "copy", text, sink);
            }
            ("pin", Some(e)) => changed(
                Store::update(&self.file, |s| s.toggle_pin(&e.key())),
                if e.pinned {
                    "Not pinned any more"
                } else {
                    "Pinned"
                },
            ),
            ("delete", Some(e)) => {
                self.marked.retain(|k| *k != e.key());
                changed(Store::update(&self.file, |s| s.remove(&e.key())), "Deleted");
            }
            ("name", Some(e)) => sink.prompt(
                "Name of the entry",
                "named",
                a.item.clone(),
                vec![PromptStep {
                    name: "name".into(),
                    label: "Name, to find it by; empty takes it away".into(),
                    kind: StepKind::Text,
                    placeholder: Some(entry_title(&Entry {
                        name: None,
                        ..e.clone()
                    })),
                    value: e.name,
                    choices: Vec::new(),
                    word: None,
                }],
            ),
            ("named", Some(e)) => {
                let name = a.inputs.get("name").map_or("", |n| n.trim());
                changed(
                    Store::update(&self.file, |s| s.rename(&e.key(), name)),
                    if name.is_empty() {
                        "Without a name"
                    } else {
                        "Named and pinned"
                    },
                );
            }
            (
                action,
                Some(Entry {
                    img: Some(i), ts, ..
                }),
            ) => self.image_action(action, &i, ts, sink),
            ("mark", Some(e)) => {
                let key = e.key().into_owned();
                match self.marked.iter().position(|k| *k == key) {
                    Some(i) => drop(self.marked.remove(i)),
                    None => self.marked.push(key),
                }
                sink.done(Some(match self.marked.len() {
                    0 => "Nothing marked".into(),
                    n => format!("{n} marked: Enter pastes them one below the other"),
                }));
            }
            ("link", Some(e)) => {
                if let Some(url) = link(&e) {
                    sink.effect(Effect::OpenUrl { url: url.into() });
                }
                sink.done(None);
            }
            ("edit", Some(e)) => {
                let old = Some(e.key().into_owned());
                edit::start(&self.file, old, e.text, self.max, self.days);
                sink.done(None);
            }
            ("plain", Some(e)) => self.give(false, e.text, sink),
            (action, Some(e)) => match parts::parts(&self.file, &e) {
                Some(parts) => self.give_parts(action == "copy", parts, &e, sink),
                None => self.give(action == "copy", e.text, sink),
            },
            _ => sink.done(None),
        }
    }
}

impl Clipboard {
    /// The marked texts, one below the other.
    fn marked_text(&self) -> String {
        let all = self.visible();
        let marked = self.marked.iter();
        let texts = marked.filter_map(|k| all.iter().find(|e| e.key() == k.as_str()));
        let texts: Vec<&str> = texts.map(|e| e.text.trim_end_matches('\n')).collect();
        texts.join("\n")
    }

    /// Paste `text`, or only copy it.
    fn give(&self, copy: bool, text: String, sink: Sink) {
        if copy {
            sink.effect(Effect::Copy {
                text,
                keep: false,
                secret: false,
            });
            return sink.done(Some("Copied".into()));
        }
        sink.effect(Effect::TypeText {
            text,
            how: TypeHow::Paste,
        });
        sink.done(None);
    }

    /// [`Clipboard::give`] in all formats (in-process: no effect carries them).
    fn give_parts(&self, copy: bool, parts: clip::Parts, e: &Entry, sink: Sink) {
        if e.files && !e.text.lines().any(|p| Path::new(p).exists()) {
            return sink.error("The files are not there any more");
        }
        let done = if copy {
            clip::copy_parts(parts, &e.text).map(|()| Some("Copied".into()))
        } else {
            type_text::paste_parts(parts, &e.text, self.paste).map(|_| None)
        };
        match done {
            Ok(toast) => sink.done(toast),
            Err(e) => sink.error(e),
        }
    }

    /// Enter / copy / open / save of an image entry (in-process: no effect carries bytes).
    fn image_action(&self, action: &str, i: &Img, ts: i64, sink: Sink) {
        use palette_core::fx::{open, save};
        let file = store::blob_path(&self.file, i);
        if !matches!(action, "open" | "save") {
            store::skip_next_image(&i.hash);
        }
        let res = match action {
            "copy" => clip::copy_file(&file, &i.mime).map(|()| Some("Copied".into())),
            "open" => open::open_path(&file).map(|()| None),
            "save" => std::fs::read(&file)
                .map_err(|e| format!("could not read {}: {e}", file.display()))
                .and_then(|b| save::save_bytes_as(&save_name(i, ts), &b))
                .map(|p| Some(format!("Saved to {}", p.display()))),
            _ => type_text::paste_file(&file, &i.mime, self.paste).map(|_| None),
        };
        match res {
            Ok(msg) => sink.done(msg),
            Err(e) => sink.error(e),
        }
    }
}

/// Registry constructor (signature frozen).
pub fn new(ctx: Ctx) -> Box<dyn Mode> {
    let file = ctx.paths.state.join("clipboard.json");
    let settings = std::fs::read_to_string(ctx.paths.settings_file())
        .ok()
        .and_then(|t| palette_core::settings::Settings::parse(&t).ok())
        .unwrap_or_default();
    let paste = PasteKey::parse(settings.input.paste_key.as_deref()).unwrap_or_default();
    let cfg = settings.clipboard;
    Box::new(Clipboard {
        meta: ctx.meta,
        file,
        history: cfg.history != Some(false),
        max: cfg
            .max
            .filter(|m| (1..=1000).contains(m))
            .map_or(store::DEFAULT_MAX, |m| m as usize),
        days: cfg.days.unwrap_or(store::DEFAULT_DAYS),
        paste,
        marked: Vec::new(),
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
            paste: PasteKey::default(),
            marked: Vec::new(),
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
    fn rows_are_ephemeral_newest_first_and_filtered() {
        let mut s = Store::default();
        s.add("alpha one", 10, 9, 7);
        s.add("beta two\nsecond line", 20, 9, 7);
        s.add("gamma", 30, 9, 7);
        s.toggle_pin("alpha one");
        // store order out of step with the timestamps: rows still follow `ts`
        s.entries.swap(0, 2);
        let r = rows(&s.entries, "", 100, &[]);
        let titles: Vec<_> = r.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(titles, ["gamma", "beta two…", "alpha one"]);
        assert!(r.iter().all(|i| i.section.as_deref() == Some("Recent")));
        assert!(r[2].subtitle.as_deref().unwrap().starts_with("pinned · "));
        assert!(
            r.iter()
                .all(|i| i.ephemeral && i.preview && i.score.is_some())
        );
        let f = rows(&s.entries, "TWO", 100, &[]);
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

    /// What one action answers.
    fn run(m: &mut Clipboard, action: &str, item: &str, name: Option<&str>) -> Vec<PluginMsg> {
        let (sink, rx) = Sink::pair(2, "clipboard");
        let name = name.map(|n| ("name".to_string(), n.to_string()));
        let req = ActionReq {
            id: 2,
            action: action.into(),
            item: Some(item.into()),
            inputs: name.into_iter().collect(),
        };
        m.action(&req, sink);
        msgs(&rx)
    }

    fn listed(m: &mut Clipboard, q: &str) -> Vec<Item> {
        let (sink, rx) = Sink::pair(1, "clipboard");
        let text = q.to_string();
        m.query(
            &Query {
                text,
                ..Default::default()
            },
            sink,
        );
        let all = msgs(&rx).into_iter().flat_map(|p| match p {
            PluginMsg::Items { items, .. } => items,
            _ => Vec::new(),
        });
        all.collect()
    }

    fn pasted(msgs: &[PluginMsg]) -> &str {
        match &msgs[0] {
            PluginMsg::Effect {
                effect: Effect::TypeText { text, .. },
                ..
            } => text,
            o => panic!("{o:?}"),
        }
    }

    #[test]
    fn marked_entries_paste_together_in_their_order() {
        let d = tempfile::tempdir().unwrap();
        let mut m = mode(d.path());
        for (i, t) in ["one\n", "two", "three"].iter().enumerate() {
            Store::record(&m.file, t, now() - 9 + i as i64, 9, 7).unwrap();
        }
        let (one, two, three) = (row_id("one\n"), row_id("two"), row_id("three"));
        run(&mut m, "mark", &three, None);
        run(&mut m, "mark", &two, None);
        let done = run(&mut m, "mark", &one, None);
        assert!(matches!(&done[0], PluginMsg::Done { toast: Some(t), .. } if t.starts_with("3 ")));
        run(&mut m, "mark", &two, None);
        let badge = |i: &Item| i.badge.as_ref().map(|b| b.text.clone());
        let badges: Vec<_> = listed(&mut m, "").iter().map(badge).collect();
        assert_eq!(badges, [Some("1".into()), None, Some("2".into())]);
        // Enter on any row
        assert_eq!(pasted(&run(&mut m, "default", &two, None)), "three\none");
        m.closed();
        assert_eq!(pasted(&run(&mut m, "default", &two, None)), "two");
    }

    #[test]
    fn a_name_is_shown_found_and_pins() {
        let d = tempfile::tempdir().unwrap();
        let mut m = mode(d.path());
        Store::record(&m.file, "DE12 3456", now(), 9, 7).unwrap();
        let id = row_id("DE12 3456");
        let ask = run(&mut m, "name", &id, None);
        assert!(matches!(&ask[0], PluginMsg::Prompt { action, steps, .. }
            if action == "named" && steps[0].placeholder.as_deref() == Some("DE12 3456")));
        run(&mut m, "named", &id, Some("My IBAN"));
        let found = &listed(&mut m, "iban")[0];
        assert_eq!(found.title, "My IBAN");
        let sub = found.subtitle.as_deref();
        assert_eq!(sub, Some("pinned · just now · DE12 3456"));
        assert_eq!(listed(&mut m, "3456").len(), 1);
        assert_eq!(pasted(&run(&mut m, "default", &id, None)), "DE12 3456");
    }

    #[test]
    fn pause_shows_a_row_that_ends_it() {
        let d = tempfile::tempdir().unwrap();
        let mut m = mode(d.path());
        Store::record(&m.file, "a", now(), 9, 7).unwrap();
        run(&mut m, "pause", &row_id("a"), None);
        assert!(store::paused(&m.file));
        let ids: Vec<String> = listed(&mut m, "").into_iter().map(|i| i.id).collect();
        assert_eq!(ids, [PAUSED.to_string(), row_id("a")]);
        assert_eq!(listed(&mut m, "a").len(), 1);
        run(&mut m, "default", PAUSED, None);
        assert!(!store::paused(&m.file));
        assert_eq!(listed(&mut m, "").len(), 1);
    }

    #[test]
    fn files_links_and_formatted_text() {
        let d = tempfile::tempdir().unwrap();
        let mut m = mode(d.path());
        let gone = ["/gone/a.pdf".to_string(), "/gone/b.pdf".to_string()];
        Store::record_files(&m.file, &gone, now() - 3, 9, 7).unwrap();
        Store::record_html(&m.file, "hi", b"<b>hi</b>", now() - 2, 9, 7).unwrap();
        Store::record(&m.file, "https://a.b/c ", now() - 1, 9, 7).unwrap();
        let r = listed(&mut m, "");
        let has = |i: &Item, id: &str| i.actions.iter().any(|a| a.id == id);
        assert!(has(&r[0], "link") && !has(&r[0], "plain"));
        assert!(has(&r[1], "plain") && !has(&r[1], "link"));
        assert_eq!(r[2].title, "2 files: a.pdf, b.pdf");
        assert!(r[2].subtitle.as_deref().unwrap().ends_with("· /gone"));
        assert!(!has(&r[2], "edit"));
        let open = run(&mut m, "link", &r[0].id, None);
        assert!(
            matches!(&open[0], PluginMsg::Effect { effect: Effect::OpenUrl { url }, .. }
            if url == "https://a.b/c")
        );
        assert_eq!(pasted(&run(&mut m, "plain", &r[1].id, None)), "hi");
        let paste = run(&mut m, "default", &r[2].id, None);
        assert!(matches!(&paste[0], PluginMsg::Error { .. }), "{paste:?}");
        assert_eq!(
            pasted(&run(&mut m, "plain", &r[2].id, None)),
            gone.join("\n")
        );
        for text in ["see https://a.b", "https://", "http"] {
            assert_eq!(link(&Entry::text(text, 0)), None);
        }
    }

    #[test]
    fn image_rows_preview_and_actions() {
        let d = tempfile::tempdir().unwrap();
        let mut m = mode(d.path());
        let png = store::tests::png(1920, 1080, 7);
        let img = Store::record_image(&m.file, &png, "image/png", now() - 5, 9, 7)
            .unwrap()
            .unwrap();
        Store::record(&m.file, "some text", now(), 9, 7).unwrap();
        let s = Store::load(&m.file);
        let r = rows(&s.entries, "", now(), &[]);
        assert_eq!(r[1].title, "Image 1920×1080 · PNG · 33 B");
        assert_eq!(r[1].subtitle.as_deref(), Some("just now"));
        let id = r[1].id.clone();
        assert!(id.starts_with("clip:img:"));
        let ids: Vec<&str> = r[1].actions.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "copy", "new", "name", "pin", "delete", "open", "save", "pause", "clear"
            ]
        );
        assert!(
            !r[0].actions.iter().any(|a| a.id == "open"),
            "text rows: no open"
        );
        // query matches the kind and the size, 1920x1080 typed with an x
        assert_eq!(rows(&s.entries, "png", now(), &[]).len(), 1);
        assert_eq!(rows(&s.entries, "1920x1080", now(), &[]).len(), 1);
        assert_eq!(rows(&s.entries, "image", now(), &[]).len(), 1);
        // preview = markdown with the blob as a file:// image
        let (sink, rx) = Sink::pair(1, "clipboard");
        m.preview(&id, sink);
        match &msgs(&rx)[0] {
            PluginMsg::Preview { text, format, .. } => {
                assert_eq!(*format, PreviewFormat::Md);
                let blob = store::blob_path(&m.file, &img);
                assert!(
                    text.starts_with(&format!(
                        "![Image 1920×1080 · PNG · 33 B](file://{})",
                        blob.display()
                    )),
                    "{text}"
                );
            }
            o => panic!("{o:?}"),
        }
        // pin and delete go by key; delete removes the blob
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
        act(&mut m, "pin");
        assert!(
            Store::load(&m.file)
                .entries
                .iter()
                .any(|e| e.pinned && e.img.is_some())
        );
        act(&mut m, "delete");
        assert_eq!(Store::load(&m.file).entries.len(), 1);
        assert!(!store::blob_path(&m.file, &img).exists());
    }

    #[test]
    fn image_titles_and_save_names() {
        let i = Img {
            hash: "a".repeat(64),
            mime: "image/jpeg".into(),
            w: 0,
            h: 0,
            size: 3 * 1_048_576 + 100_000,
        };
        assert_eq!(image_title(&i), "Image · JPEG · 3.1 MB");
        assert_eq!(human_size(245_760), "240 KB");
        assert_eq!(save_name(&i, 0), "clipboard-1970-01-01T00-00-00.jpg");
        assert_eq!(
            parts::uri(Path::new("/home/a b/ü.png")),
            "file:///home/a%20b/%C3%BC.png"
        );
    }
}
