//! Lane B1 behaviour through the engine (plan palette-7 section 6): actions panel, preview.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::super::*;
use crate::engine::panel;
use crate::proto::{ItemAction, PreviewFormat};

type Log = Arc<Mutex<Vec<String>>>;

struct Fake {
    meta: ModeMeta,
    items: Vec<Item>,
    log: Log,
    /// Preview answers wait this long (on a thread).
    latency: Duration,
    /// Actions on item `c` are held here (a slow plugin).
    held: Arc<Mutex<Option<Sink>>>,
}

impl Mode for Fake {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }
    fn query(&mut self, _q: &Query, sink: Sink) {
        sink.items(self.items.clone());
    }
    fn action(&mut self, a: &ActionReq, sink: Sink) {
        self.log
            .lock()
            .unwrap()
            .push(format!("action {} {:?}", a.action, a.item));
        if a.item.as_deref() == Some("c") {
            *self.held.lock().unwrap() = Some(sink);
            return;
        }
        sink.done(None);
    }
    fn preview(&mut self, item: &str, sink: Sink) {
        self.log.lock().unwrap().push(format!("preview {item}"));
        let (item, lat) = (item.to_string(), self.latency);
        let answer = move || {
            sink.preview(
                &item,
                Some(item.to_uppercase()),
                PreviewFormat::Plain,
                format!("text of {item}"),
                Vec::new(),
            )
        };
        if lat.is_zero() {
            answer();
        } else {
            std::thread::spawn(move || {
                std::thread::sleep(lat);
                answer();
            });
        }
    }
}

fn act(id: &str, key: Option<&str>, destructive: bool) -> ItemAction {
    ItemAction {
        id: id.into(),
        title: format!("Do {id}"),
        key: key.map(str::to_string),
        destructive,
        ..ItemAction::default()
    }
}

fn items() -> Vec<Item> {
    let mut a = Item::new("a", "Alpha");
    a.actions = vec![act("edit", Some("ctrl+e"), false), act("rm", None, true)];
    a.preview = true;
    let mut b = Item::new("b", "Beta");
    b.url = Some("https://b.example".into());
    b.preview = true;
    let c = Item::new("c", "Gamma"); // no preview
    vec![a, b, c]
}

struct T {
    e: Engine,
    log: Log,
    held: Arc<Mutex<Option<Sink>>>,
}

impl T {
    fn with(latency: Duration, mode_preview: bool) -> T {
        let log: Log = Arc::default();
        let held: Arc<Mutex<Option<Sink>>> = Arc::default();
        let m = |id: &str, prefix: &str, main: bool, items: Vec<Item>| {
            Box::new(Fake {
                meta: ModeMeta {
                    id: id.into(),
                    prefix: prefix.into(),
                    title: id.into(),
                    main,
                    preview: mode_preview && prefix == "x",
                    ..ModeMeta::default()
                },
                items,
                log: log.clone(),
                latency,
                held: held.clone(),
            }) as Box<dyn Mode>
        };
        let modes = vec![
            m("search", "", true, vec![]),
            m("things", "x", true, items()),
            m("runner", "", false, vec![]),
        ];
        let mut e = Engine::new(modes, None);
        e.show();
        T { e, log, held }
    }
    fn new() -> T {
        T::with(Duration::ZERO, false)
    }
    fn key(&mut self, k: &str) -> &mut Self {
        self.e.key(k.parse().unwrap());
        self
    }
    fn typ(&mut self, s: &str) -> &mut Self {
        self.e.insert(s);
        self
    }
    fn ids(&self) -> Vec<String> {
        self.e
            .panel()
            .map(|p| p.rows.iter().map(|r| r.id.clone()).collect())
            .unwrap_or_default()
    }
    fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
    fn later(&mut self, ms: u64) -> &mut Self {
        self.e.poll_at(Instant::now() + Duration::from_millis(ms));
        self
    }
    /// Enter mode `x` (items listed, first selected).
    fn in_mode() -> T {
        let mut t = T::new();
        t.typ(">x ");
        t
    }
}

