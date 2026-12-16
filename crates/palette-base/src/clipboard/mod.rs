//! Built-in mode `v` (id `clipboard`): history of text and image copies (plan palette-7 F3). The
//! watcher in `magic-palette` records into [`store::Store`]; this mode lists it (ephemeral rows,
//! preview = the full text, or the image + metadata), Enter pastes via `type_text` (the daemon
//! copies when no tool exists; images: copy with their MIME type + the paste key, in-process),
//! actions pin / copy / delete / clear, images also open / save as.

pub mod store;

use std::path::{Path, PathBuf};

use palette_core::modes::{ActionReq, Ctx, Mode, ModeMeta, Query, Sink};
use palette_core::proto::{Effect, Item, ItemAction, PreviewFormat, TypeHow};

use palette_core::fx::type_text::PasteKey;
use store::{Entry, Img, Store};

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

/// Rows for `query` (case-insensitive substring), most recently copied first (by `ts`, pinned
/// entries included; ties keep store order).
pub fn rows(entries: &[Entry], query: &str, now: i64) -> Vec<Item> {
    let q = query.trim().to_lowercase();
    let hit = |e: &&Entry| {
        q.is_empty()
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
        .map(|(i, e)| Item {
            id: row_key(e),
            title: match &e.img {
                Some(img) => image_title(img),
                None => title(&e.text),
            },
            subtitle: Some(format!(
                "{}{}",
                if e.pinned { "pinned · " } else { "" },
                match &e.img {
                    Some(_) => age(now - e.ts),
                    None => format!("{} · {} chars", age(now - e.ts), e.text.chars().count()),
                }
            )),
            section: Some("Recent".into()),
            // Plugin order: the host must not re-rank or filter what this mode already did.
            score: Some(-(i as f64)),
            ephemeral: true,
            preview: true,
            actions: actions(e),
            ..Item::default()
        })
        .collect()
}

fn actions(e: &Entry) -> Vec<ItemAction> {
    let mut v = vec![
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
    ];
    if e.img.is_some() {
        v.push(ItemAction {
            id: "open".into(),
            title: "Open image".into(),
            key: Some("ctrl+o".into()),
            ..Default::default()
        });
        v.push(ItemAction {
            id: "save".into(),
            title: "Save as… (download dir)".into(),
            key: Some("ctrl+s".into()),
            ..Default::default()
        });
    }
    v.push(ItemAction {
        id: "clear".into(),
        title: "Clear history (keeps pinned)".into(),
        confirm: Some("Clear the clipboard history?".into()),
        destructive: true,
        ..Default::default()
    });
    v
}

/// Preview markdown of an image entry: the picture (the UI serves `file://` blobs of the store
/// dir only) and its metadata.
pub fn image_preview(file: &Path, i: &Img, now: i64, ts: i64) -> String {
    format!(
        "![{}]({})\n\n- {}\n- copied {}\n- file `{}…{}`",
        image_title(i),
        file_url(file),
        image_title(i),
        age(now - ts),
        &i.hash[..12],
        file.extension()
            .map_or(String::new(), |e| format!(".{}", e.to_string_lossy()))
    )
}

/// `file://` URL of an absolute path, bytes outside `A-Za-z0-9/._~-` percent-encoded.
pub fn file_url(p: &Path) -> String {
    let mut u = String::from("file://");
    for b in p.to_string_lossy().bytes() {
        if b.is_ascii_alphanumeric() || b"/._~-".contains(&b) {
            u.push(b as char);
        } else {
            u.push_str(&format!("%{b:02X}"));
        }
    }
    u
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
            Some(Entry {
                img: Some(i), ts, ..
            }) => {
                let md = image_preview(&store::blob_path(&self.file, &i), &i, now(), ts);
                sink.preview(item, None, PreviewFormat::Md, md, Vec::new())
            }
            Some(e) => sink.preview(item, None, PreviewFormat::Plain, e.text, Vec::new()),
            None => sink.done(None),
        }
    }

    fn action(&mut self, a: &ActionReq, sink: Sink) {
        let id = a.item.as_deref().unwrap_or("");
        let entry = self.find(id);
        if let Some(Entry {
            img: Some(i), ts, ..
        }) = &entry
            && a.action != "pin"
            && a.action != "delete"
            && a.action != "clear"
        {
            return self.image_action(&a.action, i, *ts, sink);
        }
        match (a.action.as_str(), entry) {
            ("clear", _) => {
                let _ = Store::update(&self.file, Store::clear_unpinned);
                sink.done(Some("Cleared".into()));
            }
            ("pin", Some(e)) => {
                let _ = Store::update(&self.file, |s| s.toggle_pin(&e.key()));
                sink.send(palette_core::proto::PluginMsg::Effect {
                    rid: None,
                    effect: Effect::Refresh {
                        mode: "clipboard".into(),
                    },
                });
                sink.done(None);
            }
            ("delete", Some(e)) => {
                let _ = Store::update(&self.file, |s| s.remove(&e.key()));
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

impl Clipboard {
    /// Enter / copy / open / save of an image entry (in-process: no effect carries bytes).
    fn image_action(&self, action: &str, i: &Img, ts: i64, sink: Sink) {
        use palette_core::fx::{clip, open, save, type_text};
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
        let r = rows(&s.entries, "", 100);
        let titles: Vec<_> = r.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(titles, ["gamma", "beta two…", "alpha one"]);
        assert!(r.iter().all(|i| i.section.as_deref() == Some("Recent")));
        assert!(r[2].subtitle.as_deref().unwrap().starts_with("pinned · "));
        assert!(
            r.iter()
                .all(|i| i.ephemeral && i.preview && i.score.is_some())
        );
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
        let r = rows(&s.entries, "", now());
        assert_eq!(r[1].title, "Image 1920×1080 · PNG · 33 B");
        assert_eq!(r[1].subtitle.as_deref(), Some("just now"));
        let id = r[1].id.clone();
        assert!(id.starts_with("clip:img:"));
        let ids: Vec<&str> = r[1].actions.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["copy", "pin", "delete", "open", "save", "clear"]);
        assert!(
            !r[0].actions.iter().any(|a| a.id == "open"),
            "text rows: no open"
        );
        // query matches the kind and the size, 1920x1080 typed with an x
        assert_eq!(rows(&s.entries, "png", now()).len(), 1);
        assert_eq!(rows(&s.entries, "1920x1080", now()).len(), 1);
        assert_eq!(rows(&s.entries, "image", now()).len(), 1);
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
            file_url(Path::new("/home/a b/ü.png")),
            "file:///home/a%20b/%C3%BC.png"
        );
    }
}
