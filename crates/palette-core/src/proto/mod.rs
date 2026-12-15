//! Plugin protocol, version 1 (plan section 3): types, line codec, stale-id tracking.
//!
//! Transport: child stdin/stdout, UTF-8 JSON, one object per line, ≤ 1 MiB per line. Unknown
//! fields are ignored; an unknown `type` is a [`DecodeError::UnknownType`] (answered with `error`).

mod effect;
mod item;
mod msg;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::Serialize;
use serde::de::DeserializeOwned;

pub use effect::{Effect, Perm, TypeHow};
pub use item::{
    Badge, Choice, Contribute, Item, ItemAction, ItemImage, LinkEntry, LinkParam, Meter,
    PromptStep, StepKind, Tone,
};
pub use msg::{
    Cursor, DetailFormat, Dirs, EditorEvent, EditorExt, EventName, HostEditorExt, HostMsg,
    PluginMsg, PreviewFormat, Stream, Syntax,
};

/// The protocol version in `hello.v` / `ready.v` and the manifest's `protocol`.
pub const VERSION: u32 = 1;
/// Longest line either side may send, without the newline. Longer = plugin killed (crash).
pub const MAX_LINE: usize = 1 << 20;
/// Items one request id may return in total.
pub const MAX_ITEMS: usize = 500;
/// `hello` must be answered by `ready` within this time.
pub const READY_TIMEOUT_MS: u64 = 3_000;
/// No message for an id for this long → row "plugin <name> is not answering".
pub const SOFT_TIMEOUT_MS: u64 = 10_000;

pub const CAP_EDITOR: &str = "editor";
pub const CAP_SAVE_AS: &str = "save_as";
pub const CAP_SECRETS: &str = "secrets";
pub const CAP_TERMINAL: &str = "terminal";
pub const CAP_NOTIFY: &str = "notify";
pub const CAP_CLIPBOARD: &str = "clipboard";
pub const CAP_TTY: &str = "tty";
/// Round-4 caps (plan palette-7 section 3): announced only once the host can serve them.
pub const CAP_CONFIRM: &str = "confirm";
pub const CAP_PREVIEW: &str = "preview";
pub const CAP_TYPE_TEXT: &str = "type_text";
pub const CAP_ROW_IMAGES: &str = "row_images";
/// Caps the host adds to `hello.caps` only when usable (not in [`CAPS`]).
pub const CAPS_OPTIONAL: &[&str] = &[CAP_CONFIRM, CAP_PREVIEW, CAP_TYPE_TEXT, CAP_ROW_IMAGES];
/// Preview text cap (the host cuts longer text).
pub const MAX_PREVIEW: usize = 64 * 1024;
/// The host edits text itself (`editor` fields `rev`, `base_rev`, `keys`, …; event `save`).
pub const CAP_EDITOR_BUILTIN: &str = "editor_builtin";
/// Every capability a host may announce.
pub const CAPS: &[&str] = &[
    CAP_EDITOR,
    CAP_SAVE_AS,
    CAP_SECRETS,
    CAP_TERMINAL,
    CAP_NOTIFY,
    CAP_CLIPBOARD,
    CAP_TTY,
    CAP_EDITOR_BUILTIN,
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    /// Line longer than [`MAX_LINE`] bytes.
    Oversize(usize),
    /// Not a JSON object.
    Json(String),
    /// No string `type` field.
    NoType,
    UnknownType(String),
    /// Known `type`, wrong fields.
    Invalid {
        ty: String,
        msg: String,
    },
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DecodeError::Oversize(n) => write!(f, "line of {n} bytes is over the 1 MiB limit"),
            DecodeError::Json(e) => write!(f, "not a JSON object: {e}"),
            DecodeError::NoType => f.write_str("message has no \"type\""),
            DecodeError::UnknownType(t) => write!(f, "unknown message type {t:?}"),
            DecodeError::Invalid { ty, msg } => write!(f, "bad {ty:?} message: {msg}"),
        }
    }
}

impl std::error::Error for DecodeError {}