#[test]
fn panel_opens_on_selected_item() {
    let mut t = T::in_mode();
    t.key("ctrl+k");
    let p = t.e.panel().expect("panel open");
    assert_eq!(p.title, "Alpha");
    assert_eq!(t.ids(), ["edit", panel::PIN, "rm"]);
    assert!(p.rows[2].destructive && !p.rows[0].host && p.rows[1].host);
    t.key("ctrl+k");
    assert!(t.e.panel().is_none());
}

#[test]
fn row_without_actions_gets_host_actions() {
    let mut t = T::in_mode();
    t.key("down").key("ctrl+k");
    assert_eq!(t.ids(), [panel::OPEN_URL, panel::COPY_URL, panel::PIN]);
    // the root: Reset ranking too
    let mut t = T::new();
    t.key("ctrl+k");
    assert!(t.ids().contains(&panel::RESET_RANKING.to_string()));
}

#[test]
fn panel_filter_and_enter() {
    let mut t = T::in_mode();
    t.key("ctrl+k").typ("do r");
    assert_eq!(t.ids(), ["rm"]);
    assert_eq!(t.e.panel().unwrap().filter, "do r");
    assert_eq!(t.e.text(), "", "typing went to the filter, not the input");
    t.key("backspace").key("backspace").typ(" e");
    assert_eq!(t.ids(), ["edit"]);
    t.key("enter");
    assert!(t.e.panel().is_none());
    assert_eq!(t.log(), ["action edit Some(\"a\")"]);
}

#[test]
fn panel_esc_keeps_palette_open() {
    let mut t = T::in_mode();
    t.key("ctrl+k").key("esc");
    assert!(t.e.panel().is_none());
    assert!(t.e.is_open());
    assert_eq!(t.e.model().input.prefix, "x", "still in the mode");
}

#[test]
fn panel_moves_and_runs_host_copy_url() {
    let mut t = T::in_mode();
    t.key("down").key("ctrl+k").key("down").key("enter");
    let out = t.e.take_out();
    assert!(out.iter().any(
        |o| matches!(o, Out::Effect { effect: Effect::Copy { text, .. }, .. }
        if text == "https://b.example")
    ));
    assert!(out.contains(&Out::Hide));
}

#[test]
fn panel_shortcut_runs_row_and_click() {
    let mut t = T::in_mode();
    t.key("ctrl+k").key("ctrl+e");
    assert!(t.e.panel().is_none());
    assert_eq!(t.log(), ["action edit Some(\"a\")"]);
    t.key("ctrl+k");
    assert!(t.e.panel_click(1)); // Pin
    assert!(t.e.panel().is_none());
    assert_eq!(t.e.usage().pins.len(), 1);
    assert!(!t.e.panel_click(0), "closed panel: no click");
}

#[test]
fn shortcut_keys_work_with_panel_closed() {
    let mut t = T::in_mode();
    t.key("ctrl+e");
    assert_eq!(t.log(), ["action edit Some(\"a\")"]);
    assert!(t.e.panel().is_none());
}

#[test]
fn preview_requested_once_after_80ms() {
    let mut t = T::in_mode();
    t.later(0);
    assert!(t.log().is_empty(), "not before the selection settles");
    assert!(t.e.next_deadline().is_some());
    t.later(100);
    assert_eq!(t.log(), ["preview a"]);
    let p = t.e.preview().expect("answer applied");
    assert_eq!((p.text.as_str(), p.stale), ("text of a", false));
    t.later(200).later(300);
    assert_eq!(t.log().len(), 1, "one request");
    assert!(t.e.split());
}

#[test]
fn preview_stale_until_answer() {
    let mut t = T::in_mode();
    t.later(100);
    t.key("down");
    let p = t.e.preview().unwrap();
    assert!(p.stale && p.item == "a");
    t.later(100);
    let p = t.e.preview().unwrap();
    assert!(!p.stale && p.item == "b");
}

