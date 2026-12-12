//! The stdio loop and dispatch (`plugin::serve`) with test modes (T4.1).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use palette_core::proto::{Effect, EventName, Item, PluginMsg};
use palette_kaihuman::gh::client::Read;
use palette_kaihuman::plugin::{Act, Cx, EditorMsg, KMode, MODE_IDS, Query, Req};
use serde_json::json;

use crate::harness::{Kit, Plugin, REPO};

type Log = Arc<Mutex<Vec<String>>>;

struct Echo(Log);

impl KMode for Echo {
    fn query(&self, cx: &Cx, req: &Req, q: &Query) -> Result<(), String> {
        match q.text.as_str() {
            "fail" => return Err("boom".into()),
            "many" => {
                let all: Vec<Item> = (0..300).map(|i| Item::new(i.to_string(), "x")).collect();
                req.items(all.clone(), true);
                req.items(all, false);
            }
            "slow" => {
                while !req.is_cancelled() {
                    std::thread::sleep(Duration::from_millis(5));
                }
                req.items(vec![Item::new("late", "late")], false);
                self.0.lock().unwrap().push("slow saw cancel".into());
            }
            "save" => {
                let v = cx.effect_wait(
                    Effect::SaveAs {
                        suggested: "a.md".into(),
                        text: "t".into(),
                    },
                    Duration::from_secs(5),
                )?;
                req.done(Some(format!("saved {}", v.unwrap_or_default())));
            }
            "nothing" => {}
            "serial" => {
                let log = self.0.clone();
                let v = cx.on_serial_wait(Duration::from_secs(5), move |_| {
                    log.lock().unwrap().push("serial ran".into());
                    7
                })?;
                req.done(Some(format!("serial {v}")));
            }
            "repo" => {
                let gh = cx.gh()?;
                let Read::Found { content, .. } = gh.read("x.md", None)? else {
                    return Err("missing".into());
                };
                req.items(vec![Item::new("x", content)], false);
            }
            t => req.items(
                vec![Item::new(
                    format!("echo:{t}"),
                    format!("{t} main={} submit={}", q.main, q.submit),
                )],
                false,
            ),
        }
        Ok(())
    }

    fn children(&self, _cx: &Cx, req: &Req, item: &str) -> Result<(), String> {
        req.items(
            vec![Item::new("echo:child", format!("below {item}"))],
            false,
        );
        Ok(())
    }

    fn action(&self, _cx: &Cx, req: &Req, act: &Act) -> Result<(), String> {
        req.done(Some(format!(
            "echo {} {:?} {:?}",
            act.action, act.item, act.inputs
        )));
        Ok(())
    }

    fn editor(&self, _cx: &Cx, ev: &EditorMsg) {
        self.0
            .lock()
            .unwrap()
            .push(format!("editor {:?} {:?}", ev.event, ev.text));
    }

    fn event(&self, _cx: &Cx, name: EventName) {
        self.0.lock().unwrap().push(format!("event {name:?}"));
    }

    fn shutdown(&self, _cx: &Cx) {
        self.0.lock().unwrap().push("shutdown".into());
    }
}

struct Global;

impl KMode for Global {
    fn query(&self, _cx: &Cx, _req: &Req, _q: &Query) -> Result<(), String> {
        Ok(())
    }
    fn action(&self, _cx: &Cx, req: &Req, act: &Act) -> Result<(), String> {
        req.done(Some(format!("global {} {:?}", act.action, act.item)));
        Ok(())
    }
}

fn start(kit: &Kit) -> (Plugin, Log) {
    let log: Log = Arc::default();
    let p = Plugin::start(kit.setup_with(vec![
        ("echo", Box::new(Echo(log.clone()))),
        ("actions", Box::new(Global)),
    ]));
    p.hello(&["editor", "save_as"]);
    (p, log)
}

fn toast(m: &PluginMsg) -> String {
    match m {
        PluginMsg::Done { toast, .. } => toast.clone().unwrap_or_default(),
        m => panic!("not done: {m:?}"),
    }
}

