//! Mode `transcribe` (prefix `dt`, also in the main search): local whisper dictation. Fronts
//! `magic transcribe` (`status --json` for the rows, `start|stop|cancel` as background runs).
//! Start/stop/cancel run detached after a short delay, so the palette has hidden and `stop`
//! types into the window that had focus before. `alt+enter` on "Stop dictation" = `--no-type`
//! (copy only).

use std::path::{Path, PathBuf};

use palette_core::modes::{ActionReq, Ctx, Mode, ModeMeta, Query, Sink};
use palette_core::proto::{Badge, Effect, Item, ItemAction, Tone};

use super::{TIMEOUT, find_magic, run};

/// Seconds to wait so the palette has hidden before `magic transcribe` runs.
const DELAY: &str = "0.3";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Idle,
    Recording,
    Transcribing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub state: State,
    pub ready: bool,
    pub problem: Option<String>,
}

/// `magic transcribe status --json`; `None` for anything that is not the contract.
pub fn parse_status(out: &str) -> Option<Status> {
    let v: serde_json::Value = serde_json::from_str(out.trim()).ok()?;
    let state = match v.get("state")?.as_str()? {
        "idle" => State::Idle,
        "recording" => State::Recording,
        "transcribing" => State::Transcribing,
        _ => return None,
    };
    Some(Status {
        state,
        ready: v.get("ready").and_then(|r| r.as_bool()).unwrap_or(false),
        problem: v
            .get("problem")
            .and_then(|p| p.as_str())
            .filter(|p| !p.is_empty())
            .map(String::from),
    })
}

/// Rows for `st`, filtered by the main-search/mode `query` (substring of the title, or `dictat`
/// style words). Order: the next step first, then cancel, then the status row.
pub fn rows(st: &Status, query: &str) -> Vec<Item> {
    let mut r: Vec<Item> = Vec::new();
    match st.state {
        State::Idle => r.push(Item {
            subtitle: Some("Record speech, type the text where you were".into()),
            ..Item::new("tx:start", "Start dictation")
        }),
        State::Recording => {
            r.push(Item {
                subtitle: Some("Transcribe and type · Alt+Enter: copy only".into()),
                actions: vec![ItemAction {
                    id: "no_type".into(),
                    title: "Stop, copy only".into(),
                    key: Some("alt+enter".into()),
                    ..Default::default()
                }],
                badge: Some(Badge {
                    text: "recording".into(),
                    tone: Tone::Bad,
                }),
                ..Item::new("tx:stop", "Stop dictation")
            });
            r.push(Item {
                subtitle: Some("Discard the recording".into()),
                ..Item::new("tx:cancel", "Cancel recording")
            });
        }
        State::Transcribing => r.push(Item {
            subtitle: Some("Working on the last recording".into()),
            badge: Some(Badge {
                text: "transcribing".into(),
                tone: Tone::Info,
            }),
            ..Item::new("tx:cancel", "Cancel transcription")
        }),
    }
    let (title, sub, tone) = match (&st.problem, st.ready) {
        (Some(p), _) => ("Dictation: not ready".to_string(), p.clone(), Tone::Warn),
        (None, false) => (
            "Dictation: not ready".to_string(),
            "model missing".to_string(),
            Tone::Warn,
        ),
        (None, true) => (
            "Dictation: ready".to_string(),
            "local whisper".into(),
            Tone::Ok,
        ),
    };
    r.push(Item {
        subtitle: Some(sub),
        badge: Some(Badge {
            text: if st.ready { "ready" } else { "problem" }.into(),
            tone,
        }),
        ..Item::new("tx:status", title)
    });
    let q = query.trim().to_lowercase();
    if !q.is_empty() {
        r.retain(|i| {
            i.title.to_lowercase().contains(&q)
                || "dictation transcribe whisper speech voice"
                    .split(' ')
                    .any(|w| w.starts_with(&q))
        });
    }
    for i in &mut r {
        i.score = Some(0.0);
        i.ephemeral = true;
    }
    r
}

/// Detached argv for `id`: `sh -c 'sleep …; exec "$0" "$@"' <magic> transcribe <verb> [--no-type]`.
/// `None` for rows that run nothing.
pub fn argv(magic: &str, id: &str, no_type: bool) -> Option<Vec<String>> {
    let verb = match id {
        "tx:start" => "start",
        "tx:stop" => "stop",
        "tx:cancel" => "cancel",
        _ => return None,
    };
    let mut v: Vec<String> = [
        "sh",
        "-c",
        &format!("sleep {DELAY}; exec \"$0\" \"$@\""),
        magic,
        "transcribe",
        verb,
    ]
    .map(String::from)
    .to_vec();
    if no_type && verb == "stop" {
        v.push("--no-type".into());
    }
    Some(v)
}

