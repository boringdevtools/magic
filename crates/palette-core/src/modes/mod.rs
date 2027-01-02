//! Modes: the [`Mode`] trait every built-in and plugin mode implements, the [`Sink`] answers go
//! through, and the [`Registry`] built-ins are added to: core adds `search` (first) and `runner`
//! (last); `palette_base::register` adds the rest in help order (plan palette-7 lane 0).
//!
//! Answers are protocol messages ([`PluginMsg`]) for built-ins too, so the engine treats built-in
//! and plugin modes the same way: every `query` / `children` / `action` ends with exactly one
//! terminal message (`items` with `more:false`, `prompt`, `detail`, `done` or `error`).

pub mod runner;
pub mod search;

use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, Sender, channel};

use crate::paths::Paths;
use crate::proto::{DetailFormat, Effect, Item, LinkEntry, PluginMsg, PreviewFormat, PromptStep};

/// What the engine knows about a mode before it is queried.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModeMeta {
    /// Built-ins: plain (`symbols`); plugins: `<plugin>.<id>`.
    pub id: String,
    /// Typed after `>`; empty = no prefix (main search or internal).
    pub prefix: String,
    pub title: String,
    pub placeholder: String,
    /// Also queried for the unprefixed search (inline offers).
    pub main: bool,
    /// Query sent on Enter only.
    pub submit: bool,
    /// Supplies items for the empty query.
    pub history: bool,
    /// Recents listed first while nothing is typed (REF `recents !== false`).
    pub recents: bool,
    /// As-you-type delay (plugin modes, 0-500).
    pub debounce_ms: u32,
    /// Reserve the split preview column for the whole mode (manifest `preview`).
    pub preview: bool,
    /// Shift+Enter starts a new line and a paste keeps its lines (free text: questions, prompts).
    pub multiline: bool,
}

/// A query for one mode. `main` = the unprefixed search.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query {
    pub id: u64,
    pub text: String,
    pub submit: bool,
    pub main: bool,
}

/// Enter (`action:"default"`), a listed action, or a finished prompt (`inputs`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActionReq {
    pub id: u64,
    pub action: String,
    pub item: Option<String>,
    pub inputs: BTreeMap<String, String>,
}

/// One answer from a mode, tagged with the mode id.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    pub mode: String,
    pub msg: PluginMsg,
}

/// Where a mode sends answers for one request id. Cheap to clone; `Send`, so a mode may answer
/// from a thread (files, wifi, translate). Sending after the engine dropped the receiver is a no-op.
#[derive(Debug, Clone)]
pub struct Sink {
    id: u64,
    mode: String,
    tx: Sender<Answer>,
}

impl Sink {
    pub fn new(id: u64, mode: impl Into<String>, tx: Sender<Answer>) -> Sink {
        Sink {
            id,
            mode: mode.into(),
            tx,
        }
    }

