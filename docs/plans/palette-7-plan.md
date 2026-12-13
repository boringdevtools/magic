# palette, round 4 / step 3: implementation plan

Base: `docs/plans/palette-6-eval.md` (decisions final; ids U*, F*, O*, L* are its), study
`palette-5-study.md`, visuals `palette-design-plan.md` (tasks T0-T11). No code changed here.
Checked against the code on `0a4d3c8`.

Budgets (asserted, never relaxed): key → commit p95 ≤ 8 ms, show → commit warm p95 ≤ 8 ms, 0
wakeups while hidden, idle RSS ≤ 45 MB, `magic-palette` stripped ≤ 30 MB, `magic` stripped ≤
15.36 MB (14.36 pre-palette + 1).

## 1. Lanes, order, models

```text
0 (serial) ──► A engine ─┐
           ├─► B1 engine state for panel/preview ──► B2 ui (after the design session) ─┐
           ├─► C apps, windows, system, type_text ──────────────────────────────────────┤
           ├─► D clipboard, emoji, calc ────────────────────────────────────────────────┼─► P
           └─► E moved modes + open items ──────────────────────────────────────────────┘
```

| lane | model  | why                                             | parallel with      |
| ---- | ------ | ----------------------------------------------- | ------------------ |
| 0    | opus   | seams decide every later conflict               | nobody             |
| A    | opus   | ranking, storage rules, hot path                | B1, C, D, E        |
| B1   | opus   | protocol exchange, timing                       | A, C, D, E         |
| B2   | sonnet | pixels from a fixed spec (design plan T10)      | C, D, E (not T0-9) |
| C    | sonnet | shell-outs behind fakes; `type_text` needs care | A, B, D, E         |
| D    | sonnet | data tables, parsers; watcher = opus subtask    | A, B, C, E         |
| E    | sonnet | mechanical moves, flags, docs                   | A, B, C, D         |
| P    | opus   | measurement, profile trade-offs                 | nobody (last)      |

At most 3 lanes run at once (AGENTS.md): wave 1 = A, C, E; wave 2 = B1, D; then B2; then P.

**Design-session dependency (hard rule).** A design implementation session owns
`crates/magic-palette/src/ui/**`, `crates/palette-core/src/theme.rs`,
`crates/magic-palette/src/theme_live.rs`, `theme_app.rs`, `tests/ui.rs`, `tests/ui/**` and
`docs/screenshots/**` (design T0-T9, T11). Lanes 0, A, B1, C, D, E, P do not edit those paths.
B2 starts only when design T9 is on the branch (check: `git log --grep 'T9'` or the plan's task
marks) and then owns design T10. Consequence: no lane before B2 adds a field to `UiModel`, `Row`
or `Snapshot` (struct literals in the owned tests would break); new engine state is read through
`Engine` accessors until B2.

Rules for every lane: test first; commits `feat:` / `fix:` / `docs:` on the lane's files only;
`git fetch` + merge before each push, no rebase; new crates via the `add-piece` skill
(`rust-tool`), then `pnpm install`, `pnpm agents:index`, `node scripts/licenses.mjs`; no new
dependency without a line in section 9; fakes go in the mock `bin/` dir; a hook `ask` on a
template-owned file = stop and use the route named here.

Acceptance block (run by every lane on its touched crates, output pasted in the PR comment):

```bash
cargo fmt -p <crate> --check && cargo clippy -p <crate> --all-targets -- -D warnings
cargo nextest run -p <crate>                       # palette-core, palette-base, magic-sys, magic
CI=true bash scripts/palette-deps.sh && cargo nextest run -p magic-palette
cargo nextest run -p magic-palette -E 'test(/e2e/)'            # sway; missing tools = skip
cargo test --release -p magic-palette --test perf -- --ignored --nocapture
cargo test --release -p palette-core --test perf -- --ignored --nocapture
pnpm run ci
```

## 2. Lane 0: crate move and seams (serial)

Owns: new `crates/palette-base/**`, new `crates/magic-sys/**`, `crates/palette-core/src/{modes,
proto,engine,host,manifest.rs,settings.rs,lib.rs}`, `crates/magic/src/cmd/{share,apps,palette}`
(import lines only), `crates/magic-palette/src/{app.rs,query.rs,daemon.rs,mock/**}` (import and
registration lines only), `crates/palette-kaihuman/src/plugin.rs` (nothing else). Behaviour must
not change: every existing test passes unmodified except moved paths.

Tasks:

1. **magic-sys** (pure, no deps beyond `serde_json`): move `share/wm.rs`, the pure parts of
   `share/wlinput.rs` (`tools_reason`, `commands`, `HyprSyntax`, socket candidates; the
   `UnixDatagram` probe stays in `magic`), `apps/group.rs::parse_desktop`. `magic` keeps
   `pub use magic_sys::wm` shims so call sites do not change. Tests move with the code; new
   `wm_reexport_compiles` in `magic`; `cargo tree -p magic-sys -e normal` lists `serde_json` only
   (checked by hand, pasted in the commit message).
2. **palette-base skeleton**: `pub fn register(reg: &mut Registry, paths: &Paths, cfg: &BaseCfg)`
   and `pub const PREFIXES: &[(&str, &str)]`; move `palette-core/src/modes/{wifi,tools,convert,
   symbols,files,ask,translate,claude_code}` unchanged (mode ids kept). Core keeps `modes/mod.rs`
   (trait, `Sink`, `Stub`), `search.rs`, `runner.rs`, help, and a static
   `pub const RESERVED_PREFIXES`. `magic` `plugin_cli.rs:47` switches to the const. Tests:
   `reserved_prefixes_match_base` (palette-base), `registry_lists_every_builtin` and
   `prefixes_unique` move to palette-base, `query_json_unchanged` (golden of
   `magic-palette query --json` for 6 fixed queries, recorded before the move).