fn status(bin: &Path) -> Result<Status, String> {
    let o = run(bin, &["transcribe", "status", "--json"], &[], TIMEOUT)?;
    if o.code != 0 {
        let e = o.stderr.lines().map(str::trim).find(|l| !l.is_empty());
        return Err(e
            .map(|e| e.strip_prefix("magic: ").unwrap_or(e))
            .unwrap_or("magic transcribe status failed")
            .to_string());
    }
    parse_status(&o.stdout).ok_or_else(|| "unexpected `magic transcribe status` output".into())
}

struct Transcribe {
    meta: ModeMeta,
    /// Tests only; normally `find_magic()` per query.
    bin: Option<PathBuf>,
}

pub fn new(ctx: Ctx) -> Box<dyn Mode> {
    Box::new(Transcribe {
        meta: ctx.meta,
        bin: None,
    })
}

const NO_MAGIC: &str = "the magic binary was not found (set MAGIC_PALETTE_MAGIC_BIN)";

impl Mode for Transcribe {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }

    fn query(&mut self, q: &Query, sink: Sink) {
        // Main search: only once the user types, so the empty root stays the apps list.
        if q.main && q.text.trim().is_empty() {
            return sink.items(Vec::new());
        }
        let Some(bin) = self.bin.clone().or_else(find_magic) else {
            // In the main search a missing binary is no error worth showing.
            return if q.main {
                sink.items(Vec::new())
            } else {
                sink.error(NO_MAGIC)
            };
        };
        let (text, main) = (q.text.clone(), q.main);
        std::thread::spawn(move || match status(&bin) {
            Err(_) if main => sink.items(Vec::new()),
            Err(e) => sink.error(e),
            Ok(st) => {
                let r = rows(&st, &text);
                if r.is_empty() {
                    sink.empty("No matching dictation row")
                } else {
                    sink.items(r)
                }
            }
        });
    }

    fn action(&mut self, a: &ActionReq, sink: Sink) {
        let id = a.item.as_deref().unwrap_or("");
        if id == "tx:status" {
            return sink.done(None);
        }
        let Some(bin) = self.bin.clone().or_else(find_magic) else {
            return sink.error(NO_MAGIC);
        };
        match argv(&bin.to_string_lossy(), id, a.action == "no_type") {
            Some(argv) => {
                sink.effect(Effect::RunBackground { argv, notify: true });
                sink.done(None);
            }
            None => sink.error("unknown dictation row"),
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::fake_bin;
    use super::*;
    use palette_core::modes::Answer;
    use palette_core::proto::PluginMsg;
    use std::sync::mpsc::Receiver;
    use std::time::Duration;

    fn drain(rx: &Receiver<Answer>) -> Vec<PluginMsg> {
        let mut out = Vec::new();
        loop {
            let a = rx.recv_timeout(Duration::from_secs(20)).expect("terminal");
            let t = a.msg.is_terminal();
            out.push(a.msg);
            if t {
                return out;
            }
        }
    }

    fn mode(bin: PathBuf) -> Transcribe {
        Transcribe {
            meta: ModeMeta::default(),
            bin: Some(bin),
        }
    }

    fn st(state: State, ready: bool, problem: Option<&str>) -> Status {
        Status {
            state,
            ready,
            problem: problem.map(String::from),
        }
    }

    fn ids(r: &[Item]) -> Vec<&str> {
        r.iter().map(|i| i.id.as_str()).collect()
    }

    #[test]
    fn parses_status_contract() {
        let s = parse_status(
            r#"{"state":"recording","since":1700000000,"model":"/m.bin","ready":true,"problem":null}"#,
        )
        .unwrap();
        assert_eq!(s, st(State::Recording, true, None));
        let s = parse_status(
            r#"{"state":"idle","since":null,"model":"","ready":false,"problem":"no model"}"#,
        )
        .unwrap();
        assert_eq!(s, st(State::Idle, false, Some("no model")));
        assert!(parse_status(r#"{"state":"weird"}"#).is_none());
        assert!(parse_status("nope").is_none());
    }

    #[test]
    fn rows_follow_state() {
        let r = rows(&st(State::Idle, true, None), "");
        assert_eq!(ids(&r), ["tx:start", "tx:status"]);
        assert_eq!(r[1].badge.as_ref().unwrap().text, "ready");
        let r = rows(&st(State::Recording, true, None), "");
        assert_eq!(ids(&r), ["tx:stop", "tx:cancel", "tx:status"]);
        assert_eq!(r[0].actions[0].key.as_deref(), Some("alt+enter"));
        let r = rows(&st(State::Transcribing, true, None), "");
        assert_eq!(ids(&r), ["tx:cancel", "tx:status"]);
        let r = rows(&st(State::Idle, false, Some("model missing: x")), "");
        assert_eq!(r[1].subtitle.as_deref(), Some("model missing: x"));
        assert_eq!(r[1].badge.as_ref().unwrap().tone, Tone::Warn);
        assert!(r.iter().all(|i| i.score == Some(0.0)));
        // filter
        assert_eq!(
            ids(&rows(&st(State::Idle, true, None), "start")),
            ["tx:start"]
        );
        assert_eq!(
            ids(&rows(&st(State::Idle, true, None), "dict")),
            ["tx:start", "tx:status"]
        );
        assert!(rows(&st(State::Idle, true, None), "xyz").is_empty());
    }

    #[test]
    fn argv_per_row() {
        let sh = |rest: &[&str]| {
            let mut v = vec![
                "sh",
                "-c",
                "sleep 0.3; exec \"$0\" \"$@\"",
                "/m",
                "transcribe",
            ];
            v.extend(rest);
            v.into_iter().map(String::from).collect::<Vec<_>>()
        };
        assert_eq!(argv("/m", "tx:start", false).unwrap(), sh(&["start"]));
        assert_eq!(argv("/m", "tx:stop", false).unwrap(), sh(&["stop"]));
        assert_eq!(
            argv("/m", "tx:stop", true).unwrap(),
            sh(&["stop", "--no-type"])
        );
        assert_eq!(argv("/m", "tx:cancel", true).unwrap(), sh(&["cancel"]));
        assert!(argv("/m", "tx:status", false).is_none());
        assert!(argv("/m", "x", false).is_none());
    }

    #[test]
    fn query_runs_status_json() {
        let d = tempfile::tempdir().unwrap();
        let b = fake_bin(
            d.path(),
            "case \"$*\" in\n  'transcribe status --json') echo '{\"state\":\"recording\",\"since\":1,\"model\":\"m\",\"ready\":true,\"problem\":null}' ;;\n  *) exit 9 ;;\nesac",
        );
        let (sink, rx) = Sink::pair(1, "transcribe");
        mode(b).query(
            &Query {
                id: 1,
                ..Default::default()
            },
            sink,
        );
        match drain(&rx).last().unwrap() {
            PluginMsg::Items { items, .. } => assert_eq!(items[0].id, "tx:stop"),
            e => panic!("{e:?}"),
        }
        let b = fake_bin(d.path(), "echo 'magic: boom' >&2\nexit 1");
        let (sink, rx) = Sink::pair(2, "transcribe");
        mode(b.clone()).query(&Query::default(), sink);
        assert!(matches!(
            drain(&rx).last().unwrap(),
            PluginMsg::Error { message, .. } if message == "boom"
        ));
        // main search: silent when magic fails or nothing typed
        let (sink, rx) = Sink::pair(3, "transcribe");
        mode(b).query(
            &Query {
                main: true,
                text: "dict".into(),
                ..Default::default()
            },
            sink,
        );
        assert!(
            matches!(drain(&rx).last().unwrap(), PluginMsg::Items { items, .. } if items.is_empty())
        );
    }

    #[test]
    fn action_runs_background_and_never_arbitrary() {
        let d = tempfile::tempdir().unwrap();
        let mut m = mode(fake_bin(d.path(), "exit 0"));
        let go = |m: &mut Transcribe, item: &str, action: &str| {
            let (sink, rx) = Sink::pair(5, "transcribe");
            m.action(
                &ActionReq {
                    id: 5,
                    action: action.into(),
                    item: Some(item.into()),
                    ..Default::default()
                },
                sink,
            );
            drain(&rx)
        };
        let out = go(&mut m, "tx:stop", "no_type");
        assert!(
            out.iter().any(|m| matches!(m, PluginMsg::Effect { .. })),
            "{out:?}"
        );
        assert!(matches!(out.last().unwrap(), PluginMsg::Done { .. }));
        assert!(matches!(
            go(&mut m, "tx:status", "default").last().unwrap(),
            PluginMsg::Done { .. }
        ));
        assert!(matches!(
            go(&mut m, "x", "default").last().unwrap(),
            PluginMsg::Error { .. }
        ));
    }
}
