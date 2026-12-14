//! Host ↔ plugin messages, one JSON object per line, tagged by `type` (plan section 3).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::effect::Effect;
use super::item::{Contribute, Item, PromptStep};

/// Per-plugin directories sent in `hello`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dirs {
    pub config: String,
    pub data: String,
    pub state: String,
    pub cache: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EditorEvent {
    Open,
    /// Debounced 400 ms.
    Changed,
    Key,
    Pick,
    /// Carries the final text.
    Hidden,
    /// `Ctrl+S` not declared by the plugin (built-in editor only).
    Save,
}

/// Highlighting of the built-in editor (`editor.syntax`, manifest `[[view]] syntax`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Syntax {
    #[default]
    Plain,
    /// Line-level: headings, list markers, quotes, fenced code.
    Markdown,
}

/// A caret position: 0-based line, column in chars (not bytes).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cursor {
    pub line: u32,
    pub col: u32,
}

/// Host → plugin `editor` fields of the built-in editor (cap `editor_builtin`); all optional,
/// absent from the external editor's messages.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostEditorExt {
    /// Buffer revision the `text` belongs to (+1 per edit).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rev: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<Cursor>,
}

/// Plugin → host `editor` fields for the built-in editor; hosts without it ignore them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditorExt {
    /// Keys sent as `editor.key` for this open view (replaces the manifest `keys`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keys: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub syntax: Option<Syntax>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub read_only: bool,
    /// Shown while the buffer is empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    /// Apply `text` only if the buffer is still at this revision (else status `kept yours`).
    /// Absent: only if not edited since the last event sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_rev: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<Cursor>,
    /// Close the window; the host answers with `hidden`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub close: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventName {
    Show,
    Hide,
    /// Every 30 s, only while `background`.
    Tick,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stream {
    Out,
    Err,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DetailFormat {
    Plain,
    /// Subset: `#`, lists, `code`, links (no HTML).
    Md,
}

/// Host → plugin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostMsg {
    Hello {
        v: u32,
        host: String,
        locale: String,
        dirs: Dirs,
        #[serde(default)]
        caps: Vec<String>,
    },
    Query {
        id: u64,
        mode: String,
        text: String,
        #[serde(default)]
        submit: bool,
        #[serde(default)]
        main: bool,
    },
    Children {
        id: u64,
        item: String,
    },
    Action {
        id: u64,
        action: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item: Option<String>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        inputs: BTreeMap<String, String>,
    },
    Editor {
        view: String,
        event: EditorEvent,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item: Option<String>,
        #[serde(flatten)]
        ext: HostEditorExt,
    },
    Cli {
        id: u64,
        argv: Vec<String>,
        #[serde(default)]
        tty: bool,
        cwd: String,
    },
    EffectResult {
        rid: String,
        ok: bool,
        /// Absent and `null` are the same (e.g. `secret_get` found nothing).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    Event {
        name: EventName,
    },
    Cancel {
        id: u64,
    },
    Shutdown,
    /// Sent when the selection settles on an item of a preview mode (cap `preview`).
    Preview {
        id: u64,
        mode: String,
        item: String,
    },
}

impl HostMsg {
    pub const TYPES: &'static [&'static str] = &[
        "hello",
        "query",
        "children",
        "action",
        "editor",
        "cli",
        "effect_result",
        "event",
        "cancel",
        "shutdown",
        "preview",
    ];

    /// The request id this message opens (`query`, `children`, `action`, `cli`).
    pub fn request_id(&self) -> Option<u64> {
        match self {
            HostMsg::Query { id, .. }
            | HostMsg::Children { id, .. }
            | HostMsg::Action { id, .. }
            | HostMsg::Cli { id, .. }
            | HostMsg::Preview { id, .. } => Some(*id),
            _ => None,
        }
    }
}

/// Plugin → host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PluginMsg {
    Ready {
        v: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        contribute: Option<Contribute>,
    },
    /// ≤ 500 items per id in total; the host windows to 50 rows.
    Items {
        id: u64,
        items: Vec<Item>,
        #[serde(default)]
        more: bool,
        #[serde(default)]
        replace: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        empty_text: Option<String>,
    },
    /// The host collects the steps, then sends `action{action,item,inputs}`.
    Prompt {
        id: u64,
        title: String,
        action: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item: Option<String>,
        steps: Vec<PromptStep>,
    },
    Detail {
        id: u64,
        title: String,
        text: String,
        format: DetailFormat,
    },
    /// `list` opens the switcher; the choice comes back as `editor.pick`.
    Editor {
        view: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        list: Option<Vec<Item>>,
        #[serde(flatten)]
        ext: EditorExt,
    },
    Effect {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rid: Option<String>,
        #[serde(flatten)]
        effect: Effect,
    },
    CliOut {
        id: u64,
        stream: Stream,
        text: String,
    },
    Done {
        id: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<i32>,
        /// One-line status shown for 2 s.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        toast: Option<String>,
    },
    /// Shown as one row with tone `bad`.
    Error {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<u64>,
        message: String,
    },
    /// Terminal answer to `preview` `id`; dropped unless `id` and `item` are the pending ones.
    Preview {
        id: u64,
        item: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        format: PreviewFormat,
        #[serde(default)]
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        kv: Vec<(String, String)>,
    },
}

/// `preview.format`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewFormat {
    Plain,
    Md,
    /// `kv` pairs as a table (`text` may add a paragraph).
    Kv,
}

impl PluginMsg {
    pub const TYPES: &'static [&'static str] = &[
        "ready", "items", "prompt", "detail", "editor", "effect", "cli_out", "done", "error",
        "preview",
    ];

    /// The request id this message answers, if any.
    pub fn id(&self) -> Option<u64> {
        match self {
            PluginMsg::Items { id, .. }
            | PluginMsg::Prompt { id, .. }
            | PluginMsg::Detail { id, .. }
            | PluginMsg::CliOut { id, .. }
            | PluginMsg::Done { id, .. }
            | PluginMsg::Preview { id, .. } => Some(*id),
            PluginMsg::Error { id, .. } => *id,
            _ => None,
        }
    }

    /// Ends its id: `items` with `more:false`, `prompt`, `detail`, `done` or `error` (with an id).
    pub fn is_terminal(&self) -> bool {
        match self {
            PluginMsg::Items { more, .. } => !more,
            PluginMsg::Prompt { .. }
            | PluginMsg::Detail { .. }
            | PluginMsg::Done { .. }
            | PluginMsg::Preview { .. } => true,
            PluginMsg::Error { id, .. } => id.is_some(),
            _ => false,
        }
    }
}
