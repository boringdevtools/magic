//! Modes: the [`Mode`] trait every built-in and plugin mode implements, the [`Sink`] answers go
//! through, and the built-in registry (every built-in pre-registered; module list frozen after M0).
//!
//! Answers are protocol messages ([`PluginMsg`]) for built-ins too, so the engine treats built-in
//! and plugin modes the same way: every `query` / `children` / `action` ends with exactly one
//! terminal message (`items` with `more:false`, `prompt`, `detail`, `done` or `error`).

pub mod ask;
pub mod claude_code;
pub mod convert;
pub mod files;
pub mod runner;
pub mod search;
pub mod symbols;
pub mod tools;
pub mod translate;
pub mod wifi;

use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, Sender, channel};

use crate::paths::Paths;
use crate::proto::{DetailFormat, Effect, Item, LinkEntry, PluginMsg, PromptStep};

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

struct Builtin {
    id: &'static str,
    prefix: &'static str,
    title: &'static str,
    placeholder: &'static str,
    main: bool,
    submit: bool,
    history: bool,
    recents: bool,
    new: fn(Ctx) -> Box<dyn Mode>,
}

const fn b(
    id: &'static str,
    prefix: &'static str,
    title: &'static str,
    placeholder: &'static str,
    new: fn(Ctx) -> Box<dyn Mode>,
) -> Builtin {
    Builtin {
        id,
        prefix,
        title,
        placeholder,
        main: false,
        submit: false,
        history: false,
        recents: true,
        new,
    }
}

/// Every built-in, in help order. `wifi` only on Linux.
fn table() -> Vec<Builtin> {
    let mut t = vec![
        Builtin {
            main: true,
            recents: false,
            ..b(
                "search",
                "",
                "Search the web",
                "Search or type > for a mode",
                search::new,
            )
        },
        b("ask", "a", "Ask", "Ask an assistant", ask::new),
        Builtin {
            recents: false,
            // Owns TOOL_PREFIXES and contributed tools; the engine expands them (T1.1, T2.1).
            ..b("tools", "", "Link tools", "", tools::new)
        },
        Builtin {
            main: true,
            recents: false,
            ..b(
                "convert",
                "k",
                "Convert",
                "A color, number, sum, date, quantity (5 km) or text: Enter copies",
                convert::new,
            )
        },
        b(
            "symbols",
            "s",
            "Symbols",
            "Search arrows, math, currency, emoji, kaomoji",
            symbols::new,
        ),
        Builtin {
            submit: true,
            ..b(
                "files",
                "o",
                "Local files",
                "File name, c: content, a: all",
                files::new,
            )
        },
        Builtin {
            submit: true,
            history: true,
            ..b(
                "translate",
                "t",
                "Translate",
                "Text to translate (fr: for one language)",
                translate::new,
            )
        },
        b(
            "claude_code",
            "c",
            "Claude Code",
            "Repository for a Claude Code session",
            claude_code::new,
        ),
        Builtin {
            recents: false,
            ..b("runner", "", "Run a command", "", runner::new)
        },
    ];
    if cfg!(target_os = "linux") {
        t.insert(7, b("wifi", "w", "Wi-Fi", "Search networks", wifi::new));
    }
    t
}

fn meta_of(b: &Builtin) -> ModeMeta {
    ModeMeta {
        id: b.id.into(),
        prefix: b.prefix.into(),
        title: b.title.into(),
        placeholder: b.placeholder.into(),
        main: b.main,
        submit: b.submit,
        history: b.history,
        recents: b.recents,
        debounce_ms: 0,
    }
}

/// Metadata of every built-in (no construction).
pub fn builtin_metas() -> Vec<ModeMeta> {
    table().iter().map(meta_of).collect()
}

/// Built-in prefixes registered only on some platforms; reserved everywhere so a plugin that
/// works on macOS does not clash on Linux.
const PLATFORM_PREFIXES: &[&str] = &["w"];

/// Prefixes no plugin may claim: built-in prefixes plus [`TOOL_PREFIXES`] and
/// platform-only prefixes (`w`, wifi).
pub fn reserved_prefixes() -> Vec<String> {
    // A plain list, not `table()`: the table's constructors would link every built-in mode into
    // `magic` (plugin lint/install only need the prefixes). `prefixes_unique` keeps it in sync.
    let mut p: Vec<String> = BUILTIN_PREFIXES
        .iter()
        .chain(TOOL_PREFIXES)
        .chain(PLATFORM_PREFIXES)
        .map(|s| s.to_string())
        .collect();
    p.sort();
    p.dedup();
    p
}

/// The non-empty prefixes of [`table`] on every platform (checked by a test).
const BUILTIN_PREFIXES: &[&str] = &["a", "c", "k", "o", "s", "t"];

/// Construct every built-in.
pub fn builtins(paths: &Paths, links: &Links) -> Vec<Box<dyn Mode>> {
    table()
        .iter()
        .map(|b| {
            (b.new)(Ctx {
                meta: meta_of(b),
                paths: paths.clone(),
                links: links.clone(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::Env;

    #[test]
    fn registry_lists_every_builtin() {
        let ids: Vec<String> = builtin_metas().into_iter().map(|m| m.id).collect();
        let mut want = vec![
            "search",
            "ask",
            "tools",
            "convert",
            "symbols",
            "files",
            "translate",
            "claude_code",
            "runner",
        ];
        if cfg!(target_os = "linux") {
            want.insert(7, "wifi");
        }
        assert_eq!(ids, want);
        let paths = crate::paths::Paths::from(&Env::default());
        let modes = builtins(&paths, &Links::default());
        assert_eq!(modes.len(), want.len());
        for (m, id) in modes.iter().zip(&want) {
            assert_eq!(m.meta().id, *id);
        }
    }

    #[test]
    fn prefixes_unique() {
        let p = reserved_prefixes();
        let builtin: Vec<String> = builtin_metas()
            .into_iter()
            .map(|m| m.prefix)
            .filter(|p| !p.is_empty())
            .collect();
        let mut uniq = builtin.clone();
        uniq.sort();
        uniq.dedup();
        assert_eq!(uniq.len(), builtin.len(), "{builtin:?}");
        assert!(p.contains(&"w".to_string()), "wifi reserved on every OS");
        let mut listed: Vec<String> = BUILTIN_PREFIXES
            .iter()
            .chain(PLATFORM_PREFIXES)
            .map(|s| s.to_string())
            .collect();
        listed.sort();
        listed.dedup();
        let mut table_p: Vec<String> = table()
            .iter()
            .map(|b| b.prefix.to_string())
            .chain(PLATFORM_PREFIXES.iter().map(|s| s.to_string()))
            .filter(|p| !p.is_empty())
            .collect();
        table_p.sort();
        table_p.dedup();
        assert_eq!(listed, table_p, "BUILTIN_PREFIXES out of sync with table()");
        assert!(p.contains(&"k".to_string()) && p.contains(&"m".to_string()));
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