3. **`[base] disable`** in `settings.rs` (parsed, applied in `register`): test
   `base_disable_removes_mode_and_prefix`.
4. **Id alias map** `engine/idmap.rs`: `kaihuman.usage` → `usage` for recents, `open`, mock
   scripts. Test `idmap_rewrites_recents_and_open` (no user yet; used by E).
5. **Proto / manifest / settings types, no behaviour** (section 3 shapes): serde fields with
   `default` + `skip_serializing_if`, `CAPS_OPTIONAL` list (not announced yet), manifest keys,
   `min_palette`. Tests: `proto_additions_roundtrip` (each JSON line of section 3 parses and
   re-serialises byte-equal), `old_lines_still_parse` (existing fixtures), `manifest_new_keys`,
   `settings_new_tables` (section 4), `effect_perm_type_text_needs_input`.
6. **`Mode::preview(&mut self, item: &str, sink: Sink)`** default = `sink.done()`; `Sink::preview`.
7. **Seams in `engine/state.rs`** (frozen afterwards; a later need = one-line request to the
   parent session). Two new files hold `impl Engine` blocks with empty bodies:
   `engine/seam_a.rs` (lane A) and `engine/seam_b.rs` (lane B). Call sites added by lane 0:

   | call site in `state.rs`           | hook (file)                                                |
   | --------------------------------- | ---------------------------------------------------------- |
   | `command()` first line            | `b_key(&mut self, c) -> Option<bool>` (panel eats keys)    |
   | `command()` unknown-key arm       | `a_key(c) -> Option<bool>` (Alt+1..9, pin key)             |
   | `on_text()` before prefix parsing | `a_rewrite(text) -> Option<Rewrite>` (aliases, `=`)        |
   | `item_entries()` per entry        | `a_bonus(mode, &Item) -> f32`                              |
   | `rebuild_main()` empty query      | `a_root_empty(&mut Vec<Entry>)` (pins, frecency order)     |
   | `rebuild_main()` with query       | `a_root_rows(query, &mut Vec<Entry>)` (modes, actions)     |
   | `rebuild_main()` fallback section | `a_fallback(query) -> Option<Vec<Entry>>` (`None` = today) |
   | `choose_item()` first line        | `a_confirm(mode, &Item, action) -> bool` (true = wait)     |
   | `choose_item()` after dispatch    | `a_chosen(mode, &Item)`                                    |
   | `hide()`                          | `a_flush()`, `b_reset()`                                   |
   | `highlight_window()` end          | `b_selection_changed()`                                    |
   | `apply()` `PluginMsg::Preview`    | `b_preview_answer(id, msg)`                                |
   | `next_deadline()` / `poll_at()`   | `b_deadline()`, `b_poll(now)`                              |

   Empty modules created: `engine/{frecency,alias,fallback,pins,root}.rs` (A),
   `engine/{panel,preview}.rs` (B), `palette-core/src/template.rs` is not created (stretch).
   Test: `seams_are_noops` = the full `state_tests.rs` suite unchanged + perf below.

Acceptance: block of section 1; `perf_list_key_to_pixels_at_{1,2}`, `perf_toggle_and_idle_rss`
within ± 5 % of the numbers recorded before task 1 (paste both); `perf_binary_size` printed (no
target yet). Docs: `crates/palette-base/AGENTS.md`, `crates/magic-sys/AGENTS.md`, crate graph in
`project.md`. Unverified: none new.

**Lane 0 result (done; deviations, read before starting a wave-1 lane).**

- Registry: `palette_core::modes::Registry` (`new()` = `search` first, `runner` last; `add(meta,
  ctor)`, `metas()` without construction, `build(paths, links)`); `modes::meta(id, prefix,
  title, placeholder)` builds a default `ModeMeta`. `palette_base::register(reg, paths,
  &settings.base)`, `palette_base::problems(&BaseCfg)` (the `base.disable` problem line, printed
  by `app.rs`), `palette_base::metas()` (tests). `builtins()` / `builtin_metas()` are gone.
  `reserved_prefixes()` stays as a wrapper over the const.
- `[base]` and the other section 4 tables are `Settings` fields `alias`, `prefix`, `fallback`
  (`FallbackCfg.order: Option<Vec>`), `quicklinks` (`[[quicklink]]`), `base` (`BaseCfg`),
  `clipboard` (`ClipboardCfg`, all `Option`), `input` (`InputCfg.paste_key: Option<String>`, a
  string so a bad value is a problem line). No validation yet (lanes A, C, D, E own it).
- Wire: effects stay in the v1 flat encoding (`{"type":"effect","rid":"r1","do":"type_text",
  "text":"😀","how":"type"}`), not the nested `"effect":{}` of section 3. Types:
  `Effect::TypeText { text, how: TypeHow }`, `Effect::Copy { .., secret }`, `Perm::Input`,
  `HostMsg::Preview { id, mode, item }`, `PluginMsg::Preview { id, item, title, format:
  PreviewFormat, text, kv }` (terminal, has an id), `Item.{confirm, preview, ephemeral, image:
  ItemImage}`, `ItemAction.{confirm, destructive}` (now `Default`), `CAP_{CONFIRM, PREVIEW,
  TYPE_TEXT, ROW_IMAGES}`, `CAPS_OPTIONAL`, `MAX_PREVIEW`; manifest `min_palette`,
  `ModeDecl.{preview, frecency}`, `ActionDecl.mode`, `Permissions.input`. Nothing announces or
  acts on them: `type_text` gets the daemon's existing `type_text is not available yet` effect
  error until lane C.
