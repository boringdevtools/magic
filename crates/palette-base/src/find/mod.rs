//! Built-in mode `find` (`>gr`): file names and contents in the folders of `[search]` in
//! `palette.toml` (default: the existing ones of ~/Documents, ~/notes, ~/Notes, ~/Desktop).
//!
//! The folders are walked once into a name index (`walk.rs`; `.git`, `node_modules`, `target`,
//! hidden entries, `[search] exclude` globs and simple `.gitignore` lines left out), rebuilt when
//! older than [`INDEX_TTL`]. Each query runs on a thread after a short pause: names come from the
//! index at once (`more`), then the text files (no NUL in the first 8 KiB, UTF-8, at most
//! `max_size_kb`) are read and searched for the whole query, ignoring case, with `more` every
//! [`BATCH`]; the final list comes as `items`. A newer query bumps a generation counter and the
//! older thread stops at the next file. Enter: name hit = default app, line hit = `$VISUAL` /
//! `$EDITOR` `+<line>` in a terminal. Actions: copy path, reveal, open in the palette editor.

pub mod walk;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use palette_core::modes::{ActionReq, Ctx, Mode, ModeMeta, Query, Sink};
use palette_core::proto::{Effect, Item, ItemAction, PreviewFormat};
use palette_core::settings::{SearchCfg, Settings};

use walk::{Entry, Rules};

/// The index is rebuilt by the first query after this.
const INDEX_TTL: Duration = Duration::from_secs(60);
/// Entries indexed at most (names and folders).
const INDEX_CAP: usize = 200_000;
/// Name rows at most.
const NAMES: usize = 30;
/// Line rows at most, and per file.
const LINES: usize = 60;
const LINES_PER_FILE: usize = 3;
/// Content search needs at least this many characters.
const MIN_CONTENT: usize = 2;
/// Contents larger than this are skipped (default `max_size_kb`).
const MAX_SIZE_KB: u64 = 1024;
/// Typing pause before a query starts working.
const PAUSE: Duration = Duration::from_millis(40);
/// A partial list goes out at most this often.
const BATCH: Duration = Duration::from_millis(80);
/// The content search stops here with what it has.
const TIME_LIMIT: Duration = Duration::from_secs(5);
/// Preview lines before a matched line.
const CONTEXT: usize = 5;

/// The mode's settings with defaults applied.
#[derive(Debug, Clone, PartialEq)]
struct Config {
    roots: Vec<PathBuf>,
    rules: Rules,
    max_size: u64,
    home: PathBuf,
}

impl Config {
    fn from(cfg: &SearchCfg, home: &Path) -> Config {
        let roots = match &cfg.dirs {
            Some(d) => d.iter().map(|d| walk::expand(d, home)).collect(),
            None => ["Documents", "notes", "Notes", "Desktop"]
                .iter()
                .map(|d| home.join(d))
                .filter(|p| p.is_dir())
                .collect(),
        };
        Config {
            roots,
            rules: Rules {
                hidden: cfg.hidden.unwrap_or(false),
                exclude: cfg.exclude.clone(),
            },
            max_size: cfg.max_size_kb.unwrap_or(MAX_SIZE_KB).saturating_mul(1024),
            home: home.to_path_buf(),
        }
    }

    fn where_(&self) -> String {
        let home = self.home.to_string_lossy();
        self.roots
            .iter()
            .map(|r| tidy(&r.to_string_lossy(), &home))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[derive(Default)]
struct Shared {
    generation: AtomicU64,
    index: Mutex<Option<(Instant, Arc<Vec<Entry>>)>>,
}

impl Shared {
    fn index(&self, cfg: &Config, generation: u64) -> Arc<Vec<Entry>> {
        let mut slot = self.index.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((at, idx)) = slot.as_ref()
            && at.elapsed() < INDEX_TTL
        {
            return idx.clone();
        }
        // A newer query takes over the walk; a cut walk is not kept.
        let stale = || self.generation.load(Ordering::SeqCst) != generation;
        let idx = Arc::new(walk::walk(&cfg.roots, &cfg.rules, INDEX_CAP, &stale));
        if !stale() {
            *slot = Some((Instant::now(), idx.clone()));
        }
        idx
    }
}

/// `/home/me/x` -> `~/x`.
fn tidy(path: &str, home: &str) -> String {
    if !home.is_empty() && (path == home || path.starts_with(&format!("{home}/"))) {
        format!("~{}", &path[home.len()..])
    } else {
        path.to_string()
    }
}

/// A row id: `f:<path>` for a name, `l:<line>:<path>` for a line.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Id {
    Name(PathBuf),
    Line(usize, PathBuf),
}

impl Id {
    fn parse(id: &str) -> Option<Id> {
        let id = if let Some(p) = id.strip_prefix("f:") {
            Id::Name(p.into())
        } else {
            let (n, p) = id.strip_prefix("l:")?.split_once(':')?;
            Id::Line(n.parse().ok()?, p.into())
        };
        id.path().is_absolute().then_some(id)
    }

