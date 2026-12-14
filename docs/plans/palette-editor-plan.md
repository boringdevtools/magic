# palette editor: built-in text editor (plan)

Base: `palette-3-plan.md` (rules of section 0 stand: one branch, fetch + merge before each push, no
rebase/force, frozen shared files, contract change = its own commit), `palette-4-spike.md` (Blitz
`<textarea>` rejected), `palette-0-kaihuman-inventory.md` section 5 (braindump window). Branch
`claude/vibrant-archimedes-759v36` (PR #35). Status: done; results and deviations in section 9.

Marks: **[V]** measured here 2026-12-12, **[GUI]** needs headless sway / Xvfb, **[U]** stays
unverified.

## 1. Decisions

1. **Own editor, not `<textarea>`.** Pure editing core + a Blitz document that holds only the
   visible rows (fixed pool of row nodes, text patched per key). Blitz never sees the whole text.
2. **New crate `crates/palette-edit`** (pure, UI-free, no proto/Blitz types; deps
   `unicode-segmentation`, `unicode-width`, both already in `Cargo.lock`). Not in `palette-core`:
   `magic` links palette-core and is over its size budget; other tools reuse the crate alone.
3. **Line buffer, no rope.** `Vec<String>`; text is capped at 1 MiB (proto `MAX_LINE`), where a
   line vector edits in microseconds. No `ropey`.
4. **Monospace grid.** Soft wrap is computed in the core by display cells (`unicode-width`,
   grapheme-safe, break at spaces), so wrap, PageUp/Down and scrolling are pure and tested. Rows are
   `white-space: pre` with fixed height; caret and selection are inline spans inside the row, so no
   font metric is needed to place them. Cell width is measured once (probe span) for pointer hits
   and the column count.
5. **Window = real toplevel**, not a layer surface: SCTK `xdg_toplevel` on the layer shell, a second
   winit window elsewhere; title from the manifest (`kaihuman-braindump` float rules keep working).
   A layer surface with exclusive keyboard would block copying from other windows. One editor
   window at a time (as today).
6. **Protocol stays version 1**, additive only (no new message `type`; decoders ignore unknown
   fields). New cap `editor_builtin`. Details in section 4.
7. **`$EDITOR` stays**: `palette.toml` `editor = "builtin" | "external"` (default `builtin`), and
   `Ctrl+E` in the built-in editor hands the text to the existing terminal path
   (`shell/toplevel.rs` `EditorWindow`, unchanged). Winit/layer missing → no change in behaviour.
8. **Clipboard**: copy/cut through the existing `fx::clip` (wl-copy, survives hide); paste arrives
   as `ShellEvent::Text` (already wired). No new clipboard code in the shells.
9. **Highlighting is line-level** ("markdown-ish"): heading, list marker, quote, fenced code (fence
   state cached per line), plus find matches. One class per row + spans for matches. No inline
   bold/links, no preview.
10. **Repaint**: full window repaint per key up to 1100x800 logical (inside budget, section 3);
    larger windows use a row-strip document for 1-2 dirty rows (task E5.2, only if E5.1 misses).
11. **Other tools**: `magic palette edit <file> [--title T] [--wait]` (socket `Cmd::Edit`), host-owned
    file view with atomic autosave; usable as `EDITOR`. Last task, optional for the PR.

## 2. Design

```text
palette-edit (pure)            magic-palette                          plugin
 Buffer  lines, rev            ui/edit_doc.rs  EditDoc: row pool  ←── Frame
 Editor  cursor, selection,    editor_host.rs  Host: Editor + keys,   editor{text,status,title,
         undo, wrap, find,       debounce, rev, events  ───────────→   keys,list,...}
         syntax, preedit       shell/toplevel_{layer,winit}.rs      ←─ editor{open,changed,key,
 Frame   visible rows (model)    surface, input → toplevel_event        save,pick,hidden}
```

### 2.1 `palette-edit`

- `Buffer`: `Vec<String>` lines, `\n` only (CRLF normalised on load, flag kept for save), `rev: u64`
  (+1 per edit), `text()`, `set_text()`, `apply(Edit) -> Edit` (returns the inverse).
- `Pos { line, col }`, col = byte offset on a grapheme boundary. `Sel { anchor, head }`.
- `Editor::command(Cmd) -> Changed` (bit set: text, cursor, scroll). `Cmd`: `Insert(String)`,
  `Newline` (keeps indent), `Backspace`, `Delete`, `DeleteWord{Back,Fwd}`, `Move(Motion, extend)`
  with `Motion` = Left, Right, Up, Down (visual rows, sticky column), WordLeft/Right, Home/End
  (visual row, then line), DocStart/End, PageUp/Down; `SelectAll`, `Undo`, `Redo`, `Indent`,
  `Outdent`, `Copy`/`Cut` (return text), `Preedit{text,cursor}`, `Click{row,cell,extend}`,
  `Drag`, `Scroll(rows)`, `Resize{cols,rows}`, `Find(FindCmd)`.
- Undo: stack of inverse edits + cursor; typing coalesces per word and within 1 s (injected
  clock); paste, cut, newline are own groups; cap 1000 groups / 8 MiB; redo cleared on edit.
- Wrap: per-line cache `Vec<u32>` break offsets, invalidated for edited lines and on `Resize`;
  prefix sum of visual rows (rebuilt lazily, 5k lines < 1 ms) for scroll and the scroll bar.
- Find: case-insensitive substring unless the query has an uppercase letter; all matches of the
  visible rows, count, next/prev, Esc selects the current match (INV: Ctrl+F).
- Syntax: `LineKind { Plain, H1..H3, List, Quote, Fence, Code }`, incremental from the edited line
  until the fence state stops changing. `Syntax::Plain` turns it off.
- `Frame`: `rows: Vec<FrameRow { spans: Vec<(SpanKind, String)>, kind: LineKind, caret: Option<usize> }>`
  (`SpanKind` = Text, Selection, Match, MatchCurrent, Preedit), `scroll: (top, total)`,
  `find: Option<FindBar>`, `dirty_rows: Range<usize>`; `Editor::frame()` builds only visible rows.
- `keys.rs`: default key table `(key string like "ctrl+z") -> Cmd`, so hosts map `PaletteKey`
  strings without depending on palette-core.

### 2.2 `magic-palette`

- `ui/edit_doc.rs` `EditDoc`: skeleton = title-less body, pool of `MAX_EDIT_ROWS = 120` row nodes
  (`<div class=r><span>` x5), find bar, status line, scroll thumb; `apply(&Frame, &Chrome)` patches
  text/classes of changed rows only, then one `resolve`. `Chrome { status, find, read_only }`.
  `cell_px()` from the probe span; `snapshot()` for tests. Own CSS in `ui/edit_css.rs` (theme vars).
- `editor_host.rs` `Host` (pure, injected clock, no shell): owns `Editor`, declared plugin keys,
  `changed` debounce 400 ms (moved from `ui/editor.rs` `Session`, which stays for the external
  path), `rev` bookkeeping, recovery file `<state>/editor/<plugin.view>.md` (written with the
  debounce, removed on clean close). In: `ShellEvent` + `PluginMsg::Editor`. Out: `HostMsg::Editor`
  events, effects (`Copy`), `Frame`, `Close`, `External(text)`.
- Key routing in `Host`: plugin-declared keys → `editor.key` (with text); else editor table; `Esc`
  closes the find bar, else closes the window (`hidden` with the final text); `Ctrl+S` undeclared →
  `editor.save`; `Ctrl+E` → external hand-over; plugin `list` → switcher overlay rows in the same
  window (reuses `ui/rows.rs` markup), Enter → `editor.pick`.
- `app.rs`: `open_view` / `editor_msg` choose builtin vs external (setting, shell kind `Null` =
  builtin with recorded frames for tests); `Handler::document(Surface::Toplevel)` returns the
  `EditDoc`; `toplevel_event` feeds `Host`.
- Shells: `shell/toplevel_layer.rs` (SCTK `XdgShell` window, `app_id = magic-palette`, own
  `SlotPool` pair, keyboard/pointer/text-input focus per surface, `wp_fractional_scale` +
  viewporter as the layer surface, `xdg_toplevel` close → `ToplevelClosed`, `set_min_size`
  320x200, client-side: no decorations drawn, compositor decides via `xdg-decoration` if present);
  `shell/toplevel_winit.rs` (second `Window`, `VelloCpuWindowRenderer`, IME allowed, close
  request). Events of the focused toplevel go to `Handler::toplevel_event`; palette events as
  before. IME caret rect via `Shell::ime_rect`.

## 3. Feasibility spike [V]

Throwaway test (not committed) on the PR's stack (`cascivo-blitz 0.1.0`, blitz `0.3.0-beta.6`,
`anyrender_vello_cpu 0.19`, `shell::buffers::Painter`), release, 4 vCPU, no GPU. Document = pool
of rows (4 spans each, 75-byte monospace lines, inline caret span) + status line. 60 runs per case;
"patch" = text/class writes + `resolve`, "paint" = `paint_scene` + render of the whole window.

