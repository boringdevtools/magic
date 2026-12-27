//! Built-in mode: workspaces (`ws`): every Hyprland / sway workspace with its window count and
//! window titles; Enter switches to it. Busiest first (then id), empty ones last. Hyprland:
//! `hyprctl dispatch workspace <id>`, and for a Lua config (where `dispatch` evaluates Lua, see
//! `docs/agents/project.md`) the retry `hl.dsp.focus({ workspace = "<id>" })` (Lua spelling
//! unverified on a real Hyprland). cospace: `crate::cospace`. sway: `swaymsg workspace number N` / `workspace <name>`.

use crate::cospace;
use magic_sys::wm::{Wm, Workspace};
use palette_core::modes::{ActionReq, Ctx, Mode, ModeMeta, Query, Sink};
use palette_core::proto::{Badge, Effect, Item, Tone};

/// Numeric id, or the name for sway workspaces without a number.
fn ws_id(w: &Workspace) -> String {
    if w.id >= 0 && !w.name.is_empty() && w.name != w.id.to_string() && wm_is_named(w) {
        return format!("name:{}", w.name);
    }
    w.id.to_string()
}

/// Hyprland named workspaces have a positive id too but a name that is not the id.
fn wm_is_named(w: &Workspace) -> bool {
    w.name.parse::<i64>().is_err()
}

/// Rows sorted by window count (desc), then id; the focused one is badged.
pub fn rows(wss: &[Workspace]) -> Vec<Item> {
    let mut v: Vec<&Workspace> = wss.iter().collect();
    v.sort_by(|a, b| b.windows.len().cmp(&a.windows.len()).then(a.id.cmp(&b.id)));
    v.into_iter()
        .map(|w| {
            let n = w.windows.len();
            let title = if wm_is_named(w) && !w.name.is_empty() {
                w.name.clone()
            } else {
                format!("Workspace {}", w.name)
            };
            let sub = if n == 0 {
                "empty".to_string()
            } else {
                let names: Vec<&str> = w
                    .windows
                    .iter()
                    .map(|c| {
                        if c.title.is_empty() {
                            c.class.as_str()
                        } else {
                            c.title.as_str()
                        }
                    })
                    .collect();
                format!(
                    "{n} window{}: {}",
                    if n == 1 { "" } else { "s" },
                    names.join(" · ")
                )
            };
            Item {
                subtitle: Some(sub),
                badge: w.focused.then(|| Badge {
                    text: "current".into(),
                    tone: Tone::Ok,
                }),
                ..Item::new(ws_id(w), &title)
            }
        })
        .collect()
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Argv that switches to workspace `id` (an item id from [`rows`]). Hyprland: a shell line that
/// tries the legacy dispatcher, then the Lua one.
pub fn switch_argv(wm: Wm, id: &str) -> Vec<String> {
    let s = |a: &[&str]| a.iter().map(|x| x.to_string()).collect();
    match wm {
        Wm::Sway => match id.strip_prefix("name:") {
            Some(n) => s(&["swaymsg", "workspace", n]),
            None => s(&["swaymsg", "workspace", "number", id]),
        },
        Wm::Hypr => {
            let lua = format!(
                "hl.dsp.focus({{ workspace = \"{}\" }})",
                id.replace('"', "")
            );
            let line = format!(
                "hyprctl dispatch workspace {} || hyprctl dispatch {}",
                quote(id),
                quote(&lua)
            );
            s(&["sh", "-c", &line])
        }
    }
}

struct Workspaces {
    meta: ModeMeta,
    wm: Option<Wm>,
}

pub fn new(ctx: Ctx) -> Box<dyn Mode> {
    Box::new(Workspaces {
        meta: ctx.meta,
        wm: None,
    })
}

impl Mode for Workspaces {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }

    fn query(&mut self, _q: &Query, sink: Sink) {
        if magic_sys::cospace::detect() {
            return cospace::list(sink, "No workspaces", cospace::workspace_rows);
        }
        self.wm = Wm::detect();
        let Some(wm) = self.wm else {
            return sink.items(vec![Item::new(
                "note",
                "Workspaces needs cospace, Hyprland or sway",
            )]);
        };
        std::thread::spawn(move || match wm.workspaces() {
            Ok(w) if w.is_empty() => sink.empty("No workspaces"),
            Ok(w) => sink.items(rows(&w)),
            Err(e) => sink.error(format!("{e:#}")),
        });
    }

    fn action(&mut self, a: &ActionReq, sink: Sink) {
        if magic_sys::cospace::detect() {
            return cospace::act("workspaces", a, sink);
        }
        let (Some(wm), Some(id)) = (self.wm.or_else(Wm::detect), a.item.as_deref()) else {
            return sink.done(None);
        };
        if id == "note" {
            return sink.done(None);
        }
        sink.effect(Effect::RunBackground {
            argv: switch_argv(wm, id),
            notify: false,
        });
        sink.done(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use magic_sys::wm::WsWindow;

    fn w(id: i64, name: &str, n: usize, focused: bool) -> Workspace {
        Workspace {
            id,
            name: name.into(),
            windows: (0..n)
                .map(|i| WsWindow {
                    class: format!("c{i}"),
                    title: if i == 0 { "t0".into() } else { String::new() },
                })
                .collect(),
            focused,
        }
    }

    #[test]
    fn sorted_by_count_then_id_empty_last() {
        let r = rows(&[
            w(1, "1", 0, false),
            w(2, "2", 1, false),
            w(3, "3", 2, true),
            w(4, "4", 1, false),
        ]);
        let ids: Vec<&str> = r.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["3", "2", "4", "1"]);
        assert_eq!(r[0].subtitle.as_deref(), Some("2 windows: t0 · c1"));
        assert_eq!(r[0].badge.as_ref().unwrap().text, "current");
        assert_eq!(r[1].subtitle.as_deref(), Some("1 window: t0"));
        assert_eq!(r[3].subtitle.as_deref(), Some("empty"));
        assert_eq!(r[0].title, "Workspace 3");
    }

    #[test]
    fn named_workspace_uses_name_id() {
        let r = rows(&[w(5, "web", 1, false)]);
        assert_eq!((r[0].id.as_str(), r[0].title.as_str()), ("name:web", "web"));
    }

    #[test]
    fn switch_argv_per_wm_and_syntax() {
        assert_eq!(
            switch_argv(Wm::Sway, "3"),
            ["swaymsg", "workspace", "number", "3"]
        );
        assert_eq!(
            switch_argv(Wm::Sway, "name:web"),
            ["swaymsg", "workspace", "web"]
        );
        let h = switch_argv(Wm::Hypr, "3");
        assert_eq!(h[..2], ["sh", "-c"]);
        assert_eq!(
            h[2],
            "hyprctl dispatch workspace '3' || hyprctl dispatch 'hl.dsp.focus({ workspace = \"3\" })'"
        );
    }
}
