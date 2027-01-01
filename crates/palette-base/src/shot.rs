//! Built-in mode: screenshots, text from the screen and recordings (`ss`, also in the main search). Each row runs
//! `magic shot …` or `magic record …` in
//! the background after a short delay, so the palette is gone before grim captures;
//! `alt+enter` = the same without the editor. `magic` is found like the `tools_magic` modes.

use crate::tools_magic::find_magic;
use palette_core::modes::{ActionReq, Ctx, Mode, ModeMeta, Query, Sink};
use palette_core::proto::{Effect, Item, ItemAction};

/// Seconds to wait so the palette has hidden before the capture.
const DELAY: &str = "0.3";

struct Row {
    id: &'static str,
    title: &'static str,
    subtitle: &'static str,
    /// Of `magic`.
    args: &'static [&'static str],
    /// The palette has to be gone before.
    waits: bool,
    /// Alt+Enter: its name, and what comes to the arguments.
    other: Option<(&'static str, &'static [&'static str])>,
}

const NO_EDIT: Option<(&str, &[&str])> = Some(("Without the editor", &["--no-edit"]));
const GIF: Option<(&str, &[&str])> = Some(("As a GIF", &["--gif"]));

const fn row(
    id: &'static str,
    title: &'static str,
    subtitle: &'static str,
    args: &'static [&'static str],
) -> Row {
    Row {
        id,
        title,
        subtitle,
        args,
        waits: true,
        other: None,
    }
}

const ROWS: &[Row] = &[
    Row {
        other: NO_EDIT,
        ..row(
            "shot:region",
            "Screenshot: Region",
            "Drag an area",
            &["shot", "region"],
        )
    },
    Row {
        other: NO_EDIT,
        ..row(
            "shot:window",
            "Screenshot: Window",
            "The active window",
            &["shot", "window"],
        )
    },
    Row {
        other: NO_EDIT,
        ..row(
            "shot:pick",
            "Screenshot: Pick window…",
            "Click a window",
            &["shot", "window", "--pick"],
        )
    },
    Row {
        other: NO_EDIT,
        ..row(
            "shot:screen",
            "Screenshot: Screen",
            "The focused output",
            &["shot", "screen"],
        )
    },
    Row {
        other: NO_EDIT,
        ..row(
            "shot:all",
            "Screenshot: All screens",
            "Every output",
            &["shot", "screen", "--all"],
        )
    },
    Row {
        waits: false,
        ..row(
            "shot:open",
            "Screenshot: Open folder",
            "Where screenshots are saved",
            &["shot", "open"],
        )
    },
    Row {
        waits: false,
        ..row(
            "shot:last",
            "Screenshot: Last screenshot",
            "Copy it again",
            &["shot", "last"],
        )
    },
    row(
        "shot:text",
        "Copy text from the screen",
        "Drag an area with text or a QR code",
        &["shot", "text"],
    ),
    Row {
        other: GIF,
        ..row(
            "record:region",
            "Record the screen: Region",
            "Drag an area; again to stop",
            &["record", "region"],
        )
    },
    Row {
        other: GIF,
        ..row(
            "record:window",
            "Record the screen: Window",
            "Where the active window is; again to stop",
            &["record", "window"],
        )
    },
    Row {
        other: GIF,
        ..row(
            "record:screen",
            "Record the screen: Screen",
            "The focused output; again to stop",
            &["record", "screen"],
        )
    },
    row(
        "record:stop",
        "Stop recording",
        "Save and copy the video",
        &["record", "stop"],
    ),
    row(
        "record:cancel",
        "Cancel recording",
        "Throw the video away",
        &["record", "cancel"],
    ),
];

pub fn rows() -> Vec<Item> {
    let action = |(title, _): (&str, _)| ItemAction {
        id: "other".into(),
        title: title.into(),
        key: Some("alt+enter".into()),
        ..Default::default()
    };
    ROWS.iter()
        .map(|r| Item {
            subtitle: Some(r.subtitle.into()),
            actions: r.other.map(action).into_iter().collect(),
            ..Item::new(r.id, r.title)
        })
        .collect()
}

/// Background argv for `id`: what needs the palette gone waits [`DELAY`] first
/// (`sh -c 'sleep …; exec "$0" "$@"'`).
pub fn argv(magic: &str, id: &str, other: bool) -> Option<Vec<String>> {
    let row = ROWS.iter().find(|r| r.id == id)?;
    let more = row
        .other
        .filter(|_| other)
        .map_or(&[][..], |(_, args)| args);
    let run = std::iter::once(&magic).chain(row.args).chain(more);
    let run = run.map(|s| s.to_string());
    if !row.waits {
        return Some(run.collect());
    }
    let script = format!("sleep {DELAY}; exec \"$0\" \"$@\"");
    let head = ["sh".to_owned(), "-c".into(), script];
    Some(head.into_iter().chain(run).collect())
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
        match argv(&magic.to_string_lossy(), id, a.action == "other") {
            Some(argv) => {
                sink.effect(Effect::RunBackground {
                    argv,
                    notify: false,
                });
                sink.done(None);
            }
            None => sink.error("unknown row"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_and_actions() {
        let r = rows();
        assert_eq!(r.len(), 13);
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
        assert_eq!(
            argv("/m", "record:screen", true).unwrap()[3..],
            ["/m", "record", "screen", "--gif"]
        );
        assert_eq!(argv("/m", "shot:text", true).unwrap(), sh(&["text"]));
        assert!(argv("/m", "x", false).is_none());
    }
}