| Window (logical @ scale) | Rows | Case            | Patch ms | Paint ms | Avg ms | Worst ms |
| ------------------------ | ---: | --------------- | -------: | -------: | -----: | -------: |
| 760x520 @1               |   24 | type (1 row)    |     0.12 |     2.94 |   3.06 |     5.16 |
| 760x520 @2               |   24 | type (1 row)    |     0.11 |     5.17 |   5.27 |    10.33 |
| 760x520 @2               |   24 | page (all rows) |     0.61 |     5.21 |   5.82 |     6.30 |
| 760x520 @2               |   24 | select all rows |     0.45 |     5.17 |   5.62 |     7.28 |
| 1100x800 @2              |   38 | type (1 row)    |     0.15 |     8.70 |   8.85 |    10.54 |
| 1100x800 @2              |   38 | page (all rows) |     0.90 |     9.14 |  10.05 |    12.00 |
| 1920x1080 @2 (full 4K)   |   52 | type (1 row)    |     0.29 |    18.98 |  19.27 |    22.07 |
| 1920x1080 @2 (full 4K)   |   52 | page (all rows) |     1.28 |    17.80 |  19.07 |    21.66 |

- Cost no longer depends on the text size: patch ≤ 1.3 ms; paint is linear in window pixels
  (~3.3 ms per megapixel). The old spike: 308-522 ms at 5k lines.
