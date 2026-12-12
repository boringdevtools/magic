//! Runner items: copy / run in terminal / run in background.
//!
//! Owner: T2.7 (docs/plans/palette-3-plan.md). The command text travels in the item id
//! (`run:copy:<cmd>`, `run:term:<cmd>`, `run:bg:<cmd>`), so [`run_action`] needs no state and any
//! mode (`x`, the plugin protocol) can offer [`runner_items`] and route Enter back here.

use super::{ActionReq, Mode, ModeMeta, Query, Sink};
use crate::proto::{Effect, Item};

const COPY: &str = "run:copy:";
const TERM: &str = "run:term:";
const BG: &str = "run:bg:";

fn argv(cmd: &str) -> Vec<String> {
    vec!["sh".into(), "-c".into(), cmd.into()]
}

/// Copy, Run in terminal, Run in background for `cmd`. Empty (blank) command: no items.
pub fn runner_items(cmd: &str) -> Vec<Item> {
    if cmd.trim().is_empty() {
        return Vec::new();
    }
    let item = |prefix: &str, title: &str| Item {
        id: format!("{prefix}{cmd}"),
        title: title.into(),
        subtitle: Some(cmd.into()),
        ..Item::default()
    };
    vec![
        Item {
            copy: Some(cmd.into()),
            ..item(COPY, "Copy")
        },
        item(TERM, "Run in terminal"),
        item(BG, "Run in background"),
    ]
}

/// Handle Enter on a runner item. Returns false when `item_id` is not a runner id (the sink is
/// then untouched). Terminal: effect then `done`; background: effect (with notify) then `done`.
pub fn run_action(item_id: &str, sink: &Sink) -> bool {
    if let Some(cmd) = item_id.strip_prefix(TERM) {
        sink.effect(Effect::RunTerminal { argv: argv(cmd) });
        sink.done(None);
    } else if let Some(cmd) = item_id.strip_prefix(BG) {
        sink.effect(Effect::RunBackground {
            argv: argv(cmd),
            notify: true,
        });
        sink.done(Some("Running in background".into()));
    } else if let Some(cmd) = item_id.strip_prefix(COPY) {
        sink.effect(Effect::Copy {
            text: cmd.into(),
            keep: false,
            secret: false,
        });
        sink.done(Some("Copied".into()));
    } else {
        return false;
    }
    true
}

struct Runner(ModeMeta);

impl Mode for Runner {
    fn meta(&self) -> &ModeMeta {
        &self.0
    }

    fn query(&mut self, q: &Query, sink: Sink) {
        sink.items(runner_items(&q.text));
    }

    fn action(&mut self, a: &ActionReq, sink: Sink) {
        let handled = a.item.as_deref().is_some_and(|id| run_action(id, &sink));
        if !handled {
            sink.done(None);
        }
    }
}

/// Registry constructor (signature frozen).
pub fn new(ctx: super::Ctx) -> Box<dyn super::Mode> {
    Box::new(Runner(ctx.meta))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modes::Answer;
    use crate::proto::PluginMsg;

    fn run(id: &str) -> Vec<PluginMsg> {
        let (sink, rx) = Sink::pair(3, "runner");
        let mut m = Runner(ModeMeta::default());
        m.action(
            &ActionReq {
                id: 3,
                action: "default".into(),
                item: Some(id.into()),
                ..ActionReq::default()
            },
            sink,
        );
        rx.try_iter().map(|a: Answer| a.msg).collect()
    }

    #[test]
    fn three_items() {
        let it = runner_items("ls -la");
        let titles: Vec<&str> = it.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(titles, ["Copy", "Run in terminal", "Run in background"]);
        assert_eq!(it[0].copy.as_deref(), Some("ls -la"));
        assert!(it[0].host_enter() && !it[1].host_enter() && !it[2].host_enter());
        assert!(runner_items("  ").is_empty());
        let mut ids: Vec<&str> = it.iter().map(|i| i.id.as_str()).collect();
        ids.dedup();
        assert_eq!(ids.len(), 3);
    }

    #[test]
    fn terminal_runs_sh_c_then_done() {
        let m = run(&runner_items("echo 'a b'")[1].id);
        assert_eq!(m.len(), 2);
        assert_eq!(
            m[0],
            PluginMsg::Effect {
                rid: None,
                effect: Effect::RunTerminal {
                    argv: vec!["sh".into(), "-c".into(), "echo 'a b'".into()]
                }
            }
        );
        assert!(matches!(m[1], PluginMsg::Done { id: 3, .. }));
    }

    #[test]
    fn background_notifies() {
        let m = run(&runner_items("make: all")[2].id);
        assert_eq!(
            m[0],
            PluginMsg::Effect {
                rid: None,
                effect: Effect::RunBackground {
                    argv: vec!["sh".into(), "-c".into(), "make: all".into()],
                    notify: true
                }
            }
        );
        assert!(m[1].is_terminal());
    }

    #[test]
    fn unknown_id_is_done_and_query_lists() {
        let m = run("nope");
        assert_eq!(m.len(), 1);
        assert!(matches!(m[0], PluginMsg::Done { .. }));
        let (sink, rx) = Sink::pair(1, "runner");
        Runner(ModeMeta::default()).query(
            &Query {
                text: "x".into(),
                ..Query::default()
            },
            sink,
        );
        match &rx.try_recv().unwrap().msg {
            PluginMsg::Items { items, .. } => assert_eq!(items.len(), 3),
            o => panic!("{o:?}"),
        }
    }
}
