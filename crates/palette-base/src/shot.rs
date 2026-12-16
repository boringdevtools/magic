//! Built-in mode: screenshots (`ss`, also in the main search). Each row runs `magic shot …` in
//! the background after a short delay, so the palette is gone before grim captures;
//! `alt+enter` = the same without the editor. `magic` is found like the `tools_magic` modes.

use crate::tools_magic::find_magic;
use palette_core::modes::{ActionReq, Ctx, Mode, ModeMeta, Query, Sink};
use palette_core::proto::{Effect, Item, ItemAction};

/// Seconds to wait so the palette has hidden before the capture.
const DELAY: &str = "0.3";

/// (item id, title, subtitle, `magic shot` args; empty = not a capture).
const ROWS: &[(&str, &str, &str, &[&str])] = &[
    ("shot:region", "Region", "Drag an area", &["region"]),
    ("shot:window", "Window", "The active window", &["window"]),
    (
        "shot:pick",
        "Pick window…",
        "Click a window",
        &["window", "--pick"],
    ),
    ("shot:screen", "Screen", "The focused output", &["screen"]),
    (
        "shot:all",
        "All screens",
        "Every output",
        &["screen", "--all"],
    ),
    (
        "shot:open",
        "Open folder",
        "Where screenshots are saved",
        &["open"],
    ),
    ("shot:last", "Last screenshot", "Copy it again", &["last"]),
];

fn is_capture(id: &str) -> bool {
    !matches!(id, "shot:open" | "shot:last")
}

pub fn rows() -> Vec<Item> {
    ROWS.iter()
        .map(|(id, title, sub, _)| Item {
            subtitle: Some((*sub).into()),
            actions: if is_capture(id) {
                vec![ItemAction {
                    id: "no_edit".into(),
                    title: "Without the editor".into(),
                    key: Some("alt+enter".into()),
                    ..Default::default()
                }]
            } else {
                vec![]
            },
            ..Item::new(*id, format!("Screenshot: {title}"))
        })
        .collect()
}

/// Background argv for `id`: captures wait [`DELAY`] first (`sh -c 'sleep …; exec "$0" "$@"'`).
pub fn argv(magic: &str, id: &str, no_edit: bool) -> Option<Vec<String>> {
    let (_, _, _, args) = ROWS.iter().find(|r| r.0 == id)?;
    let mut v: Vec<String> = vec![magic.into(), "shot".into()];
    v.extend(args.iter().map(|s| s.to_string()));
    if !is_capture(id) {
        return Some(v);
    }
    if no_edit {
        v.push("--no-edit".into());
    }
    let mut sh = vec![
        "sh".to_string(),
        "-c".into(),
        format!("sleep {DELAY}; exec \"$0\" \"$@\""),
    ];
    sh.extend(v);
    Some(sh)
}

struct Shot {
    meta: ModeMeta,
}

pub fn new(ctx: Ctx) -> Box<dyn Mode> {
    Box::new(Shot { meta: ctx.meta })
}

impl Mode for Shot {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }

    fn query(&mut self, q: &Query, sink: Sink) {
        // Main search: only once the user types, so the empty root stays the apps list.
        if q.main && q.text.trim().is_empty() {
            return sink.items(Vec::new());
        }
        sink.items(rows());
    }

    fn action(&mut self, a: &ActionReq, sink: Sink) {
        let Some(id) = a.item.as_deref() else {
            return sink.done(None);
        };
        let Some(magic) = find_magic() else {
            return sink
                .error("magic not found (MAGIC_PALETTE_MAGIC_BIN, beside the palette or on PATH)");
        };
        match argv(&magic.to_string_lossy(), id, a.action == "no_edit") {
            Some(argv) => {
                sink.effect(Effect::RunBackground {
                    argv,
                    notify: false,
                });
                sink.done(None);
            }
            None => sink.error("unknown screenshot row"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_and_actions() {
        let r = rows();
        assert_eq!(r.len(), 7);
        assert_eq!(r[0].title, "Screenshot: Region");
        assert_eq!(r[0].actions[0].key.as_deref(), Some("alt+enter"));
        assert!(
            r.iter()
                .find(|i| i.id == "shot:last")
                .unwrap()
                .actions
                .is_empty()
        );
    }

    #[test]
    fn argv_per_row() {
        let sh = |rest: &[&str]| {
            let mut v = vec!["sh", "-c", "sleep 0.3; exec \"$0\" \"$@\"", "/m", "shot"];
            v.extend(rest);
            v.into_iter().map(String::from).collect::<Vec<_>>()
        };
        assert_eq!(argv("/m", "shot:region", false).unwrap(), sh(&["region"]));
        assert_eq!(
            argv("/m", "shot:pick", true).unwrap(),
            sh(&["window", "--pick", "--no-edit"])
        );
        assert_eq!(
            argv("/m", "shot:all", false).unwrap(),
            sh(&["screen", "--all"])
        );
        assert_eq!(
            argv("/m", "shot:last", true).unwrap(),
            ["/m", "shot", "last"]
        );
        assert_eq!(
            argv("/m", "shot:open", false).unwrap(),
            ["/m", "shot", "open"]
        );
        assert!(argv("/m", "x", false).is_none());
    }
}