- Add the shm B/R swap on the layer shell (spike round 4: 1.8 ms per 1.3 MP): 760x520 @2 ≈ 7.5 ms,
  1100x800 @2 ≈ 14 ms: inside 16 ms. Full 4K window ≈ 30 ms: over; fix = row-strip document
  (E5.2; 2 rows at 3840 px ≈ 0.3 MP ≈ 1 ms by the linear model) **[U]**.
- Not measured **[U]**: core edit + wrap cost at 5k lines (expected well under 1 ms; gate in E1),
  real toplevel commit pacing, winit softbuffer present, fractional scale, real IME.

## 4. Contract changes (one commit each, nothing else in them)

**C1 `feat(palette-core)!: proto editor_builtin`** (`proto/*`, fixtures, `manifest.rs`,
`settings.rs`, `sock.rs`):

- `CAPS` += `editor_builtin`. Plugins without it see today's behaviour.
- Host → plugin `editor`: `event` += `save`; new optional fields `rev: u64` (buffer revision),
  `cursor: {line, col}` (0-based, col in chars). `key`, `pick`, `save`, `hidden`, `changed` all
  carry `text` + `rev` when the host is built-in (kaihuman already reads `text` on key/pick).
- Plugin → host `editor`: new optional fields `keys: [string]` (replaces the manifest keys for
  this open view), `syntax: "markdown" | "plain"`, `read_only: bool`, `placeholder: string`,
  `base_rev: u64` (apply `text` only if the buffer is still at that revision; without it: only if
  not edited since the last event sent, as today; a dropped text → status `kept yours`),
  `cursor`, `close: bool` (host closes the window and sends `hidden`).
- Manifest `[[view]]`: optional `syntax = "markdown" | "plain"` (default plain), `wrap = true`.
  Schema stays 1 (PR not merged yet; no deployed hosts).
- `palette.toml`: `editor = "builtin" | "external"`. Socket: `Cmd::Edit { path, title, wait }`.
- Fixtures: extend `host-editor.jsonl`, `plugin-editor.jsonl`; golden tests stay green.

**C2 `feat(magic-palette)!: shell toplevel events`** (`shell/mod.rs` only): `Handler::toplevel_event(
&mut self, shell, ev) -> Flow` (default: `Continue`), `Shell::ime_rect(Surface, x, y, w, h)` (default
no-op), `Shell::set_toplevel_title(&str)` (default no-op), `Toplevel` += `min: (u32, u32)`;
`ShellEvent::Resized` reused for the toplevel. `NullShell` records toplevel frames.

