# In-process mode in palette-base (Rust)

For modes shipped inside `magic-palette` itself (no process, no protocol, no marketplace). Only for
this repo; third parties write [exec plugins](README.md). Sources:
`crates/palette-core/src/modes/mod.rs` (`Mode`, `ModeMeta`, `Sink`, `Ctx`, `Registry`,
`RESERVED_PREFIXES`), `crates/palette-base/src/lib.rs` (`register`, `PREFIXES`, tests),
`crates/palette-base/AGENTS.md`.

## The trait

```rust
pub trait Mode: Send {
    fn meta(&self) -> &ModeMeta;
    fn query(&mut self, q: &Query, sink: Sink);                  // required
    fn children(&mut self, item: &str, sink: Sink) { sink.items(Vec::new()) }
    fn action(&mut self, a: &ActionReq, sink: Sink) { sink.done(None) }
    fn preview(&mut self, item: &str, sink: Sink) { sink.done(None) }
    fn links_changed(&mut self, links: &Links) {}
}
```

Every call ends with exactly one terminal message on its `Sink` (it is `Clone + Send`: answer from a
thread for slow work). Same semantics as the [protocol](protocol.md) messages:

| `Sink` method                                   | message                  | terminal |
| ----------------------------------------------- | ------------------------ | -------- |
| `items(Vec<Item>)`                              | `items{more:false}`      | yes      |
| `more(items, replace)`                          | `items{more:true}`       | no       |
| `empty(text)`                                   | no rows + `empty_text`   | yes      |
| `prompt(title, action, item, steps)`            | `prompt`                 | yes      |
| `detail(title, text, DetailFormat)`             | `detail`                 | yes      |
| `preview(item, title, PreviewFormat, text, kv)` | `preview`                | yes      |
| `done(toast: Option<String>)`                   | `done` (no toast = hide) | yes      |
| `error(message)`                                | `error`                  | yes      |
| `effect(Effect)`                                | `effect`                 | no       |
| `send(PluginMsg)`, `id()`                       | raw                      | —        |

Types: `Query { id, text, submit, main }`, `ActionReq { id, action, item: Option<String>, inputs:
BTreeMap<String,String> }` (`action == "default"` = Enter), `palette_core::proto::{Item, ItemAction,
Effect, PromptStep, StepKind, DetailFormat, PreviewFormat, Badge, Tone}`, `Ctx { meta, paths, links }`.

`ModeMeta { id, prefix, title, placeholder, main, submit, history, recents, debounce_ms, preview, multiline }`;
build it with `palette_core::modes::meta(id, prefix, title, placeholder)` (sets `recents: true`,
the rest off) and struct update: `ModeMeta { main: true, ..meta("x", "x", "X", "") }`. Built-in ids
have no `.` (plugins are `<plugin>.<id>`); inside a request they are trusted for `secret_set` with a value (`fx::secret::secret_set_for`).

## Steps

1. **File** `crates/palette-base/src/<name>.rs` with `pub fn new(ctx: Ctx) -> Box<dyn Mode>`.
2. **Module**: `pub mod <name>;` in `crates/palette-base/src/lib.rs` (alphabetical list at the top).
3. **Register**: append one `add(...)` line at the end of `register` (help order; OS-only modes
   inside `if cfg!(target_os = "linux") { … }`). `[base] disable = ["<id>"]` in `palette.toml`
   skips it automatically.
4. **Prefix** (if any, one lower-case letter by convention):
   - add `("<id>", "<p>")` to `PREFIXES` in `crates/palette-base/src/lib.rs` (every OS);
   - add `"<p>"` to `RESERVED_PREFIXES` in `crates/palette-core/src/modes/mod.rs`, **sorted**;
   - pick one not used by plugins either: kaihuman uses `b p r g gw f x d q j id`, `links-example`
     uses `gh cr dk`; a newly reserved prefix makes `plugin enable` refuse any user plugin using it.