    /// A sink plus the receiver, for tests.
    pub fn pair(id: u64, mode: &str) -> (Sink, Receiver<Answer>) {
        let (tx, rx) = channel();
        (Sink::new(id, mode, tx), rx)
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn send(&self, msg: PluginMsg) {
        let _ = self.tx.send(Answer {
            mode: self.mode.clone(),
            msg,
        });
    }

    /// Final item list (terminal).
    pub fn items(&self, items: Vec<Item>) {
        self.send(PluginMsg::Items {
            id: self.id,
            items,
            more: false,
            replace: true,
            empty_text: None,
        });
    }

    /// Partial list; a terminal message must follow.
    pub fn more(&self, items: Vec<Item>, replace: bool) {
        self.send(PluginMsg::Items {
            id: self.id,
            items,
            more: true,
            replace,
            empty_text: None,
        });
    }

    pub fn empty(&self, text: impl Into<String>) {
        self.send(PluginMsg::Items {
            id: self.id,
            items: Vec::new(),
            more: false,
            replace: true,
            empty_text: Some(text.into()),
        });
    }

    pub fn prompt(
        &self,
        title: impl Into<String>,
        action: impl Into<String>,
        item: Option<String>,
        steps: Vec<PromptStep>,
    ) {
        self.send(PluginMsg::Prompt {
            id: self.id,
            title: title.into(),
            action: action.into(),
            item,
            steps,
        });
    }

    pub fn detail(&self, title: impl Into<String>, text: impl Into<String>, format: DetailFormat) {
        self.send(PluginMsg::Detail {
            id: self.id,
            title: title.into(),
            text: text.into(),
            format,
        });
    }

    /// Non-terminal.
    pub fn effect(&self, effect: Effect) {
        self.send(PluginMsg::Effect { rid: None, effect });
    }

    /// Preview of `item` (terminal; cap `preview`). `kv` only for [`PreviewFormat::Kv`].
    pub fn preview(
        &self,
        item: impl Into<String>,
        title: Option<String>,
        format: PreviewFormat,
        text: impl Into<String>,
        kv: Vec<(String, String)>,
    ) {
        self.send(PluginMsg::Preview {
            id: self.id,
            item: item.into(),
            title,
            format,
            text: text.into(),
            kv,
        });
    }

    pub fn done(&self, toast: Option<String>) {
        self.send(PluginMsg::Done {
            id: self.id,
            code: None,
            toast,
        });
    }

    pub fn error(&self, message: impl Into<String>) {
        self.send(PluginMsg::Error {
            id: Some(self.id),
            message: message.into(),
        });
    }
}

/// A mode. Every call ends with one terminal message on its sink (possibly from a thread).
pub trait Mode: Send {
    fn meta(&self) -> &ModeMeta;

    fn query(&mut self, q: &Query, sink: Sink);

    /// Tab / Right at end on an item with `children:true`.
    fn children(&mut self, item: &str, sink: Sink) {
        let _ = item;
        sink.items(Vec::new());
    }

    fn action(&mut self, a: &ActionReq, sink: Sink) {
        let _ = a;
        sink.done(None);
    }

    /// The selection settled on `item` of a mode with previews (plan palette-7 section 3).
    /// Answer with [`Sink::preview`]; the default has none.
    fn preview(&mut self, item: &str, sink: Sink) {
        let _ = item;
        sink.done(None);
    }

    /// The palette closed: forget what belongs to one visit.
    fn closed(&mut self) {}

    /// The merged link lists changed (settings reload, a plugin `ready.contribute`).
    fn links_changed(&mut self, links: &Links) {
        let _ = links;
    }
}

/// Engines, assistants and link tools after merging built-in < `palette.toml` < plugin
/// `contribute` (T1.2 `settings`/`link`). The caller merges; `search`, `ask` and `tools` render them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Links {
    pub engines: Vec<LinkEntry>,
    pub assistants: Vec<LinkEntry>,
    pub tools: Vec<LinkEntry>,
}

/// What a built-in mode gets at construction. Adding a field is a contract change (plan rule 2).
#[derive(Debug, Clone)]
pub struct Ctx {
    pub meta: ModeMeta,
    pub paths: Paths,
    pub links: Links,
}

/// A built-in whose task has not landed yet: answers every query with an empty list.
pub struct Stub(pub ModeMeta);

impl Mode for Stub {
    fn meta(&self) -> &ModeMeta {
        &self.0
    }

    fn query(&mut self, _q: &Query, sink: Sink) {
        sink.items(Vec::new());
    }
}

/// Default link-tool prefixes (T1.2 `link.rs` defaults must match; handled by the `tools` mode).
pub const TOOL_PREFIXES: &[&str] = &["m", "n", "i"];

/// A built-in not constructed yet: its metadata and constructor.
struct Builtin {
    meta: ModeMeta,
    new: fn(Ctx) -> Box<dyn Mode>,
}

/// Built-in modes to construct, in help order: `search`, whatever `palette_base::register` adds,
/// then `runner`. Metadata is known without constructing anything.
pub struct Registry {
    head: Vec<Builtin>,
    tail: Vec<Builtin>,
}

impl Default for Registry {
    fn default() -> Registry {
        Registry::new()
    }
}