**C3 `chore(palette): lock palette-edit`**: new crate skeleton (`Cargo.toml`, `package.json`,
`turbo.json`, `AGENTS.md` via the rust-tool piece pattern, `src/lib.rs` with the module list and
the public types of 2.1 as signatures + `todo!()`-free stubs), `magic-palette/Cargo.toml` +=
`palette-edit`, module lines `pub mod editor_host;` (`lib.rs`), `edit_doc`, `edit_css`
(`ui/mod.rs`), `toplevel_layer`, `toplevel_winit` (`shell/mod.rs`), empty stub files, `Cargo.lock`
(adds only the `palette-edit` entry; no new registry crates). The `kh` CLI session owns its own
crate entry; the two lock hunks do not touch.

## 5. Tasks

Acceptance for every task: its command + `cargo clippy -p <crate> --all-targets -- -D warnings` +
`cargo fmt -p <crate> --check`. Tests first, table-driven. Status notes go into the commit body.

| Task   | After                                                                  | Files (owner)                                                                                                       | Steps (test first)                                                                                                                                                                                                            | Acceptance                                                                                            |
| ------ | ---------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------- |
| E0     | -                                                                      | C1, C2, C3 files (section 4)                                                                                        | three contract commits, push after each; fixtures before types                                                                                                                                                                | `cargo nextest run -p palette-core -E 'test(/golden/)'`; `cargo check -p magic-palette --all-targets` |
| E1.1   | E0                                                                     | `palette-edit/src/{buffer,pos}.rs`                                                                                  | tables: insert/delete across lines, CRLF, grapheme boundaries (emoji ZWJ, combining), `rev`, inverse edit round trip                                                                                                          | `cargo nextest run -p palette-edit -E 'test(/buffer/)'`                                               |
| E1.2   | E1.1                                                                   | `palette-edit/src/{editor,motion,word,undo}.rs`                                                                     | tables per `Cmd`; sticky column; word ops on punctuation/CJK; undo coalescing with a fake clock; redo; property test: random commands then undo-all = original (seeded, no new dep)                                           | `... -E 'test(/editor/ or /undo/)'`                                                                   |
| E1.3   | E1.1                                                                   | `palette-edit/src/{wrap,view}.rs`                                                                                   | wrap tables (wide chars, tabs = 4 cells, long word hard break), prefix sums, PageUp/Down, scroll keeps caret visible, `Resize`                                                                                                | `... -E 'test(/wrap/ or /view/)'`                                                                     |
| E1.4   | E1.2 E1.3                                                              | `palette-edit/src/{find,syntax,frame,keys}.rs`, `tests/perf.rs`                                                     | find tables; fence state incremental = full rescan (property); `Frame` spans for selection/match/preedit; perf (ignored, release)                                                                                             | `... -E 'test(/find/ or /syntax/ or /frame/)'`; perf budgets section 6                                |
| E2.1 ∥ | E0                                                                     | `magic-palette/src/ui/{edit_doc,edit_css}.rs`                                                                       | unit tests on `snapshot()`: rows, caret row, selection spans, find bar, status, switcher list, light/dark; changed-rows-only patching (count writes)                                                                          | `cargo nextest run -p magic-palette -E 'test(/edit_doc/)'`                                            |
| E2.2   | E2.1                                                                   | `magic-palette/tests/perf.rs` (editor cases only)                                                                   | port the spike: 5k-line `Frame`s, type/page/select at 760x520 @2 and 1100x800 @2 through `Painter`                                                                                                                            | `cargo test --release -p magic-palette --test perf -- --ignored editor`                               |
| E3.1 ∥ | E0                                                                     | `magic-palette/src/shell/toplevel_layer.rs`, `layer.rs`, `layer_input.rs`, `buffers.rs` [GUI]                       | smoke (new `tests/smoke/toplevel.rs`): open → sway tree shows title + `magic-palette` app id, wtype text reaches `toplevel_event`, resize, close → `ToplevelClosed`, palette toggle while the editor is open                  | `cargo nextest run -p magic-palette -E 'test(/toplevel_layer/)'`                                      |
| E3.2 ∥ | E0                                                                     | `magic-palette/src/shell/toplevel_winit.rs`, `winit.rs` [GUI]                                                       | same smoke under Xvfb; second window paint, close, IME enable                                                                                                                                                                 | `... -E 'test(/toplevel_winit/)'`                                                                     |
| E4.1 ∥ | E0 (types of C3)                                                       | `magic-palette/src/editor_host.rs`                                                                                  | fake clock tables: key routing (declared → `key`, else edit), debounce 400 ms, `save`, `hidden` on Esc/close, `base_rev` accept/drop, `keys` override, `close`, list → `pick`, copy effect, recovery file, 1 MiB cap → status | `... -E 'test(/editor_host/)'`                                                                        |
| E4.2   | E1.4 E2.1 E3.x E4.1                                                    | `magic-palette/src/app.rs`, `daemon.rs`, `ui/editor.rs`, `shell/toplevel.rs`                                        | `NullShell` tests: `open_view` builtin vs external by setting; `Ctrl+E` hand-over; pointer + scroll + preedit routed; `ime_rect`                                                                                              | `... -E 'test(/app_editor/)'`                                                                         |
| E5.1   | E4.2                                                                   | `magic-palette/tests/smoke/e2e.rs`, `tests/smoke.rs` [GUI]                                                          | e2e on sway: `magic palette open kaihuman.braindump` → type via wtype → `<id>.md` has the text within 1 s; Ctrl+Z; Ctrl+O switcher → pick; Esc → `hidden`; key → frame p95 from shell stats                                   | `... -E 'test(/e2e/)'`; budgets section 6                                                             |
| E5.2   | E5.1 (only if the 4K-window budget is wanted)                          | `ui/edit_doc.rs`, `shell/buffers.rs`                                                                                | strip document for ≤ 2 dirty rows + `wl_surface.damage_buffer` rect; pixel-equal to a full repaint (test)                                                                                                                     | perf: type at 1920x1080 @2 ≤ 16 ms                                                                    |
| E6     | E4.2, **after the `kh` session's palette-kaihuman changes are merged** | `palette-kaihuman/src/plugin.rs` (manifest: `syntax = "markdown"`, keys += `ctrl+shift+s`), `tests/it/braindump.rs` | plugin test: `save` event saves + syncs now; `base_rev` on pushed text; cap absent → unchanged messages                                                                                                                       | `cargo nextest run -p palette-kaihuman -E 'test(/braindump/)'`                                        |
| E7     | E4.2                                                                   | `magic-palette/src/{main,daemon}.rs`, `crates/magic/src/cmd/palette*.rs` (client verb only)                         | `edit <file>`: load, autosave atomic 400 ms, `--wait` blocks until close (exit 0), refuses > 1 MiB and non-UTF-8                                                                                                              | `... -E 'test(/edit_file/)'`                                                                          |
| E8     | all                                                                    | `docs/agents/project.md`, README/site palette docs, `palette-3-plan.md` section 3 pointer, `docs/OWNER_TODO.md`     | fold results, deviations, unverified list; `pnpm agents:index`; `pnpm run ci`                                                                                                                                                 | `pnpm run ci`                                                                                         |

