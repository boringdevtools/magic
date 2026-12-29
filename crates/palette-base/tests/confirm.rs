//! Lane A confirm (plan palette-7 U10) on lane C's real rows: system reboot / power off / log
//! out and window close ask first; `y` runs, Esc sends nothing. The rows come from the pure
//! `rows` functions (no tools run); the engine only collects effects, nothing executes.

use std::sync::{Arc, Mutex};

use magic_sys::wm::Client;
use palette_base::{system, windows};
use palette_core::engine::state::{Engine, Out};
use palette_core::model::View;
use palette_core::modes::{ActionReq, Mode, ModeMeta, Query, Sink};
use palette_core::proto::{Effect, Item, StepKind};

type Log = Arc<Mutex<Vec<String>>>;

struct Rows(ModeMeta, Vec<Item>, Log);

impl Mode for Rows {
    fn meta(&self) -> &ModeMeta {
        &self.0
    }
    fn query(&mut self, _q: &Query, sink: Sink) {
        sink.items(self.1.clone());
    }
    fn action(&mut self, a: &ActionReq, sink: Sink) {
        self.2
            .lock()
            .unwrap()
            .push(format!("{} {}", a.action, a.item.as_deref().unwrap_or("")));
        sink.effect(Effect::RunBackground {
            argv: vec!["true".into()],
            notify: false,
        });
        sink.done(None);
    }
}

fn engine(prefix: &str, items: Vec<Item>) -> (Engine, Log) {
    let log = Log::default();
    let meta = ModeMeta {
        id: "m".into(),
        prefix: prefix.into(),
        title: "M".into(),
        ..ModeMeta::default()
    };
    let mut e = Engine::new(vec![Box::new(Rows(meta, items, log.clone()))], None);
    e.show();
    e.insert(&format!(">{prefix} "));
    (e, log)
}

fn key(e: &mut Engine, k: &str) {
    e.key(k.parse().unwrap());
}

fn select(e: &mut Engine, title: &str) {
    let n = e.all_rows().iter().position(|r| r.title == title).unwrap();
    for _ in 0..n {
        key(e, "down");
    }
}

fn asks(e: &Engine, label: &str) {
    match e.model().view {
        View::Prompt(p) => {
            assert_eq!(p.kind, StepKind::Confirm);
            assert_eq!(p.label, label);
        }
        v => panic!("no confirm step: {v:?}"),
    }
}

fn ran(e: &mut Engine) -> bool {
    e.take_out().iter().any(|o| {
        matches!(
            o,
            Out::Effect {
                effect: Effect::RunBackground { .. },
                ..
            }
        )
    })
}

#[test]
fn confirm_covers_system_rows() {
    let env = system::Env {
        cospace: false,
        have: &|_| true,
        hypr: false,
        sway: true,
        uwsm_active: false,
        session_id: Some("1".into()),
        hibernate: true,
    };
    let items: Vec<Item> = system::rows(&env, &[], None)
        .into_iter()
        .map(|(i, _)| i)
        .collect();
    for (title, label) in [
        ("Reboot", "Reboot now?"),
        ("Power off", "Power off now?"),
        ("Log out", "Log out now?"),
        ("Hibernate", "Hibernate now?"),
    ] {
        // Esc: nothing runs
        let (mut e, log) = engine("z", items.clone());
        select(&mut e, title);
        key(&mut e, "enter");
        asks(&e, label);
        key(&mut e, "esc");
        assert!(log.lock().unwrap().is_empty(), "{title}");
        assert!(!ran(&mut e), "{title}");
        // y + Enter: runs
        select(&mut e, title);
        key(&mut e, "enter");
        e.insert("y");
        key(&mut e, "enter");
        assert_eq!(log.lock().unwrap().len(), 1, "{title}");
        assert!(ran(&mut e), "{title}");
    }
    // rows without `confirm` run at once
    let (mut e, log) = engine("z", items);
    select(&mut e, "Lock");
    key(&mut e, "enter");
    assert_eq!(*log.lock().unwrap(), ["default lock"]);
}

#[test]
fn confirm_covers_window_close() {
    let client = Client {
        id: "0x1".into(),
        title: "Editor".into(),
        class: "foot".into(),
        x: 0,
        y: 0,
        w: 10,
        h: 10,
        focused: true,
        toplevel: None,
        visible: true,
    };
    let mut items = windows::rows(&[client]);
    // the close action has no key (the action panel of lane B runs it); give it one here to
    // drive the same engine path (`a_confirm(mode, item, "close")`)
    items[0].actions[0].key = Some("ctrl+w".into());
    let (mut e, log) = engine("h", items);
    key(&mut e, "ctrl+w");
    asks(&e, "Close “Editor”?");
    key(&mut e, "esc");
    assert!(log.lock().unwrap().is_empty());
    key(&mut e, "ctrl+w");
    e.insert("y");
    key(&mut e, "enter");
    assert_eq!(*log.lock().unwrap(), ["close 0x1"]);
}