    fn path(&self) -> &Path {
        match self {
            Id::Name(p) | Id::Line(_, p) => p,
        }
    }
}

fn actions(dir: bool) -> Vec<ItemAction> {
    let mut v = vec![
        ItemAction {
            id: "copy_path".into(),
            title: "Copy path".into(),
            ..Default::default()
        },
        ItemAction {
            id: "reveal".into(),
            title: "Reveal in the file manager".into(),
            ..Default::default()
        },
    ];
    if !dir {
        v.push(ItemAction {
            id: "edit".into(),
            title: "Open in the palette editor".into(),
            ..Default::default()
        });
    }
    v
}

fn folder_and_name(path: &Path, home: &str) -> (String, String) {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let folder = path
        .parent()
        .map(|p| tidy(&p.to_string_lossy(), home))
        .unwrap_or_default();
    (folder, name)
}

fn name_item(e: &Entry, home: &str) -> Item {
    let (folder, name) = folder_and_name(&e.path, home);
    let mut it = Item::new(
        format!("f:{}", e.path.display()),
        if e.dir { format!("{name}/") } else { name },
    );
    it.subtitle = Some(folder);
    it.section = Some("Names".into());
    it.score = Some(0.0);
    it.preview = !e.dir;
    it.actions = actions(e.dir);
    it
}

fn line_item(path: &Path, hit: &walk::LineHit, home: &str) -> Item {
    let (folder, name) = folder_and_name(path, home);
    let mut it = Item::new(
        format!("l:{}:{}", hit.line, path.display()),
        if hit.text.is_empty() {
            format!("{name}:{}", hit.line)
        } else {
            hit.text.clone()
        },
    );
    it.subtitle = Some(format!("{folder}/{name}:{}", hit.line));
    it.section = Some("Contents".into());
    it.score = Some(0.0);
    it.preview = true;
    it.actions = actions(false);
    it
}

/// Name rows for `query`, best first.
fn names(idx: &[Entry], query: &str, home: &str) -> Vec<Item> {
    let terms = walk::terms(query);
    let mut scored: Vec<(u32, &Entry)> = idx
        .iter()
        .filter_map(|e| walk::name_score(e, &terms).map(|s| (s, e)))
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.lower.cmp(&b.1.lower)));
    scored
        .into_iter()
        .take(NAMES)
        .map(|(_, e)| name_item(e, home))
        .collect()
}

/// Reads a file of at most `max` bytes.
fn read_small(path: &Path, max: u64) -> Option<Vec<u8>> {
    use std::io::Read;
    let f = std::fs::File::open(path).ok()?;
    if !f.metadata().ok()?.is_file() {
        return None;
    }
    let mut b = Vec::new();
    f.take(max + 1).read_to_end(&mut b).ok()?;
    (b.len() as u64 <= max).then_some(b)
}