5. **Tests to update**: `registry_lists_every_builtin` (insert your id into `want` at its
   position, mind the Linux `insert`s), `prefixes_unique`, `reserved_prefixes_match_base`
   (both in `crates/palette-base/src/lib.rs`), `prefixes_unique_builtin_base_kaihuman` and the
   `query_json_unchanged` golden in `crates/magic-palette/src/query.rs` if they list modes.
6. **Unit tests** beside the code (`#[cfg(test)] mod tests`), driving the mode with
   `Sink::pair(id, mode_id)`.
7. **Run**: `cargo nextest run -p palette-base`, `cargo nextest run -p palette-core`,
   `cargo nextest run -p magic-palette -E 'not test(/e2e/)'`; then `pnpm run ci`. Try it:
   `cargo run -p magic-palette -- query --mode <p> <text>`.
8. **Never** rename a mode id (recents, pins and usage are keyed by it). palette-base is linked by
   `magic-palette` only, never by `magic` or `palette-kaihuman`.

## Template (compiles as `crates/palette-base/src/dice.rs`)

```rust
//! `>r 2d6`-style example: one row per roll, Enter copies, an action re-rolls.
use palette_core::modes::{ActionReq, Ctx, Mode, ModeMeta, Query, Sink};
use palette_core::proto::{Effect, Item, ItemAction};

pub struct Dice {
    meta: ModeMeta,
}

pub fn new(ctx: Ctx) -> Box<dyn Mode> {
    Box::new(Dice { meta: ctx.meta })
}

fn row(text: &str) -> Item {
    let sides: u32 = text.trim().trim_start_matches('d').parse().unwrap_or(6).max(1);
    let n = (std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos())
        % sides)
        + 1;
    Item {
        subtitle: Some(format!("d{sides}")),
        score: Some(0.0), // keep this order; no host fuzzy ranking
        ephemeral: true,  // a roll is not worth a recents entry
        actions: vec![ItemAction {
            id: "copy".into(),
            title: "Copy".into(),
            key: Some("ctrl+c".into()),
            ..ItemAction::default()
        }],
        ..Item::new(format!("roll:{n}"), n.to_string())
    }
}

impl Mode for Dice {
    fn meta(&self) -> &ModeMeta {
        &self.meta
    }

    fn query(&mut self, q: &Query, sink: Sink) {
        sink.items(vec![row(&q.text)]);
    }

    fn action(&mut self, a: &ActionReq, sink: Sink) {
        let Some(n) = a.item.as_deref().and_then(|i| i.strip_prefix("roll:")) else {
            sink.error("unknown item");
            return;
        };
        sink.effect(Effect::Copy {
            text: n.to_string(),
            keep: false,
            secret: false,
        });
        sink.done(None); // no toast: the palette hides
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use palette_core::modes::{Answer, meta};
    use palette_core::proto::PluginMsg;

    #[test]
    fn roll_then_copy() {
        let mut m = Dice { meta: meta("dice", "r", "Dice", "Sides, e.g. d20") };
        let (s, rx) = Sink::pair(1, "dice");
        m.query(&Query { id: 1, text: "d20".into(), submit: false, main: false }, s);
        let Ok(Answer { msg: PluginMsg::Items { items, .. }, .. }) = rx.recv() else { panic!() };
        let id = items[0].id.clone();
        let (s, rx) = Sink::pair(2, "dice");
        m.action(&ActionReq { id: 2, action: "copy".into(), item: Some(id), ..Default::default() }, s);
        let a: Vec<Answer> = rx.try_iter().collect();
        assert!(matches!(&a[0].msg, PluginMsg::Effect { effect: Effect::Copy { .. }, .. }));
        assert!(a.last().unwrap().msg.is_terminal());
    }
}
```

Registration line: `add(meta("dice", "r", "Dice", "Sides, e.g. d20"), dice::new);` (`r` is used by
kaihuman: pick a free letter in a real mode). Simplest real references: `tools.rs` (query only),
`ask.rs` (effects + tests), `system/` (`confirm` on rows), `files.rs` (preview + actions).