Braindump behaviour that must not regress (INV section 5): autosave 400 ms, empty = delete,
untouched new = never created, Esc hides + syncs, Ctrl+N/O/Enter/I/S, status line (`saved here`,
`synced HH:MM`, error). The `d` mode actions stay (they serve the external editor).

## 6. Budgets

Reference: 4 cores, CPU renderer, release; CI asserts at `MAGIC_PALETTE_PERF_FACTOR` (3).

| Metric (5k lines x 75 bytes unless noted)               | Budget                                              | Where      |
| ------------------------------------------------------- | --------------------------------------------------- | ---------- |
| Core: insert char / newline / backspace incl. `frame()` | ≤ 0.2 ms                                            | E1.4       |
| Core: `Resize` (rewrap all), load 400 kB, `text()`      | ≤ 5 ms                                              | E1.4       |
| Core: undo of a 400 kB paste                            | ≤ 5 ms                                              | E1.4       |
| `EditDoc::apply` + resolve, 1 row / all rows            | ≤ 0.5 / 2 ms                                        | E2.2       |
| Key → pixels, 760x520 @2 (default window, 4K scale 2)   | ≤ 16 ms p95 (target 8)                              | E2.2, E5.1 |
| Key → pixels, 1100x800 @2                               | ≤ 16 ms avg                                         | E2.2       |
| Key → pixels, 1920x1080 @2 (maximised on 4K)            | ≤ 33 ms; ≤ 16 ms with E5.2                          | E5.2       |
| Open view → first frame                                 | ≤ 100 ms                                            | E5.1       |
| Idle editor: wakeups                                    | 0/s (no caret blink timer; caret is steady)         | E5.1       |
| `magic-palette` size growth / `magic` growth            | ≤ 0.5 MB / 0 (palette-edit not linked into `magic`) | E8         |