/// The whole search for one query; `stale` stops it (no answer then).
fn run(cfg: &Config, shared: &Shared, generation: u64, text: &str, sink: &Sink) {
    let stale = || shared.generation.load(Ordering::SeqCst) != generation;
    std::thread::sleep(PAUSE);
    if stale() {
        return sink.items(Vec::new()); // nobody listens to this id any more
    }
    if cfg.roots.is_empty() {
        return sink.empty(
            "No folders to search: set [search] dirs in palette.toml (default ~/Documents, ~/notes)",
        );
    }
    let idx = shared.index(cfg, generation);
    if stale() {
        return sink.items(Vec::new());
    }
    let home = cfg.home.to_string_lossy().into_owned();
    let mut rows = names(&idx, text, &home);
    let needle = text.trim().to_lowercase();
    if needle.chars().count() < MIN_CONTENT {
        return finish(rows, cfg, sink);
    }
    sink.more(rows.clone(), true);
    let started = Instant::now();
    let mut sent = Instant::now();
    let mut lines = 0;
    let mut dirty = false;
    for e in idx.iter().filter(|e| !e.dir && e.size <= cfg.max_size) {
        if stale() {
            return sink.items(Vec::new());
        }
        if lines >= LINES || started.elapsed() > TIME_LIMIT {
            break;
        }
        let Some(bytes) = read_small(&e.path, cfg.max_size) else {
            continue;
        };
        let Some(text) = walk::sniff_text(&bytes) else {
            continue;
        };
        for hit in walk::find_lines(text, &needle, LINES_PER_FILE.min(LINES - lines)) {
            rows.push(line_item(&e.path, &hit, &home));
            lines += 1;
            dirty = true;
        }
        if dirty && sent.elapsed() >= BATCH {
            sink.more(rows.clone(), true);
            sent = Instant::now();
            dirty = false;
        }
    }
    finish(rows, cfg, sink)
}

fn finish(rows: Vec<Item>, cfg: &Config, sink: &Sink) {
    if rows.is_empty() {
        sink.empty(format!("Nothing found in {}", cfg.where_()));
    } else {
        sink.items(rows);
    }
}

/// Preview text: the file from a few lines before `line` (1 = the start).
fn preview_text(path: &Path, line: usize) -> Option<(PreviewFormat, String)> {
    let (format, text) = crate::files::preview_of(path)?;
    if line <= CONTEXT + 1 {
        return Some((format, text));
    }
    let from = line - CONTEXT - 1;
    let rest: Vec<&str> = text.lines().skip(from).collect();
    if rest.is_empty() {
        return Some((format, text));
    }
    Some((
        PreviewFormat::Plain,
        format!("… line {}\n{}", from + 1, rest.join("\n")),
    ))
}

/// Argv for Enter on a row.
fn open_argv(id: &Id) -> Effect {
    let p = id.path().to_string_lossy().into_owned();
    match id {
        Id::Name(_) => Effect::RunBackground {
            argv: vec![crate::files::opener().into(), p],
            notify: false,
        },
        Id::Line(n, _) => Effect::RunTerminal {
            argv: vec![
                "sh".into(),
                "-c".into(),
                "exec ${VISUAL:-${EDITOR:-vi}} \"+$2\" \"$1\"".into(),
                "sh".into(),
                p,
                n.to_string(),
            ],
        },
    }
}

struct Find {
    meta: ModeMeta,
    cfg: Arc<Config>,
    shared: Arc<Shared>,
}

/// Registry constructor (signature frozen).
pub fn new(ctx: Ctx) -> Box<dyn Mode> {
    let cfg = std::fs::read_to_string(ctx.paths.settings_file())
        .ok()
        .and_then(|t| Settings::parse(&t).ok())
        .map(|s| s.search)
        .unwrap_or_default();
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    Box::new(Find {
        meta: ctx.meta,
        cfg: Arc::new(Config::from(&cfg, &home)),
        shared: Arc::default(),
    })
}