#[test]
fn hello_query_and_terminal_messages() {
    let kit = Kit::new();
    let (p, _) = start(&kit);
    let m = p.ask(json!({"type":"query","id":1,"mode":"echo","text":"hi","main":true}));
    let PluginMsg::Items {
        id, items, more, ..
    } = &m[0]
    else {
        panic!("{m:?}")
    };
    assert_eq!((*id, *more), (1, false));
    assert_eq!(items[0].title, "hi main=true submit=false");
    // Err → one error with the id.
    let m = p.ask(json!({"type":"query","id":2,"mode":"echo","text":"fail"}));
    assert_eq!(
        m,
        [PluginMsg::Error {
            id: Some(2),
            message: "boom".into()
        }]
    );
    // Nothing sent → done.
    let m = p.ask(json!({"type":"query","id":3,"mode":"echo","text":"nothing"}));
    assert!(matches!(m[..], [PluginMsg::Done { id: 3, .. }]));
    // Unknown mode.
    let m = p.ask(json!({"type":"query","id":4,"mode":"zzz","text":""}));
    assert!(
        matches!(&m[0], PluginMsg::Error { id: Some(4), message } if message.contains("unknown mode zzz"))
    );
    assert_eq!(p.shutdown(), 0);
}

#[test]
fn items_are_capped_at_500_per_request() {
    let kit = Kit::new();
    let (p, _) = start(&kit);
    let m = p.ask(json!({"type":"query","id":1,"mode":"echo","text":"many"}));
    let n: usize = m
        .iter()
        .map(|m| match m {
            PluginMsg::Items { items, .. } => items.len(),
            _ => 0,
        })
        .sum();
    assert_eq!(n, 500);
    p.close();
}