fn decode<T: DeserializeOwned>(line: &str, types: &[&str]) -> Result<T, DecodeError> {
    let line = line.strip_suffix('\n').unwrap_or(line);
    if line.len() > MAX_LINE {
        return Err(DecodeError::Oversize(line.len()));
    }
    let v: serde_json::Value =
        serde_json::from_str(line).map_err(|e| DecodeError::Json(e.to_string()))?;
    if !v.is_object() {
        return Err(DecodeError::Json("not an object".into()));
    }
    let ty = v
        .get("type")
        .and_then(|t| t.as_str())
        .ok_or(DecodeError::NoType)?
        .to_string();
    if !types.contains(&ty.as_str()) {
        return Err(DecodeError::UnknownType(ty));
    }
    serde_json::from_value(v).map_err(|e| DecodeError::Invalid {
        ty,
        msg: e.to_string(),
    })
}

/// Parse one line a plugin wrote.
pub fn decode_plugin(line: &str) -> Result<PluginMsg, DecodeError> {
    decode(line, PluginMsg::TYPES)
}

/// Parse one line the host wrote (plugin side, e.g. `palette-kaihuman`).
pub fn decode_host(line: &str) -> Result<HostMsg, DecodeError> {
    decode(line, HostMsg::TYPES)
}

/// One message as a single JSON line, without the newline.
pub fn encode<T: Serialize>(msg: &T) -> String {
    // Our types have string keys and finite numbers only: serialisation cannot fail.
    serde_json::to_string(msg).unwrap_or_default()
}

/// What the host does with a plugin message, per [`Inflight::accept`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Deliver it.
    Accept,
    /// The id was cancelled (a newer query for its mode): drop silently.
    Stale,
    /// The id was never opened or has already ended: drop, log once.
    Unknown,
}

/// Cancelled ids remembered to drop late answers; the oldest are forgotten beyond this (a plugin
/// that never ends a cancelled id must not grow the set; a forgotten id then reads as `Unknown`).
pub const MAX_STALE: usize = 64;

/// [`Inflight`] slot of `preview` requests (no mode id has a control char).
const PREVIEW_SLOT: &str = "\u{1f}preview";

/// Open request ids of one plugin: a newer `query` for the same mode (or a newer `preview`) makes
/// the older one stale, and every id ends with exactly one terminal message.
#[derive(Debug, Default)]
pub struct Inflight {
    open: BTreeMap<u64, Option<String>>,
    stale: BTreeSet<u64>,
}

impl Inflight {
    /// Record a host message. Returns the id the host must `cancel` (an older open query for the
    /// same mode), if any.
    pub fn open(&mut self, msg: &HostMsg) -> Option<u64> {
        match msg {
            HostMsg::Query { id, mode, .. } | HostMsg::Preview { id, mode, .. } => {
                // one open query per mode, one open preview per plugin
                let mode = match msg {
                    HostMsg::Preview { .. } => PREVIEW_SLOT.to_string(),
                    _ => mode.clone(),
                };
                let older = self
                    .open
                    .iter()
                    .find(|(_, m)| m.as_deref() == Some(mode.as_str()))
                    .map(|(i, _)| *i);
                if let Some(old) = older {
                    self.open.remove(&old);
                    self.mark_stale(old);
                }
                self.open.insert(*id, Some(mode));
                older
            }
            HostMsg::Cancel { id } => {
                if self.open.remove(id).is_some() {
                    self.mark_stale(*id);
                }
                None
            }
            other => {
                if let Some(id) = other.request_id() {
                    self.open.insert(id, None);
                }
                None
            }
        }
    }

    fn mark_stale(&mut self, id: u64) {
        self.stale.insert(id);
        while self.stale.len() > MAX_STALE {
            self.stale.pop_first();
        }
    }

    /// Judge a plugin message; a terminal message closes its id.
    pub fn accept(&mut self, msg: &PluginMsg) -> Verdict {
        let Some(id) = msg.id() else {
            return Verdict::Accept;
        };
        if self.stale.contains(&id) {
            if msg.is_terminal() {
                self.stale.remove(&id);
            }
            return Verdict::Stale;
        }
        if !self.open.contains_key(&id) {
            return Verdict::Unknown;
        }
        if msg.is_terminal() {
            self.open.remove(&id);
        }
        Verdict::Accept
    }