impl Mode for Find {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }

    fn query(&mut self, q: &Query, sink: Sink) {
        let generation = self.shared.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let text = q.text.trim().to_string();
        if text.is_empty() {
            let w = self.cfg.where_();
            return sink.empty(if w.is_empty() {
                "No folders to search: set [search] dirs in palette.toml".to_string()
            } else {
                format!("Type a file name or text to find in {w}")
            });
        }
        let (cfg, shared) = (self.cfg.clone(), self.shared.clone());
        std::thread::spawn(move || run(&cfg, &shared, generation, &text, &sink));
    }

    fn preview(&mut self, item: &str, sink: Sink) {
        let Some(id) = Id::parse(item) else {
            return sink.done(None);
        };
        let line = match &id {
            Id::Line(n, _) => *n,
            Id::Name(_) => 1,
        };
        match preview_text(id.path(), line) {
            Some((format, text)) => {
                let name = id
                    .path()
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned());
                sink.preview(item, name, format, text, Vec::new());
            }
            None => sink.done(None),
        }
    }

    fn action(&mut self, a: &ActionReq, sink: Sink) {
        let Some(id) = a.item.as_deref().and_then(Id::parse) else {
            return sink.error(format!(
                "unknown item {}",
                a.item.as_deref().unwrap_or_default()
            ));
        };
        let path = id.path().to_string_lossy().into_owned();
        let effect = match a.action.as_str() {
            "copy_path" => Effect::Copy {
                text: path,
                keep: false,
                secret: false,
            },
            "reveal" => Effect::RunBackground {
                argv: vec![
                    crate::files::opener().into(),
                    id.path()
                        .parent()
                        .unwrap_or(Path::new("/"))
                        .to_string_lossy()
                        .into_owned(),
                ],
                notify: false,
            },
            "edit" => Effect::RunBackground {
                argv: vec![
                    crate::tools_magic::find_magic()
                        .map_or_else(|| "magic".into(), |p| p.to_string_lossy().into_owned()),
                    "palette".into(),
                    "edit".into(),
                    path,
                ],
                notify: true,
            },
            _ => {
                if !id.path().exists() {
                    return sink.error(format!("{path} is not there any more"));
                }
                open_argv(&id)
            }
        };
        sink.effect(effect);
        sink.effect(Effect::Hide);
        sink.done(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use palette_core::modes::{Answer, Links};
    use palette_core::paths::{Env, Paths};
    use palette_core::proto::PluginMsg;
    use std::sync::mpsc::Receiver;

    fn tree(files: &[(&str, &[u8])]) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        for (p, c) in files {
            let f = d.path().join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, c).unwrap();
        }
        d
    }

    fn mode(home: &Path, cfg: SearchCfg) -> Find {
        let meta = crate::metas().into_iter().find(|m| m.id == "find").unwrap();
        let built = new(Ctx {
            meta: meta.clone(),
            paths: Paths::from(&Env::default()),
            links: Links::default(),
        });
        assert_eq!(built.meta().prefix, "gr");
        Find {
            meta,
            cfg: Arc::new(Config::from(&cfg, home)),
            shared: Arc::default(),
        }
    }

    /// Every answer up to the terminal one.
    fn drain(rx: &Receiver<Answer>) -> Vec<PluginMsg> {
        let mut out = Vec::new();
        loop {
            let a = rx.recv_timeout(Duration::from_secs(10)).expect("answer");
            let more = matches!(a.msg, PluginMsg::Items { more: true, .. });
            out.push(a.msg);
            if !more {
                return out;
            }
        }
    }

    fn ids(msg: &PluginMsg) -> Vec<String> {
        match msg {
            PluginMsg::Items { items, .. } => items.iter().map(|i| i.id.clone()).collect(),
            other => panic!("{other:?}"),
        }
    }

    fn query(m: &mut Find, text: &str) -> Vec<PluginMsg> {
        let (sink, rx) = Sink::pair(1, "find");
        m.query(
            &Query {
                text: text.into(),
                ..Default::default()
            },
            sink,
        );
        drain(&rx)
    }

    #[test]
    fn find_defaults_to_existing_home_folders() {
        let d = tree(&[("notes/a.md", b"x"), ("Documents/b.txt", b"y")]);
        let c = Config::from(&SearchCfg::default(), d.path());
        assert_eq!(
            c.roots,
            [d.path().join("Documents"), d.path().join("notes")]
        );
        assert_eq!(c.max_size, MAX_SIZE_KB * 1024);
        assert_eq!(c.where_(), "~/Documents, ~/notes");
        let set = Config::from(
            &SearchCfg {
                dirs: Some(vec!["~/x".into()]),
                max_size_kb: Some(1),
                ..Default::default()
            },
            Path::new("/h"),
        );
        assert_eq!(set.roots, [PathBuf::from("/h/x")]);
        assert_eq!(set.where_(), "~/x");
        assert_eq!(set.max_size, 1024);
    }

    #[test]
    fn find_names_then_contents_binary_skipped() {
        let d = tree(&[
            ("notes/plan.md", b"# Plan\nship the release\n"),
            ("notes/todo.txt", b"buy milk\nRelease notes draft\n"),
            ("notes/blob.bin", b"release\0binary"),
            ("notes/big.txt", &[b'r'; 3000]),
            ("notes/node_modules/x.txt", b"release"),
        ]);
        let notes = d.path().join("notes");
        let mut m = mode(
            d.path(),
            SearchCfg {
                dirs: Some(vec![notes.to_string_lossy().into()]),
                max_size_kb: Some(2),
                ..Default::default()
            },
        );
        let out = query(&mut m, "release");
        let last = ids(out.last().unwrap());
        let n = |p: &str| notes.join(p).display().to_string();
        assert_eq!(
            last,
            [
                format!("l:2:{}", n("plan.md")),
                format!("l:2:{}", n("todo.txt"))
            ]
        );
        // A name hit, and the partial list first.
        let out = query(&mut m, "plan");
        assert!(out.len() >= 2, "{out:?}");
        assert_eq!(ids(&out[0]), [format!("f:{}", n("plan.md"))]);
        let last = ids(out.last().unwrap());
        assert_eq!(
            last,
            [
                format!("f:{}", n("plan.md")),
                format!("l:1:{}", n("plan.md"))
            ]
        );
        // One character: names only, no content pass.
        let out = query(&mut m, "t");
        assert_eq!(out.len(), 1);
        match &query(&mut m, "zzzz")[1] {
            PluginMsg::Items {
                items, empty_text, ..
            } => {
                assert!(items.is_empty());
                assert!(
                    empty_text
                        .as_deref()
                        .unwrap()
                        .starts_with("Nothing found in")
                );
            }
            o => panic!("{o:?}"),
        }
    }

    #[test]
    fn find_newer_query_cancels_older() {
        let mut files: Vec<(String, Vec<u8>)> = Vec::new();
        for i in 0..400 {
            files.push((format!("n/{i}.txt"), b"needle here\n".repeat(50)));
        }
        let refs: Vec<(&str, &[u8])> = files
            .iter()
            .map(|(p, c)| (p.as_str(), c.as_slice()))
            .collect();
        let d = tree(&refs);
        let mut m = mode(
            d.path(),
            SearchCfg {
                dirs: Some(vec![d.path().join("n").to_string_lossy().into()]),
                ..Default::default()
            },
        );
        let (s1, rx1) = Sink::pair(1, "find");
        m.query(
            &Query {
                text: "needle".into(),
                ..Default::default()
            },
            s1,
        );
        let (s2, rx2) = Sink::pair(2, "find");
        m.query(
            &Query {
                text: "here".into(),
                ..Default::default()
            },
            s2,
        );
        // The first stops before it did any work: one empty terminal answer.
        let first = drain(&rx1);
        assert_eq!(first.len(), 1);
        assert!(ids(&first[0]).is_empty());
        let second = drain(&rx2);
        assert_eq!(ids(second.last().unwrap()).len(), LINES);
    }

    #[test]
    fn find_ids_actions_and_preview() {
        assert_eq!(Id::parse("f:/a/b"), Some(Id::Name("/a/b".into())));
        assert_eq!(Id::parse("l:12:/a:b"), Some(Id::Line(12, "/a:b".into())));
        assert_eq!(Id::parse("f:rel"), None);
        assert_eq!(Id::parse("l:x:/a"), None);
        let d = tree(&[(
            "n.txt",
            (1..=20)
                .map(|i| format!("row {i}\n"))
                .collect::<String>()
                .as_bytes(),
        )]);
        let p = d.path().join("n.txt");
        let (_, text) = preview_text(&p, 12).unwrap();
        assert!(text.starts_with("… line 7\nrow 7\n"), "{text}");
        let (_, text) = preview_text(&p, 3).unwrap();
        assert!(text.starts_with("row 1\n"));
        match open_argv(&Id::Line(12, p.clone())) {
            Effect::RunTerminal { argv } => {
                assert_eq!(argv[4..], [p.display().to_string(), "12".into()]);
            }
            o => panic!("{o:?}"),
        }
        let mut m = mode(d.path(), SearchCfg::default());
        let (sink, rx) = Sink::pair(3, "find");
        m.action(
            &ActionReq {
                action: "copy_path".into(),
                item: Some(format!("l:3:{}", p.display())),
                ..Default::default()
            },
            sink,
        );
        let first = rx.recv().unwrap().msg;
        assert!(
            matches!(&first, PluginMsg::Effect { effect: Effect::Copy { text, .. }, .. } if *text == p.display().to_string()),
            "{first:?}"
        );
    }
}