#[test]
fn children_and_actions_route_by_item_prefix() {
    let kit = Kit::new();
    let (p, _) = start(&kit);
    let m = p.ask(json!({"type":"children","id":1,"item":"echo:a:b"}));
    let PluginMsg::Items { items, .. } = &m[0] else {
        panic!()
    };
    assert_eq!(items[0].title, "below a:b");
    let m = p
        .ask(json!({"type":"action","id":2,"action":"default","item":"echo:x","inputs":{"k":"v"}}));
    assert_eq!(toast(&m[0]), r#"echo default Some("x") {"k": "v"}"#);
    // No mode prefix → `actions` with the full id.
    let m = p.ask(json!({"type":"action","id":3,"action":"sync-now"}));
    assert_eq!(toast(&m[0]), "global sync-now None");
    let m = p.ask(json!({"type":"action","id":4,"action":"default","item":"other:1"}));
    assert_eq!(toast(&m[0]), r#"global default Some("other:1")"#);
    let m = p.ask(json!({"type":"children","id":5,"item":"nope"}));
    assert!(matches!(&m[0], PluginMsg::Error { id: Some(5), .. }));
    p.close();
}

#[test]
fn cancel_drops_late_answers() {
    let kit = Kit::new();
    let (p, log) = start(&kit);
    p.send(json!({"type":"query","id":1,"mode":"echo","text":"slow"}));
    p.send(json!({"type":"cancel","id":1}));
    let m = p.ask(json!({"type":"query","id":2,"mode":"echo","text":"next"}));
    assert!(matches!(&m[0], PluginMsg::Items { id: 2, .. }), "{m:?}");
    for _ in 0..200 {
        if !log.lock().unwrap().is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(log.lock().unwrap()[0], "slow saw cancel");
    assert_eq!(p.next_within(200), None, "late answer of id 1 was dropped");
    p.close();
}

#[test]
fn effect_wait_gets_the_effect_result() {
    let kit = Kit::new();
    let (p, _) = start(&kit);
    p.send(json!({"type":"query","id":1,"mode":"echo","text":"save"}));
    let PluginMsg::Effect { rid, effect } = p.next() else {
        panic!()
    };
    assert!(matches!(effect, Effect::SaveAs { .. }));
    let rid = rid.expect("rid");
    p.send(json!({"type":"effect_result","rid":rid,"ok":true,"value":"/tmp/a.md"}));
    let m = p.until_terminal(1);
    assert_eq!(toast(m.last().unwrap()), r#"saved "/tmp/a.md""#);
    // ok:false → error.
    p.send(json!({"type":"query","id":2,"mode":"echo","text":"save"}));
    let PluginMsg::Effect { rid, .. } = p.next() else {
        panic!()
    };
    p.send(json!({"type":"effect_result","rid":rid.unwrap(),"ok":false,"error":"no"}));
    let m = p.until_terminal(2);
    assert_eq!(
        m.last().unwrap(),
        &PluginMsg::Error {
            id: Some(2),
            message: "no".into()
        }
    );
    p.close();
}

#[test]
fn editor_and_events_are_serial_and_shutdown_runs_last() {
    let kit = Kit::new();
    let (p, log) = start(&kit);
    p.send(json!({"type":"editor","view":"braindump","event":"open"}));
    p.send(json!({"type":"editor","view":"braindump","event":"changed","text":"a"}));
    p.send(json!({"type":"event","name":"tick"}));
    p.send(json!({"type":"editor","view":"braindump","event":"hidden","text":"ab"}));
    assert_eq!(p.shutdown(), 0);
    assert_eq!(
        *log.lock().unwrap(),
        [
            "editor Open None",
            "editor Changed Some(\"a\")",
            "event Tick",
            "editor Hidden Some(\"ab\")",
            "shutdown"
        ]
    );
}

#[test]
fn bad_lines_get_an_error_and_the_loop_goes_on() {
    let kit = Kit::new();
    let (p, _) = start(&kit);
    p.send(json!({"type":"bogus"}));
    assert!(matches!(p.next(), PluginMsg::Error { id: None, .. }));
    let m = p.ask(json!({"type":"query","id":1,"mode":"echo","text":"ok"}));
    assert!(matches!(&m[0], PluginMsg::Items { id: 1, .. }));
    assert_eq!(p.close(), 0);
}

#[test]
fn cx_reaches_github_with_the_env_token_and_repo() {
    let kit = Kit::new();
    kit.gh.put_file("x.md", "hello");
    let (p, _) = start(&kit);
    let m = p.ask(json!({"type":"query","id":1,"mode":"echo","text":"repo"}));
    let PluginMsg::Items { items, .. } = &m[0] else {
        panic!("{m:?}")
    };
    assert_eq!(items[0].title, "hello");
    p.close();
    // No repo chosen → NO_REPO; no token anywhere → not logged in.
    let (cx, _) = kit.cx();
    std::fs::remove_file(kit.env.settings_file()).unwrap();
    assert!(cx.gh().err().unwrap().starts_with("No repository selected"));
    let mut env = kit.env.clone();
    env.token = None;
    let cx2 = Cx::new(
        env,
        kit.secrets.clone(),
        kit.clock.func(),
        palette_kaihuman::plugin::Out::new(std::io::sink()),
    );
    assert!(cx2.token().unwrap_err().starts_with("Not logged in"));
    assert_eq!(cx.repo().unwrap_err(), palette_kaihuman::config::NO_REPO);
    let _ = REPO;
}

#[test]
fn real_table_answers_every_mode() {
    let kit = Kit::new();
    let p = Plugin::start(kit.setup());
    p.hello(&[]);
    for (i, mode) in MODE_IDS.iter().enumerate() {
        let id = i as u64 + 1;
        let m = p.ask(json!({"type":"query","id":id,"mode":mode,"text":""}));
        assert!(m.last().unwrap().is_terminal(), "{mode}: {m:?}");
    }
    assert_eq!(p.shutdown(), 0);
}

#[test]
fn on_serial_runs_after_queued_editor_events() {
    let kit = Kit::new();
    let (p, log) = start(&kit);
    p.send(json!({"type":"editor","view":"braindump","event":"changed","text":"a"}));
    let m = p.ask(json!({"type":"query","id":1,"mode":"echo","text":"serial"}));
    assert_eq!(toast(&m[0]), "serial 7");
    assert_eq!(
        *log.lock().unwrap(),
        ["editor Changed Some(\"a\")", "serial ran"]
    );
    assert_eq!(p.shutdown(), 0);
}

/// `usage` moved to palette-base (group `claude`): neither the manifest nor the dispatch table
/// has it, and the `u` prefix is not declared by kaihuman any more.
#[test]
fn kaihuman_manifest_has_no_usage() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/kaihuman/plugin.toml");
    let m = palette_core::manifest::parse(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert!(m.modes.iter().all(|d| d.id != "usage" && d.prefix != "u"));
    assert!(!MODE_IDS.contains(&"usage"));
}