impl Registry {
    /// The core built-ins only (`search` and `runner`).
    pub fn new() -> Registry {
        Registry {
            head: vec![Builtin {
                meta: ModeMeta {
                    main: true,
                    recents: false,
                    ..meta(
                        "search",
                        "",
                        "Search the web",
                        "Search or type > for a mode",
                    )
                },
                new: search::new,
            }],
            tail: vec![Builtin {
                meta: ModeMeta {
                    recents: false,
                    ..meta("runner", "", "Run a command", "")
                },
                new: runner::new,
            }],
        }
    }

    /// Add a built-in after the ones added so far (before `runner`).
    pub fn add(&mut self, meta: ModeMeta, new: fn(Ctx) -> Box<dyn Mode>) {
        self.head.push(Builtin { meta, new });
    }

    fn all(&self) -> impl Iterator<Item = &Builtin> {
        self.head.iter().chain(&self.tail)
    }

    /// Metadata of every registered built-in (no construction).
    pub fn metas(&self) -> Vec<ModeMeta> {
        self.all().map(|b| b.meta.clone()).collect()
    }

    /// Construct every registered built-in.
    pub fn build(&self, paths: &Paths, links: &Links) -> Vec<Box<dyn Mode>> {
        self.all()
            .map(|b| {
                (b.new)(Ctx {
                    meta: b.meta.clone(),
                    paths: paths.clone(),
                    links: links.clone(),
                })
            })
            .collect()
    }
}

/// Metadata with the usual built-in defaults (recents on, everything else off).
pub fn meta(id: &str, prefix: &str, title: &str, placeholder: &str) -> ModeMeta {
    ModeMeta {
        id: id.into(),
        prefix: prefix.into(),
        title: title.into(),
        placeholder: placeholder.into(),
        recents: true,
        ..ModeMeta::default()
    }
}

/// Prefixes no plugin may claim, sorted: every `palette_base::PREFIXES` prefix on every OS (so a
/// plugin that works on macOS does not clash with `w` wifi on Linux) plus [`TOOL_PREFIXES`].
/// A static list so `magic` does not link the built-in modes; palette-base
/// `reserved_prefixes_match_base` keeps it in sync (one line per new prefix).
pub const RESERVED_PREFIXES: &[&str] = &[
    "a", "c", "cs", "dl", "dt", "ee", "eee", "gr", "h", "i", "k", "m", "n", "o", "pl", "pp", "pr",
    "s", "sr", "ss", "t", "u", "v", "w", "ws", "y", "z",
];

/// [`RESERVED_PREFIXES`] as owned strings.
pub fn reserved_prefixes() -> Vec<String> {
    RESERVED_PREFIXES.iter().map(|s| s.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::Env;

    #[test]
    fn core_registry_is_search_then_runner() {
        let mut r = Registry::new();
        r.add(meta("x", "x", "X", ""), |c| Box::new(Stub(c.meta)));
        let ids: Vec<String> = r.metas().into_iter().map(|m| m.id).collect();
        assert_eq!(ids, ["search", "x", "runner"]);
        let paths = crate::paths::Paths::from(&Env::default());
        let modes = r.build(&paths, &Links::default());
        assert_eq!(modes[1].meta().id, "x");
        let mut sorted = RESERVED_PREFIXES.to_vec();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted, RESERVED_PREFIXES);
    }

    #[test]
    fn mode_preview_default_is_done_and_sink_preview_is_terminal() {
        let (s, rx) = Sink::pair(3, "x");
        Stub(meta("x", "", "X", "")).preview("a", s.clone());
        s.preview("a", None, PreviewFormat::Plain, "text", Vec::new());
        let a: Vec<Answer> = rx.try_iter().collect();
        assert!(matches!(a[0].msg, PluginMsg::Done { id: 3, .. }));
        assert!(a[1].msg.is_terminal() && a[1].msg.id() == Some(3));
    }

    #[test]
    fn sink_terminal_helpers() {
        let (s, rx) = Sink::pair(7, "symbols");
        s.more(vec![Item::new("a", "A")], true);
        s.items(vec![]);
        let a: Vec<Answer> = rx.try_iter().collect();
        assert_eq!(a.len(), 2);
        assert!(!a[0].msg.is_terminal());
        assert!(a[1].msg.is_terminal());
        assert_eq!(a[1].msg.id(), Some(7));
        assert_eq!(a[1].mode, "symbols");
    }
}