- Seams: `engine/seam_a.rs`, `seam_b.rs` are child modules of `state.rs` (`#[path]`), so they see
  the private fields, `Entry` and `Target`; lane state goes in `seam_a::AState` / `seam_b::BState`
  (fields `Engine.a` / `Engine.b`). Hook signatures as in the table, with these details:
  `a_rewrite(&self, text) -> Option<Rewrite { text }>` (cursor to the end; root only);
  `a_bonus` is called per item before ranking and passed to the new
  `Ranker::rank_bonus(items, query, &bonus)` (lane A owns `rank.rs`; bonus ignored until then);
  `a_root_empty` rows lead the root (before Recent), `a_root_rows` follow Recent; `a_fallback`
  replaces the `search` slot + offers (`convert` stays before it); `a_key` runs in the
  `Command::Shortcut` arm only when no item action took the key; `a_chosen` runs just before `send_action` (it
  takes the title by value) and on the host-enter path; `a_confirm(mode, &item, "default")` from `choose_item`, `a_confirm(mode, &item, action_id)` +
  `a_chosen` from item-action shortcuts; extra hooks (review): `a_prompt_done(&PromptState) -> bool`
  (last prompt step, before the `action` is sent; `true` = lane A's own confirm prompt handled it),
  `a_prompt_text() -> bool` (text changed inside a prompt: plain digits), `a_recent(&Recent) ->
  bool` (Enter on a global Recent row: record usage, `true` = confirm opened);
  `b_preview_answer(id, msg)` gets every `PluginMsg::Preview` before other handling; `b_poll`
  runs before `pump`; `next_deadline` = min(debounce, `b_deadline`).
- Engine modules created empty: `engine/{alias,fallback,frecency,pins,root,panel,preview}.rs`,
  `engine/idmap.rs` (`canonical`, `rewrite_recent`, `rewrite_open`).
- magic-sys also holds `input.rs` (keysyms, `Button`, `Event`; `commands` needs them) and its own
  small `Error`/`Result`/`Context` (no anyhow). Crates were created by copying the palette-edit
  skeleton: `splice add rust-tool` refused (unrelated owned-file conflict on
  `crates/magic/AGENTS.md`).
- Perf (release, 4 vCPU; "before" on `6141063` ran while other builds loaded the CPU, so
  "after" is lower): key → pixels p95 type @1 1.86 → 1.62 ms, @2 3.41 → 2.98 ms; scroll @2
  3.36 → 2.92 ms; mode switch @2 1.93 → 1.77 ms. `perf_binary_size` 49.7 → 50.0 MB unstripped
  (+0.3: palette-base split, `magic-sys`). `perf_toggle_and_idle_rss` and the e2e tests skipped
  here (no sway/wtype in this container): unverified for lane 0.
- `query_json_unchanged` lives in `magic-palette/src/query.rs` (golden
  `fixtures/query-golden.jsonl`, 6 queries, `UPDATE_GOLDEN=1`).

## 3. Protocol v1 additions (exact shapes; all optional)

```jsonc
// Item (plugin → host); caps: confirm, preview, row_images (ephemeral: none)
{"id":"off","title":"Power off","confirm":"Power off now?","preview":true,"ephemeral":true,
 "image":{"name":"firefox"}}                    // or {"path":"/abs/icon.png"}; stretch U12
// ItemAction
{"id":"rm","title":"Delete","key":"ctrl+d","confirm":"Delete entry?","destructive":true}
// host → plugin, 80 ms after the selection settles (cap preview)
{"type":"preview","id":41,"mode":"files","item":"/home/u/a.md"}
// plugin → host, terminal for id 41; format plain | md | kv; text ≤ 64 KiB (cut by the host)
{"type":"preview","id":41,"item":"/home/u/a.md","title":"a.md","format":"md","text":"# A"}
{"type":"preview","id":42,"item":"firefox.desktop","format":"kv","text":"",
 "kv":[["Exec","firefox %u"],["File","/usr/share/applications/firefox.desktop"]]}
// effects (cap type_text; permission input)
{"type":"effect","rid":"r1","effect":{"do":"type_text","text":"😀","how":"type"}}   // how: type | paste
{"type":"effect","effect":{"do":"copy","text":"hunter2","secret":true}}
// hello.caps gains (only when usable): "confirm","preview","type_text","row_images"
```

Rules: a `preview` answer whose `id` or `item` is not the pending one is dropped; superseded
requests get the existing `{"type":"cancel","id":41}`; `type_text` result = `{"typed":true}` or
`{"typed":false,"copied":true}` (no tool); `type_text` without `[permissions] input` = effect
error `type_text needs permission input`. Manifest schema 1 additions:

```toml
min_palette = "0.3.0" # top level; older binaries fail with the unknown-key parse error
[[mode]]
preview = true # reserve the split column for the whole mode
frecency = true # host may reorder rows that carry `score`
[[action]]
mode = "ideas" # O10: target mode instead of the plugin's first mode
[permissions]
input = true # consent line: "can type into other windows"
```

## 4. `palette.toml` additions and problem lines (lane 0 types, lanes A/D/E behaviour)

```toml
[alias] # A
ff = "apps:firefox.desktop" # item | mode id | URL with {query}
[prefix] # A; "" removes
wifi = "wf"
[fallback] # A; absent = today's order
order = ["search:google", "ask", "translate", "files", "run"]
[[quicklink]] # E
name = "GitHub search"
url = "https://github.com/search?q={query}"
alias = "gh"
[base] # 0
disable = ["wifi"]
[clipboard] # D
history = true
max = 200
days = 7
[input] # C
paste_key = "ctrl+v" # or "shift+insert"
```

Problem lines (stderr, one each, rest applies; same style as theme problems):
`palette.toml: alias "ff": unknown target "apps:nope.desktop"`,
`palette.toml: alias "cb" hides prefix "cb" of mode "kaihuman.bookmarks"`,
`palette.toml: prefix "wf" for "wifi" is also used by "<mode>"; "<mode>" loses it`,
`palette.toml: prefix: unknown mode "x"`, `palette.toml: fallback: unknown entry "foo" (skipped)`,
`palette.toml: quicklink "<name>": url must be http(s) and may contain {query}`,
`palette.toml: base.disable: unknown mode "x"`, `palette.toml: clipboard.max: 1-1000`,
`palette.toml: input.paste_key: "ctrl+v" or "shift+insert"`.

State file `$XDG_STATE_HOME/magic/palette/usage.json`:
`{"v":1,"items":{"apps\u001ffirefox.desktop":[3.25,20800]},"pins":[{"mode":"apps","item":"firefox.desktop","title":"Firefox"}]}`
(`[score, last_day]`, day = days since the epoch; written atomically, 0600).

## 5. Lane A: engine (frecency, root search, aliases, fallbacks, confirm, pins)

Owns: `palette-core/src/engine/{seam_a,frecency,alias,fallback,pins,root}.rs`, `engine/rank.rs`,
`engine/recents.rs`, `settings.rs` (behaviour of `[alias] [prefix] [fallback]`),
`palette-core/tests/perf.rs`. Must not touch: `state.rs`, `seam_b.rs`, `magic-palette/src/ui`.

Order (the eval's open point, decided): frecency store → root search → bonus wiring, so U4 rows
exist before ranking is tuned.

1. **U3 store** `frecency.rs`: `bump`, `decayed(now_day)`, cap 2000, load/save. Tests
   `frecency_decay_halves_in_14_days`, `frecency_evicts_lowest_at_cap`,
   `usage_json_roundtrip_and_bad_file_is_empty`, `ephemeral_items_never_recorded`,
   `flush_only_when_dirty` (hide twice = one write).
2. **U4 root search** `root.rs`: rows for mode titles (choose = text becomes `<prefix> `, or
   `open <id>` for prefix-less modes), plugin global actions, `main` modes; one ranking. Tests
   `root_lists_modes_and_actions`, `root_mode_row_types_prefix`, `root_prefers_word_prefix`;
   perf `perf_root_2k_rows` ≤ 0.5 ms (palette-core `tests/perf.rs`).
3. **U3 bonus** in `rank.rs`: `min(tier − ε, k·log2(1 + score))`. Tests
   `bonus_never_crosses_a_tier`, `plugin_score_order_kept_without_frecency_flag`,
   `empty_query_orders_pins_frecency_mode`; "Reset ranking" = host action id `host.reset_ranking`
   (panel shows it in lane B; here `reset_clears_items_keeps_pins`).
4. **U5 aliases + prefix overrides** `alias.rs`: tests `alias_item_is_first_root_row`,
   `alias_mode_acts_as_prefix`, `alias_url_fills_query`, `prefix_override_and_removal`,
   `alias_clash_problem_line` (texts of section 4), `two_letter_alias_does_not_delay_short_prefix`.
5. **U6 fallbacks** `fallback.rs`: `fallback_default_equals_today` (golden of the current
   section for 5 queries, recorded first), `fallback_user_order`, `fallback_unknown_skipped`.
6. **U10 confirm**: `a_confirm` opens the existing `Confirm` prompt kind when `Item.confirm` or
   the chosen `ItemAction.confirm` is set; cap `confirm` announced. Tests
   `confirm_yes_sends_action`, `confirm_no_sends_nothing`, `no_cap_no_host_prompt`.
7. **U11 pins + Alt+1..9** `pins.rs`: `pin_unpin_roundtrip`, `pins_lead_empty_root`,
   `alt_digit_picks_visible_row`, `prompt_choice_digit_1_to_9` (choice prompts take plain digits).
8. Stretch, in order: U17 history on Up, U13 `magic palette pick`, U19 HUD.

Acceptance: section 1 block; `perf_root_2k_rows`; list perf unchanged. Docs: `project.md`
(storage table, keys), `crates/palette-core/AGENTS.md`, help rows. Unverified: ranking feel on a
real history (owner checklist entry).

**Lane A result (tasks 1-7 done; stretch 8 not started).**

- Code: pure parts in `engine/{frecency,root,alias,fallback,pins}.rs` and `rank.rs`
  (`rank_bonus`, `bonus`, `fuzzy_each`); glue in `seam_a.rs`, tests in `seam_a_tests.rs` (child
  of `seam_a`). `state.rs` / `state_tests.rs` untouched and green.
- Engine API (for the daemon and lane B): `set_usage_file`, `configure(&Settings,
  plugins_loaded) -> Vec<alias::Problem>` (re-run after plugin modes are added; `Problem.plugin`
  = names a plugin id, checked only once plugins are loaded), `set_frecency_modes`, `usage()`,
  `toggle_pin()`, `reset_ranking()` (`pins::RESET_RANKING` = `host.reset_ranking`). `app.rs`
  calls them (usage file `<state>/usage.json`) and announces cap `confirm`.
- Root rows (section `Commands`, after Recent): mode, link-tool and global-action rows are
  synthetic `Target::Item`s (id starts with `\x1f`), run by `a_confirm`: a mode row types
  `>p ` (prefix-less modes are entered directly). Modes/tools only for strong matches (title
  starts with / word prefix, ≤ 6), actions down to substring (the old Actions rule); while
  typing, `a_root_rows` holds `Engine.actions` back so the frozen Actions section stays empty
  (`a_fallback`, always called later, and `a_flush` put them back). Usage keys of root rows:
  `root\x1fmode:<id>`, `root\x1ftool:<p>`, `root\x1faction:<mode>\0<id>` (also bumped by
  Recent replays of actions).
- Bonus: `min(0.999, 0.25·log2(1+s))`; word tiers sort by bonus (stable), fuzzy tier by
  score + 16·bonus; pinned items get the max bonus inside their mode; scored rows only with
  `frecency = true`. `perf_root_2k_rows` 0.23 ms (4 vCPU, loaded); `a_bonus` reads a per-mode
  table rebuilt only when the store, mode or day changes; new
  `perf_key_to_model_with_usage_le_0_45ms` (2000 keys, 20 pins) 0.29-0.31 ms vs 0.25 ms empty
  (own bound; the 0.3 ms budget of the empty case is unchanged).
- Review fixes: `usage.json` gains `asks` (key → `confirm` text, written when an item that asks
  is chosen or pinned) so pins, Recent replays and item aliases still ask; an item alias to an
  item never chosen and not in a main slot opens its mode instead of running blind; ephemeral
  and synthetic rows are taken out of Recent again (`a_chosen`); lane C's reboot / power off /
  log out / window close go through the y/N step (`palette-base/tests/confirm.rs`).
- Aliases: item = exact text at the root → first `Commands` row (title from the mode's main
  slot when listed, else the id); URL = `gh` / `gh text` → row opening the filled URL (mode
  `search`; not recorded); mode = `>cb` rewritten to the mode's prefix, or the mode's own prefix
  when it had none. Deviations: item ids are not validated (only the mode part of
  `apps:nope.desktop`); an alias that a shorter prefix enters first gets the problem line
  `alias "sx" cannot be typed: prefix "s" of mode "symbols" enters first` (prefix parsing is
  frozen); `[prefix]` values must be `[a-z0-9_]`.
- Fallback: entries `search`, `search:<engine>`, mode ids, `run` = `runner`; a `main` mode
  entry is an offer row like the others (its slot is already listed above); prefix-less modes
  get an offer that enters the mode with the text.
- Confirm: `StepKind::Confirm`, word `y` (`y` + Enter runs, Esc = no), title = item or action
  title; works for Enter, action keys and Alt+digit. Pins: `Alt+P` (`pins::PIN_KEY`) on the
  selected item; pins lead the empty root (section `Pinned`); `Alt+1..9` = click on visible row
  n; a plain digit in a choice step picks that choice. `magic palette query` loads no usage and
  no aliases.

## 6. Lane B: UI (actions panel, split preview, ellipsis, pointer)

### B1 (engine half; may start right after lane 0)

Owns: `palette-core/src/engine/{seam_b,panel,preview}.rs`, `palette-core/src/host/child.rs`
(preview exchange only), mock `latency` knob in `magic-palette/src/mock/mod.rs`.

1. **Panel state** `panel.rs`: `PanelView { title, rows: Vec<PanelRow { id, title, key,
   destructive, host }>, selected, filter }`; content order: item actions (plugin order), host
   actions (Copy, Open URL, Copy URL, Pin / Unpin, Reset ranking at the root), destructive last.
   Accessor `Engine::panel() -> Option<&PanelView>`. Keys: Ctrl+K toggles, typing filters, Enter
   runs (existing `action { action, item }`), Esc closes the panel only. Tests
   `panel_lists_item_then_host_actions`, `panel_destructive_last`, `panel_filter_and_enter`,
   `panel_esc_keeps_palette_open`, `shortcut_keys_work_with_panel_closed`,
   `row_without_actions_gets_host_actions`.
2. **Preview state** `preview.rs`: `PreviewView { item, title, format, text, kv, stale }`;
   `Engine::preview()`; request 80 ms after the selection settles (deadline through
   `b_deadline`, no timer while hidden); built-ins answer through `Mode::preview`. Tests
   `preview_requested_once_after_80ms`, `preview_superseded_sends_cancel`,
   `preview_late_answer_dropped`, `preview_text_cut_at_64k`, `preview_stale_until_answer`,
   `no_preview_cap_no_request`, `hidden_has_no_deadline`.
3. Fixture plugin gains a `preview = true` mode with `latency_ms`; test
   `key_commit_unaffected_by_late_preview` (engine level).

### B2 (UI half; **blocked until design T0-T9 are merged**; then B2 = design T10 + shared items)

Owns after the hand-over: `magic-palette/src/ui/{actions,preview,ellipsis}.rs` (new),
`ui/{doc,rows,list,theme}.rs`, `app.rs` (panel / preview wiring, pointer), `model.rs`
(`UiModel.panel`, `UiModel.preview`, `Row.preview`), `tests/ui.rs`, `docs/screenshots`.

1. Model fields + `Snapshot` (`panel`, `preview`); fix struct literals. Test
   `snapshot_has_panel_and_preview`.
2. **Actions panel visuals** per design spec (300 wide, 8 pooled rows 32 high, filter at the
   bottom, scrim, footer `Close Esc`): `actions_panel_nodes`, `actions_panel_scrolls_after_8`,
   `caret_moves_to_filter`; screenshot `actions.png`.
3. **Split preview** (list 328 / detail 392, divider, stale = dimmed text; pane hidden under 560
   CSS px panel width; no toggle key in this round): `split_reserved_for_whole_mode`,
   `split_rows_hide_hint_label`, `preview_kv_table`; screenshot `split.png`.
4. **U8 ellipsis** `ellipsis.rs` (pure): char budget from measured average advance, cache per
   (text, width), grapheme-safe. `ellipsis_table` (ASCII, CJK, emoji, combining), `cache_hit`;
   if design T0 found `text-overflow` working, keep only the title-attribute-free CSS path and
   skip the cache.
5. **U16 pointer**: click on panel rows and the pane's links; hover sets `--hov` only. Tests
   `hover_never_moves_selection`, `panel_click_runs_action`; sway e2e `e2e_actions_panel`.
6. Perf: `perf_panel_open_at_2` and `perf_long_rows_at_2` (p95 ≤ 8 ms),
   `perf_list_with_late_preview` (200 ms mock latency, p95 unchanged ± 5 %).
7. Stretch gate U12 (half a day, eval 6.2): spike `perf_row_images_spike`; write the result here.

Docs: `crates/magic-palette/AGENTS.md`, design plan T10 marked done, README screenshots.
Unverified: fractional scale, pointer on a real seat, IME preedit inside the filter field.

**Lane B result (B1 + B2 done; deviations).**

- Engine: `panel.rs` (pure rows/filter; host ids `host.copy|open_url|copy_url|pin`, `RESET_RANKING`),
  `preview.rs` (`PreviewView`, `SETTLE` 80 ms, `cut`), glue + tests in `seam_b.rs` /
  `seam_b_tests.rs`. Accessors `Engine::{panel, preview, split, panel_click}`. One new hook:
  `b_insert` in `Engine::insert` (typed text goes to the panel filter). Ctrl+K works in the list
  view only (not prompt/detail); with no rows to offer it toasts `No actions`. While open the
  panel eats every key; a row's own shortcut runs it. Host Copy is offered only when `copy` differs
  from `url`. A row with a `confirm` still asks (lane A `a_confirm`).
- Preview only inside a mode, never in the main search (apps there stay a plain list); `split` =
  mode `preview = true` (new `ModeMeta.preview`, from the manifest) or any listed item with
  `preview`. Supersede = proto `Inflight` keeps one open `preview` per plugin and cancels the older
  id; `ChildMode::preview` sends the host message; the daemon announces cap `preview`.
- Model: `UiModel.{panel, preview, split}` (serde-skipped when empty, query golden unchanged). No
  `Row.preview`: the split is per list (`UiModel.split`). `Row.note` and `first/total` unchanged.
- UI: `ui/actions.rs` (8 pooled rows, 3 keycaps, `dsep` hairline before the first destructive
  row, filter + own caret; the bar caret hides), `ui/preview.rs` (list 328 / pane 392, `kv` table,
  stale = `--dim` text), `ui/ellipsis.rs` (`fit` grapheme-safe, CJK/emoji 2 columns, combining 0;
  advances measured once from hidden spans; `Fit::room` subtracts icon, badge, hint, chevron;
  cache per (text, budget)). Footer: `#fsep` + `#fa` `Actions Ctrl K` after `Close/Back Esc` when
  a row is selected (or at the root); panel open = `Run ↵ · Close Esc`. The 560 px pane cut-off is
  moot (panel fixed at 720). Pointer: motion = `hov` on the row / action under it only; press on a
  panel row = `panel_click`; press on a preview/detail link opens it and hides.
- Tests: engine 14 (`seam_b_tests`, `panel`, `preview`, proto `preview_superseded_sends_cancel`),
  ui 10 in `tests/ui.rs`, app `panel_click_runs_action`, e2e `e2e_actions_panel` (sway, passes
  here). Perf @2 (release, 4 vCPU): panel p95 4.45 ms, long rows (ellipsis) 6.06 ms, split scroll
  with previews at once 4.56 / 200 ms late 4.30 ms; list type/scroll unchanged (3.70 / 3.82).
  `perf_presented_show_and_keys` key → commit p95 9.2 ms fails here **on the base commit
  `5fb2863` too** (one 16-sample outlier; same numbers with and without lane B).
- Screenshots `split.png`, `actions.png` (files mode on seeded `home/notes/*` fixtures); the script
  sets `XDG_DATA_DIRS` to an empty dir so host `.desktop` files stay out. Total 748 KB.
- B2.7 row images spike: not attempted (stretch; time went to the e2e run).

## 7. Lane C: apps, windows, system, `type_text`

Owns: `palette-base/src/{apps,windows,system}/`, `palette-core/src/fx/type_text.rs`,
`magic-palette/src/daemon.rs` + `app.rs` **effect arm only** (one `match` arm, agreed with B2 by
ordering: C lands its arm before B2 starts), mock `bin/` fakes `hyprctl swaymsg systemctl
loginctl powerprofilesctl wtype ydotool uwsm`, `tests/smoke/e2e.rs` additions.

1. **U9 `type_text`** first (D and E depend on it): pure `plan(how, tools, paste_key) ->
   Vec<Argv>` on `magic_sys` detection; host sequence hide → unmap + 60 ms → run; no tool = copy
   - toast; cap only when a tool is usable. Tests `type_plan_wtype`, `type_plan_ydotool_socket`,
     `paste_plan_ctrl_v_and_shift_insert`, `no_tool_copies_and_toasts`,
     `cap_absent_without_tool`, `plugin_without_input_permission_gets_error`; e2e
     `e2e_type_text_into_foot` (wtype → foot → file content).
2. **F1 apps** (`main = true`, no prefix): `.desktop` scan off-thread on the first show, dir
   mtime re-check on show; `NoDisplay`/`Hidden`/`OnlyShowIn` rules; desktop actions as item
   actions; `Terminal=true` through `fx/term`; spawn order uwsm → `hyprctl dispatch exec` →
   `swaymsg exec` → `systemd-run --user --scope` → plain spawn; preview = `kv`. Tests
   `desktop_rules_table`, `exec_field_codes_stripped`, `spawn_argv_per_session` (pure),
   `rescan_only_on_mtime_change`, `apps_cold_cost_doc` (doc comment present); perf
   `perf_apps_cold_300` ≤ 30 ms, `perf_apps_warm_query` ≤ 0.3 ms.
3. **F2 windows** (`h`): Hyprland + sway via `magic_sys::wm`; focus (Enter), close
   (`destructive`, confirm). Tests `windows_rows_from_hyprctl_json`, `windows_rows_from_sway_tree`,
   `focus_argv`, `close_argv`, `other_compositor_one_note_row`; e2e `e2e_windows_focus` (sway +
   2 foot windows).
4. **F5 system** (`z`): lock, suspend, logout, reboot, poweroff (`confirm`), power profile rows
   via `powerprofilesctl`. Tests `system_rows`, `poweroff_has_confirm`, `profile_set_argv`,
   `missing_tool_hides_row`.
5. Stretch: F9/F10 children of system rows, F14, F21, "move to workspace".

Acceptance: section 1 block + the perf names above. Docs: `project.md`, base `AGENTS.md`,
`palette-manual-checks.md` sections (apps launch per session type, windows on Hyprland,
type/paste into GUI + terminal). Unverified: Hyprland (both config syntaxes), uwsm, logout on a
real session, ydotool socket permissions, paste into XWayland apps.

## 8. Lane D: clipboard, emoji, calc

Owns: `palette-base/src/{clipboard,emoji,calc}/` (`convert` moves under `calc`, id `convert`
kept), `magic-palette/src/shell/clip_watch.rs` (new) + one registration line in
`shell/layer.rs`, `scripts/palette-emoji.mjs`, `crates/palette-base/data/`.

1. **Spike (1 h, no merge)**: colour emoji glyphs through Blitz CPU paint in a row title
   (`shot`). Result line goes into section 11. Fallback: monochrome font glyph; rows stay text.
2. **F6 emoji** (`s` kept, id `symbols`): generator inputs committed, not fetched in CI:
   `data/emoji-test-16.0.txt` (unicode.org `emoji/16.0/emoji-test.txt`),
   `data/cldr-46-annotations-en.xml`; output `data/emoji.tsv` (`char\tname\tkeywords\tgroup`,
   fully-qualified only, skin tones as children). Tests `emoji_table_under_250k`,
   `emoji_generated_file_is_current` (script `--check`, skipped without node),
   `emoji_query_ranks_name_over_keyword`, `skin_tones_are_children`, `enter_types_else_copies`,
   `old_symbols_rows_still_found` (the 127 `symbols.tsv` names); perf `perf_emoji_query` ≤ 0.5 ms.
3. **F4 calc**: percentages (`20% of 50`, `50 + 10%`), currency (Frankfurter, on demand, cache
   `$XDG_CACHE_HOME/magic/palette/rates.json` with date, stale note), time zones (jiff names +
   ~30 city aliases), Enter = copy, history (last 20, `calc-history.json`), `=` at the root,
   preview = steps. Tests `percent_table`, `currency_uses_cache_offline`, `currency_bad_json`,
   `tz_city_aliases`, `equals_prefix_at_root`, `calc_history_cap`; fake rates in the mock server.
4. **F15 dev generators**: `uuid`, `uuid7`, `sha256 x`, `md5 x`, `b64 x`, `b64d x`, `url x`,
   `jwt x`, `json x`. Tests `generators_table` (fixed vectors), `jwt_decode_no_verify_note`,
   `no_new_deps` (md5 = own 60-line impl if not linked; check `cargo tree` first).
5. **F3 clipboard** (`v`): store first (pure): `clip_store_dedupe_moves_front`,
   `clip_store_cap_and_expiry`, `clip_store_keeps_4k_in_memory`, `clip_file_is_0600`,
   `pinned_exempt`; then watcher (ext-data-control, else wlr): `offer_mime_choice`,
   `secret_hint_skipped`, `own_secret_copy_skipped`, `read_stops_at_64k_plus_1`,
   `history_false_never_binds`; mode: rows `ephemeral`, preview = full text, actions pin /
   delete / clear (`destructive`), Enter = paste via `type_text` else copy. e2e
   `e2e_clipboard_wl_copy_3` (3 `wl-copy` calls → 3 rows); perf `perf_clip_event_cpu` < 2 ms,
   `perf_idle_rss_full_history` ≤ +1 MB, existing 0-wakeup assert with history on.

Acceptance: section 1 block + perf names. Docs: `project.md`, manual checks (clipboard on
Hyprland, password-manager hint, emoji typing). Unverified: Mutter (expect the note row),
password managers that set no hint, colour emoji fonts, Frankfurter availability.

## 9. Lane E: moved modes and open items

Owns: `palette-base/src/{claude,files,network,translate,web}/`, `palette-core/src/fx/secret.rs`,
`palette-kaihuman/{plugin.toml,src/modes/usage.rs,src/modes/mod.rs,tests/it/usage.rs}`,
`magic-palette/src/shell/layer_input.rs` (O5 line), `magic-palette/src/query.rs`,
`magic/src/cmd/palette/**`, `docs/**` except screenshots and the design plan.

1. **F18 claude**: move `usage.rs` + tests to base `claude` (ids `usage`, `claude_code`, prefix
   `u`); conf lookup order and env alias per eval section 5; idmap entry live. Tests moved +
   `usage_conf_lookup_order`, `kaihuman_manifest_has_no_usage`, `open_kaihuman_usage_still_works`.
2. **O3 `secret_set`** (keyring `magic-palette/<plugin>`, mock in-memory), then **F11
   translate** uses it for the DeepL key (old prompt removed). Tests `secret_set_roundtrip_mock`,
   `secret_set_needs_permission`, `translate_asks_key_via_secret_set`.
3. **O5**: `ContentPurpose::Password` when `Input.masked`. Test `masked_step_sets_password_purpose`
   (pure mapping fn).
4. **F7 files** (preview md/plain ≤ 64 KiB, actions "Copy path", "Reveal") and **F8 network**
   (VPN up/down rows via nmcli fake): `files_preview_cut`, `files_actions`, `vpn_rows_and_argv`.
5. **F12 quicklinks**: `[[quicklink]]` rows in the root search, `{query}` percent-encoded.
   Tests `quicklink_row_and_url`, `quicklink_bad_url_problem`.
6. **O7** `marketplace add --name N --ref R` (ref in `palette.toml` + lock), **O9**
   `query --plugins[=all]` (5 s timeout), **O10** `[[action]] mode`. Tests
   `market_add_name_ref_lock`, `query_plugins_declarative_only`, `query_plugins_all_timeout`,
   `global_action_targets_named_mode`.
7. **Docs**: O4/O17 stale notes in `project.md` (wakeup assert exists, dead `palette-status/`
   reference), new `docs/plans/palette-manual-checks.md` (O16, one section per lane C/D feature;
   lanes append), plugin author notes for section 3 (`crates/palette-core/AGENTS.md`).
8. Stretch: U7 doctor bind lines, F19 scratchpad, F13 snippets (`palette-core::template`).

Acceptance: section 1 block; kaihuman suite green without `usage`. Unverified: real keyring
write, DeepL key flow on a real desktop, marketplace ref on a real host.

## 10. Lane P: size and perf (serial, last)

Owns: `.cargo/config.toml`, `scripts/palette-build.sh`, crate `Cargo.toml` features,
`tests/perf.rs` size asserts, `docs/OWNER_TODO.md`, numbers in `project.md`.

Route for profiles (root `Cargo.toml` is template-owned, class `owned` in `.splice/lock.toml`):
a **custom profile in `.cargo/config.toml`** (local file, already holds profile overrides):

```toml
[profile.palette]
inherits = "release"
strip = "symbols"
lto = "fat"
codegen-units = 1
panic = "abort"
[profile.palette.package.stylo] # one table per crate of lever L4
opt-level = "s"
```

`scripts/palette-build.sh` builds `cargo build --profile palette -p magic-palette` (output
`target/palette/`); `magic` keeps `release` (it uses `catch_unwind` in `cmd/env/edit.rs`). If
cargo rejects a key from config (check in P1), fallback = `CARGO_PROFILE_RELEASE_*` env in the
script; `panic` and per-package tables then go to `docs/OWNER_TODO.md` as a template request.

1. **P1 baseline**: `cargo bloat --release -p magic-palette --crates` and `-n 50`, stripped
   sizes of both binaries, full perf table; commit as `docs/plans/palette-8-size.md`.
2. **P2** L1 + L2; **P3** L3 (first replace `catch_unwind` in `shell/winit.rs:219` with an
   error path, editor recovery on a panic hook; tests `panic_hook_writes_recovery`,
   `daemon_restarts_after_abort` (smoke)); **P4** L4 list from the eval, hot crates stay at 3.
   After each: size + perf rows appended; a lever that breaks a budget is reverted and noted.
3. **P5** reserves only while > 30 MB, in order L6, L10 (feature `x11`, default on), L13, L7,
   L8, L9, L11; L12 only with the owner's OK.
4. **P6 `magic`**: L14 until ≤ 15.36 MB stripped.
5. **P7 asserts**: `perf_binary_size` fails above 30.0 MB (`magic-palette`, profile `palette`)
   and 15.36 MB (`magic`); re-measure every budget of eval section 7 and the headline ones (key
   → paint p95 ≤ 8 ms at @1 and @2, show → commit ≤ 8 ms, 0 wakeups hidden, idle RSS ≤ 45 MB).
6. **P8 owner items**: release archives use `--profile palette` (`magic-release.yml` is
   template-owned → `docs/OWNER_TODO.md`).
7. **P9 cleanup, very last commit**: `git rm -r docs/plans/kh-ref`, remove line 1
   (`docs/plans/kh-ref`) from `.prettierignore`, `pnpm agents:index`, `pnpm format:check`.

Acceptance: section 1 block with `--profile palette` for the perf run; the size table shows
both targets met or names the blocking lever and its owner decision.

## 11. Cross-lane rules, docs, unverified

- Prefixes: `u` usage (E), `v` clipboard (D), `h` windows (C), `z` system (C); apps none; `y`
  free. `reserved_prefixes_match_base` fails for a lane that forgets `RESERVED_PREFIXES`
  (palette-core, lane 0 file: the one allowed cross-lane edit, one line per prefix).
- `palette-base/src/lib.rs` `register` gets one line per lane: append at the end to keep merges
  trivial. `palette-kaihuman` never depends on `palette-base`.
- Mock: every new shell-out has a fake in `fixtures/mock/bin`; `magic palette demo` shows each
  new mode with data.
- New dependencies allowed: none planned. `jiff` zone data, `sha2`, `base64`, `getrandom`,
  `wayland-protocols(-wlr)` are linked already; anything else needs a size line in the PR.
- Docs per lane: `project.md` palette bullets (decisions, deviations, unverified), the crate's
  `AGENTS.md`, `palette-manual-checks.md`, help rows; lane 0 adds the crate graph.
- Unverified after round 4 (carried into `project.md`): everything on real Hyprland, real seat
  and IME, Mutter / X11, uwsm spawn, logout / power on a real session, data-control on
  compositors other than sway, password-manager hints, colour emoji in Blitz, real keyring
  writes, Frankfurter and DeepL endpoints, fractional scale, size estimates of section 10 until
  P1 measures them, `[profile.palette]` keys accepted from cargo config (P1 checks).
- Spike results (filled in by the lanes): D1 colour emoji: not run (no sway/grim in the lane D container; Noto Color Emoji is installed, so the row titles carry the glyphs as plain text and the shot is a manual check); B2.7 row images: not attempted; P1 config
  profile: accepted (`[profile.palette]` + per-package tables in `.cargo/config.toml`), results
  in `docs/plans/palette-8-size.md`.