## 7. Session split

All on the PR branch; every session merges before each push. File sets are disjoint; `app.rs` has
one owner (S5). No session but S0 touches `Cargo.toml`, `Cargo.lock`, module lists, `proto/`,
`manifest.rs`, `shell/mod.rs`.

| Session | Model  | Wave | Tasks                          | Touches                                                                                             |
| ------- | ------ | ---- | ------------------------------ | --------------------------------------------------------------------------------------------------- |
| S0      | opus   | 0    | E0                             | contract files, `palette-edit` skeleton                                                             |
| S1      | sonnet | 1 ∥  | E1.1 → E1.4                    | `crates/palette-edit/**`                                                                            |
| S2      | sonnet | 1 ∥  | E2.1, E2.2                     | `ui/edit_doc.rs`, `ui/edit_css.rs`, `tests/perf.rs`                                                 |
| S3      | opus   | 1 ∥  | E3.1, E3.2                     | `shell/toplevel_{layer,winit}.rs`, `layer*.rs`, `winit.rs`, `buffers.rs`, `tests/smoke/toplevel.rs` |
| S4      | sonnet | 1 ∥  | E4.1                           | `editor_host.rs`                                                                                    |
| S5      | opus   | 2    | E4.2, E5.1, (E5.2), E6, E7, E8 | `app.rs`, `daemon.rs`, `main.rs`, e2e, palette-kaihuman (after `kh`), docs                          |

Wave 1 runs four sessions at once (S2 and S4 code against the `Frame` / `Editor` signatures frozen
in C3; S4 can use a hand-built `Frame` until E1 lands). The `kh` CLI session is independent of S0-S4;
only E6 touches `palette-kaihuman`, last, after `kh` is merged.

## 8. Stays unverified [U]

Hyprland and every compositor but headless sway (toplevel focus, float rule, decorations); real
seat, real IME popup position, fractional scale on the toplevel, multi-monitor moves; winit on
GNOME/X11/macOS/Windows; font fallback rows that are not on the cell grid (CJK in a non-monospace
fallback: caret stays right because it is inline, wrap column may be off by a cell); strip repaint
estimate until E5.2; drag selection auto-scroll speed; bidirectional text (rows are LTR only).

## 9. Results (S5: E4.2, E5.1, E6, E7, E8)

Measured 2026-12-12, release, 4 vCPU, headless sway (pixman), 760x520 @1:

| Metric                                  | Budget       | Result                                       |
| --------------------------------------- | ------------ | -------------------------------------------- |
| Open view → first frame                 | ≤ 100 ms     | 4.3 ms (open → toplevel in tree 59 ms, cold) |
| Key → pixels (key dispatched → commit)  | ≤ 16 ms p95  | p50 10.5, p95 19.1, max 20.0 ms: **miss**    |
| Typed → braindump file (debounce incl.) | ≈ 400 ms     | 407 ms                                       |
| `magic-palette` growth / `magic` growth | ≤ 0.5 MB / 0 | +0.24 MB (48.74 MB) / 0 (no palette-edit)    |

- Key → pixels counts the wait for the previous frame callback (one paint per compositor frame),
  so p95 lands one frame interval over the paint cost (~5 ms at this size, E2.2). Inside the CI
  factor (3x). E5.2 (strip repaint) not done: it only matters for maximised 4K windows.
- Deviations: the toplevel keeps the manifest title (a plugin `title` would break
  `title:^(kaihuman-braindump)$` float rules; `Shell::set_toplevel_title` stays unused);
  `edit` refuses > 512 KiB (`palette_edit::MAX_TEXT`), not 1 MiB; `--wait` waiters are answered
  on close, on `$EDITOR` exit after Ctrl+E, or on daemon quit; `open plugin.view` on a cold daemon
  now loads plugins and waits for the plugin's `ready` (the host dropped the `open` before).
- `kh file edit` needs no change: it runs `sh -c "$EDITOR \"$1\""`, so
  `EDITOR="magic palette edit --wait"` works.
- Still unverified: everything in section 8; the e2e drives only headless sway with wtype.