#[test]
fn preview_late_answer_dropped() {
    let mut t = T::in_mode();
    t.later(100);
    // an answer for an old id / another item is dropped
    let tx = t.e.sender();
    let send = |id: u64, item: &str| {
        tx.send(Answer {
            mode: "things".into(),
            msg: PluginMsg::Preview {
                id,
                item: item.into(),
                title: None,
                format: PreviewFormat::Plain,
                text: "late".into(),
                kv: Vec::new(),
            },
        })
        .unwrap();
    };
    send(1, "a");
    send(t.e.next_id, "zzz");
    t.e.pump();
    assert_eq!(t.e.preview().unwrap().text, "text of a");
}

#[test]
fn no_preview_cap_no_request() {
    let mut t = T::in_mode();
    t.key("down").key("down"); // Gamma: no preview
    t.later(100);
    assert!(t.log().is_empty());
    assert!(t.e.preview().is_none());
    // the main search never previews
    let mut t = T::new();
    t.later(100);
    assert!(t.log().is_empty());
    assert!(!t.e.split());
}

#[test]
fn split_reserved_for_whole_mode() {
    let mut t = T::with(Duration::ZERO, true);
    t.typ(">x ");
    t.key("down").key("down");
    assert!(t.e.split());
}

#[test]
fn hidden_has_no_deadline() {
    let mut t = T::in_mode();
    t.key("ctrl+k");
    assert!(t.e.next_deadline().is_some());
    t.e.hide();
    assert_eq!(t.e.next_deadline(), None);
    assert!(t.e.panel().is_none() && t.e.preview().is_none());
    t.e.poll_at(Instant::now() + Duration::from_secs(1));
    assert!(t.log().is_empty());
}

#[test]
fn key_commit_unaffected_by_late_preview() {
    let mut t = T::with(Duration::from_millis(200), false);
    t.typ(">x ");
    t.later(100);
    assert_eq!(t.log(), ["preview a"]);
    let start = Instant::now();
    t.key("down");
    assert!(
        start.elapsed() < Duration::from_millis(50),
        "key waits for nothing"
    );
    assert_eq!(t.e.model().selected, Some(1));
    // the late answer for `a` arrives while `b` is selected: dropped
    std::thread::sleep(Duration::from_millis(250));
    t.e.pump();
    assert!(t.e.preview().is_none_or(|p| p.item != "a" || p.stale));
}

#[test]
fn panel_closes_when_a_late_answer_opens_a_prompt() {
    let mut t = T::in_mode();
    t.key("down").key("down").key("enter"); // Gamma: the action is held (slow plugin)
    t.key("ctrl+k");
    assert!(t.e.panel().is_some());
    let sink = t.held.lock().unwrap().take().expect("held action");
    sink.send(PluginMsg::Prompt {
        id: sink.id(),
        title: "Rename".into(),
        action: "rename".into(),
        item: Some("c".into()),
        steps: vec![crate::proto::PromptStep {
            name: "n".into(),
            label: "Name".into(),
            kind: crate::proto::StepKind::Text,
            placeholder: None,
            value: None,
            choices: Vec::new(),
            word: None,
        }],
    });
    t.e.pump();
    assert!(t.e.panel().is_none(), "the prompt replaces the panel");
    t.typ("new");
    assert_eq!(t.e.text(), "new", "typing goes to the prompt");
}

#[test]
fn preview_error_clears_the_stale_view() {
    let mut t = T::in_mode();
    t.later(100);
    t.key("down"); // b: stale until its answer
    assert!(t.e.preview().unwrap().stale);
    // the request for b fails instead of answering
    t.e.b.at = None;
    t.e.b.pending = Some((999, "b".into()));
    t.e.sender()
        .send(Answer {
            mode: "things".into(),
            msg: PluginMsg::Error {
                id: Some(999),
                message: "boom".into(),
            },
        })
        .unwrap();
    t.e.pump();
    assert!(t.e.preview().is_none(), "no stale text forever");
}