    /// Ids still waiting for their terminal message.
    pub fn pending(&self) -> impl Iterator<Item = u64> + '_ {
        self.open.keys().copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixtures() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/proto")
    }

    fn lines(name: &str) -> Vec<String> {
        let text = std::fs::read_to_string(fixtures().join(name)).unwrap();
        text.lines()
            .filter(|l| !l.trim().is_empty())
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn golden_round_trip() {
        let mut seen_host = BTreeSet::new();
        let mut seen_plugin = BTreeSet::new();
        for e in std::fs::read_dir(fixtures()).unwrap() {
            let name = e.unwrap().file_name().into_string().unwrap();
            let (dir, ty) = match name.strip_suffix(".jsonl").and_then(|n| n.split_once('-')) {
                Some((d @ ("host" | "plugin"), ty)) => (d, ty.to_string()),
                _ => continue,
            };
            let ls = lines(&name);
            assert!(!ls.is_empty(), "{name} is empty");
            for line in ls {
                let back = if dir == "host" {
                    let m = decode_host(&line).unwrap_or_else(|e| panic!("{name}: {e}: {line}"));
                    encode(&m)
                } else {
                    let m = decode_plugin(&line).unwrap_or_else(|e| panic!("{name}: {e}: {line}"));
                    encode(&m)
                };
                assert_eq!(back, line, "{name}: not canonical");
                let v: serde_json::Value = serde_json::from_str(&line).unwrap();
                assert_eq!(v["type"], ty.as_str(), "{name}: type matches the file name");
            }
            if dir == "host" {
                seen_host.insert(ty);
            } else {
                seen_plugin.insert(ty);
            }
        }
        let want = |t: &[&str]| t.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
        assert_eq!(seen_host, want(HostMsg::TYPES), "one golden per host type");
        assert_eq!(
            seen_plugin,
            want(PluginMsg::TYPES),
            "one golden per plugin type"
        );
    }

    #[test]
    fn golden_effects_cover_every_do() {
        let mut names = BTreeSet::new();
        for line in lines("plugin-effect.jsonl") {
            if let PluginMsg::Effect { effect, .. } = decode_plugin(&line).unwrap() {
                let v: serde_json::Value = serde_json::from_str(&line).unwrap();
                assert_eq!(v["do"], effect.name());
                names.insert(effect.name());
            }
        }
        assert_eq!(names.len(), 13, "{names:?}");
    }

    #[test]
    fn unknown_fields_are_ignored() {
        // Pairs: input line with extra fields, then its canonical encoding.
        let ls = lines("unknown-field.jsonl");
        assert!(ls.len() >= 2 && ls.len().is_multiple_of(2));
        for pair in ls.chunks(2) {
            let m = decode_plugin(&pair[0]).unwrap_or_else(|e| panic!("{e}: {}", pair[0]));
            assert_eq!(encode(&m), pair[1]);
        }
    }

    #[test]
    fn unknown_types_are_errors() {
        for line in lines("unknown-type.jsonl") {
            let host = decode_host(&line);
            let plugin = decode_plugin(&line);
            for r in [host.map(|_| ()), plugin.map(|_| ())] {
                match r {
                    Err(DecodeError::UnknownType(_) | DecodeError::NoType) => {}
                    other => panic!("{line}: {other:?}"),
                }
            }
        }
    }

    #[test]
    fn invalid_and_non_objects() {
        assert!(matches!(decode_plugin("[1]"), Err(DecodeError::Json(_))));
        assert!(matches!(decode_plugin("{"), Err(DecodeError::Json(_))));
        assert!(matches!(
            decode_plugin(r#"{"type":"items","id":"x","items":[]}"#),
            Err(DecodeError::Invalid { .. })
        ));
        // A trailing newline is fine.
        assert!(decode_plugin("{\"type\":\"done\",\"id\":1}\n").is_ok());
    }

    #[test]
    fn oversize_line() {
        // Fixture file would be 1 MiB; the case is generated here (plan: `oversize`).
        let pad = "x".repeat(MAX_LINE);
        let line = format!(r#"{{"type":"error","message":"{pad}"}}"#);
        assert_eq!(decode_plugin(&line), Err(DecodeError::Oversize(line.len())));
        let fits = format!(
            r#"{{"type":"error","message":"{}"}}"#,
            "x".repeat(MAX_LINE - 29)
        );
        assert_eq!(fits.len(), MAX_LINE);
        assert!(decode_plugin(&fits).is_ok());
    }

    /// Plan palette-7 B1: a newer `preview` cancels the older one (one per plugin), queries
    /// keep their own slot.
    #[test]
    fn preview_superseded_sends_cancel() {
        let mut fl = Inflight::default();
        let pv = |id: u64, item: &str| HostMsg::Preview {
            id,
            mode: "files".into(),
            item: item.into(),
        };
        assert_eq!(fl.open(&pv(41, "a")), None);
        let q = r#"{"type":"query","id":43,"mode":"files","text":"x","submit":false,"main":false}"#;
        assert_eq!(fl.open(&decode_host(q).unwrap()), None);
        assert_eq!(fl.open(&pv(42, "b")), Some(41));
        let late = r#"{"type":"preview","id":41,"item":"a","format":"plain","text":"A"}"#;
        assert_eq!(fl.accept(&decode_plugin(late).unwrap()), Verdict::Stale);
        let ok = r#"{"type":"preview","id":42,"item":"b","format":"plain","text":"B"}"#;
        assert_eq!(fl.accept(&decode_plugin(ok).unwrap()), Verdict::Accept);
    }

    /// `stale-id.jsonl`: `> {host msg}` sent, `c <id>` the cancel the host must send right after,
    /// `< {plugin msg}` accepted, `x {plugin msg}` dropped as stale, `? {plugin msg}` unknown id.
    #[test]
    fn stale_ids() {
        let mut fl = Inflight::default();
        let mut expect_cancel: Option<u64> = None;
        for line in lines("stale-id.jsonl") {
            let (op, rest) = line.split_once(' ').unwrap();
            if op != "c" {
                assert_eq!(expect_cancel, None, "missing `c` line before {line}");
            }
            match op {
                ">" => expect_cancel = fl.open(&decode_host(rest).unwrap()),
                "c" => {
                    assert_eq!(expect_cancel.take(), Some(rest.parse().unwrap()), "{line}")
                }
                "<" | "x" | "?" => {
                    let want = match op {
                        "<" => Verdict::Accept,
                        "x" => Verdict::Stale,
                        _ => Verdict::Unknown,
                    };
                    assert_eq!(fl.accept(&decode_plugin(rest).unwrap()), want, "{line}");
                }
                _ => panic!("bad op in {line}"),
            }
        }
        assert_eq!(fl.pending().count(), 0, "every id ended");
    }

    /// Every JSON line of plan palette-7 section 3 (effects in the v1 flat encoding).
    const ADDITIONS: &[&str] = &[
        r#"{"type":"items","id":1,"items":[{"id":"off","title":"Power off","confirm":"Power off now?","preview":true,"ephemeral":true,"image":{"name":"firefox"}}],"more":false,"replace":false}"#,
        r#"{"type":"items","id":2,"items":[{"id":"a","title":"A","actions":[{"id":"rm","title":"Delete","key":"ctrl+d","confirm":"Delete entry?","destructive":true}],"image":{"path":"/abs/icon.png"}}],"more":false,"replace":false}"#,
        r##"{"type":"preview","id":41,"item":"/home/u/a.md","title":"a.md","format":"md","text":"# A"}"##,
        r#"{"type":"preview","id":42,"item":"firefox.desktop","format":"kv","text":"","kv":[["Exec","firefox %u"],["File","/usr/share/applications/firefox.desktop"]]}"#,
        r#"{"type":"effect","rid":"r1","do":"type_text","text":"😀","how":"type"}"#,
        r#"{"type":"effect","do":"type_text","text":"x","how":"paste"}"#,
        r#"{"type":"effect","do":"copy","text":"hunter2","secret":true}"#,
    ];

    #[test]
    fn proto_additions_roundtrip() {
        for line in ADDITIONS {
            let m = decode_plugin(line).unwrap_or_else(|e| panic!("{e}: {line}"));
            assert_eq!(&encode(&m), line);
        }
        let host = r#"{"type":"preview","id":41,"mode":"files","item":"/home/u/a.md"}"#;
        assert_eq!(encode(&decode_host(host).unwrap()), host);
        // `how` defaults to type; the answer ends its id.
        let m = decode_plugin(r#"{"type":"effect","do":"type_text","text":"x"}"#).unwrap();
        assert!(matches!(
            m,
            PluginMsg::Effect {
                effect: Effect::TypeText {
                    how: TypeHow::Type,
                    ..
                },
                ..
            }
        ));
        let p = decode_plugin(ADDITIONS[2]).unwrap();
        assert!(p.is_terminal() && p.id() == Some(41));
        let mut fl = Inflight::default();
        fl.open(&decode_host(host).unwrap());
        assert_eq!(fl.accept(&p), Verdict::Accept);
        assert_eq!(fl.pending().count(), 0);
        for c in CAPS_OPTIONAL {
            assert!(!CAPS.contains(c), "{c} is announced only when usable");
        }
    }

    #[test]
    fn old_lines_still_parse() {
        // Every existing golden decodes and re-encodes unchanged with the new optional fields.
        for e in std::fs::read_dir(fixtures()).unwrap() {
            let name = e.unwrap().file_name().into_string().unwrap();
            for line in lines(&name) {
                let back = match name.split('-').next() {
                    Some("host") => decode_host(&line).map(|m| encode(&m)),
                    Some("plugin") => decode_plugin(&line).map(|m| encode(&m)),
                    _ => continue,
                };
                assert_eq!(back.unwrap(), line, "{name}");
            }
        }
    }

    #[test]
    fn effect_perm_type_text_needs_input() {
        let t = Effect::TypeText {
            text: "x".into(),
            how: TypeHow::Paste,
        };
        assert_eq!(t.permission(), Some(Perm::Input));
        assert_eq!(t.cap(), Some(CAP_TYPE_TEXT));
        assert_eq!(t.name(), "type_text");
    }

    #[test]
    fn effect_permissions() {
        let run = Effect::RunBackground {
            argv: vec!["git".into(), "fetch".into()],
            notify: true,
        };
        assert_eq!(run.permission(), Some(Perm::Run("git")));
        let sec = Effect::SecretGet {
            name: "github-token".into(),
        };
        assert_eq!(sec.permission(), Some(Perm::Secret("github-token")));
        assert_eq!(Effect::Hide.permission(), None);
    }

    #[test]
    fn stale_set_is_capped() {
        let mut fl = Inflight::default();
        for id in 1..=200 {
            fl.open(&HostMsg::Query {
                id,
                mode: "m".into(),
                text: String::new(),
                submit: false,
                main: false,
            });
        }
        assert_eq!(fl.stale.len(), MAX_STALE);
        assert_eq!(fl.pending().collect::<Vec<_>>(), vec![200]);
        let late = |id| PluginMsg::Done {
            id,
            code: None,
            toast: None,
        };
        assert_eq!(fl.accept(&late(199)), Verdict::Stale);
        assert_eq!(fl.accept(&late(2)), Verdict::Unknown);
    }

    #[test]
    fn terminal_rule() {
        let t = |s: &str| decode_plugin(s).unwrap().is_terminal();
        assert!(!t(r#"{"type":"items","id":1,"items":[],"more":true}"#));
        assert!(t(r#"{"type":"items","id":1,"items":[]}"#));
        assert!(t(r#"{"type":"done","id":1}"#));
        assert!(t(r#"{"type":"error","id":1,"message":"x"}"#));
        assert!(!t(r#"{"type":"error","message":"x"}"#));
        assert!(!t(r#"{"type":"cli_out","id":1,"stream":"out","text":"x"}"#));
    }

    #[test]
    fn host_enter_rule() {
        let mut i = Item::new("a", "A");
        assert!(!i.host_enter());
        i.url = Some("https://example.com".into());
        assert!(i.host_enter());
        i.actions.push(ItemAction {
            id: "x".into(),
            title: "X".into(),
            key: None,
            ..ItemAction::default()
        });
        assert!(!i.host_enter());
    }
}
