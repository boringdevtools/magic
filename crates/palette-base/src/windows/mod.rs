//! Built-in mode: windows (F2, `h`): list the compositor's windows (cospace, Hyprland, sway) and
//! focus or close one; on cospace also move it (`crate::cospace`). Other compositors get one note row. Lists come from `magic_sys::wm`; the
//! commands are `hyprctl dispatch focuswindow|closewindow address:<id>` and
//! `swaymsg [con_id=<id>] focus|kill`. Hyprland with a Lua config evaluates `dispatch` args as
//! Lua (see `docs/agents/project.md`): unverified there.

use crate::cospace;
use magic_sys::wm::{Client, Wm};
use palette_core::modes::{ActionReq, Ctx, Mode, ModeMeta, Query, Sink};
use palette_core::proto::{Badge, Effect, Item, ItemAction, Tone};

/// Argv that focuses `id`.
pub fn focus_argv(wm: Wm, id: &str) -> Vec<String> {
    let s = |a: &[&str]| a.iter().map(|x| x.to_string()).collect();
    match wm {
        Wm::Hypr => s(&[
            "hyprctl",
            "dispatch",
            "focuswindow",
            &format!("address:{id}"),
        ]),
        Wm::Sway => s(&["swaymsg", &format!("[con_id={id}]"), "focus"]),
    }
}

/// Argv that closes `id`.
pub fn close_argv(wm: Wm, id: &str) -> Vec<String> {
    let s = |a: &[&str]| a.iter().map(|x| x.to_string()).collect();
    match wm {
        Wm::Hypr => s(&[
            "hyprctl",
            "dispatch",
            "closewindow",
            &format!("address:{id}"),
        ]),
        Wm::Sway => s(&["swaymsg", &format!("[con_id={id}]"), "kill"]),
    }
}

/// One row per window; the focused one is badged.
pub fn rows(clients: &[Client]) -> Vec<Item> {
    clients
        .iter()
        .map(|c| {
            let title = if c.title.is_empty() {
                c.class.clone()
            } else {
                c.title.clone()
            };
            Item {
                subtitle: Some(c.class.clone()),
                icon: Some(c.class.to_lowercase()),
                badge: c.focused.then(|| Badge {
                    text: "focused".into(),
                    tone: Tone::Ok,
                }),
                actions: vec![ItemAction {
                    id: "close".into(),
                    title: "Close window".into(),
                    confirm: Some(format!("Close “{title}”?")),
                    destructive: true,
                    ..Default::default()
                }],
                ..Item::new(&c.id, &title)
            }
        })
        .collect()
}

/// Shown when there is no supported compositor.
pub fn note_row() -> Item {
    Item::new("note", "Windows needs cospace, Hyprland or sway")
}

struct Windows {
    meta: ModeMeta,
    wm: Option<Wm>,
}

pub fn new(ctx: Ctx) -> Box<dyn Mode> {
    Box::new(Windows {
        meta: ctx.meta,
        wm: None,
    })
}

impl Mode for Windows {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }

    fn query(&mut self, _q: &Query, sink: Sink) {
        if magic_sys::cospace::detect() {
            return cospace::list(sink, "No windows", cospace::window_rows);
        }
        self.wm = Wm::detect();
        let Some(wm) = self.wm else {
            return sink.items(vec![note_row()]);
        };
        std::thread::spawn(move || match wm.clients() {
            Ok(c) if c.is_empty() => sink.empty("No windows"),
            Ok(c) => sink.items(rows(&c)),
            Err(e) => sink.error(format!("{e:#}")),
        });
    }

    fn action(&mut self, a: &ActionReq, sink: Sink) {
        if magic_sys::cospace::detect() {
            return cospace::act("windows", a, sink);
        }
        let (Some(wm), Some(id)) = (self.wm.or_else(Wm::detect), a.item.as_deref()) else {
            return sink.done(None);
        };
        if id == "note" {
            return sink.done(None);
        }
        let argv = match a.action.as_str() {
            "close" => close_argv(wm, id),
            _ => focus_argv(wm, id),
        };
        sink.effect(Effect::RunBackground {
            argv,
            notify: false,
        });
        sink.done(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use magic_sys::wm::{parse_hypr_clients, parse_sway_tree};

    #[test]
    fn windows_rows_from_hyprctl_json() {
        let j = r#"[{"address":"0xab","mapped":true,"hidden":false,"at":[0,0],"size":[10,10],
            "class":"foot","title":"~ zsh"},
            {"address":"0xcd","mapped":true,"hidden":false,"at":[0,0],"size":[10,10],
            "class":"Firefox","title":""}]"#;
        let r = rows(&parse_hypr_clients(j).unwrap());
        assert_eq!(r.len(), 2);
        assert_eq!((r[0].id.as_str(), r[0].title.as_str()), ("0xab", "~ zsh"));
        assert_eq!(r[1].title, "Firefox"); // empty title falls back to the class
        assert_eq!(r[0].subtitle.as_deref(), Some("foot"));
        assert!(r[0].actions[0].destructive && r[0].actions[0].confirm.is_some());
    }

    #[test]
    fn windows_rows_from_sway_tree() {
        let j = r#"{"nodes":[{"id":7,"name":"term","app_id":"foot","focused":true,
            "rect":{"x":0,"y":0,"width":5,"height":5},"nodes":[],"floating_nodes":[]}],"floating_nodes":[]}"#;
        let r = rows(&parse_sway_tree(j).unwrap());
        assert_eq!(r[0].id, "7");
        assert_eq!(r[0].badge.as_ref().unwrap().text, "focused");
    }

    #[test]
    fn focus_argv_per_wm() {
        assert_eq!(
            focus_argv(Wm::Hypr, "0xab"),
            ["hyprctl", "dispatch", "focuswindow", "address:0xab"]
        );
        assert_eq!(
            focus_argv(Wm::Sway, "7"),
            ["swaymsg", "[con_id=7]", "focus"]
        );
    }

    #[test]
    fn close_argv_per_wm() {
        assert_eq!(
            close_argv(Wm::Hypr, "0xab"),
            ["hyprctl", "dispatch", "closewindow", "address:0xab"]
        );
        assert_eq!(close_argv(Wm::Sway, "7"), ["swaymsg", "[con_id=7]", "kill"]);
    }

    #[test]
    fn other_compositor_one_note_row() {
        let n = note_row();
        assert_eq!(n.title, "Windows needs cospace, Hyprland or sway");
        assert!(n.actions.is_empty());
    }
}
