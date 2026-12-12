# palette, round 4 / step 2: evaluation and decisions

Base: `docs/plans/palette-5-study.md` (ids O*, U*, F* are the study's). Round 3 (implementation
plan) builds on this file. No code changed here. Checked against the code on `a88e7dd`.
Visuals belong to `docs/plans/palette-design-plan.md` (read at `0329921`); aligned points: split
preview = list 328 / detail 392 for `preview = true` modes; actions panel max 8 rows, filter at
the bottom, `destructive` actions last after a separator; pointer hover may highlight (`--hov`)
but never moves the selection; choice prompts take digits `1`-`9`, lists take Alt+1..9; the icon
tile shows `Item.icon` or a monogram, real images stay the gated stretch of 6.2.

Hard limits for round 4 (unchanged): 0 wakeups while hidden with no user activity, key → buffer
committed p95 ≤ 8 ms (today 4.9), show → commit warm p95 ≤ 8 ms, idle RSS ≤ 45 MB (today 36.5),
`magic-palette` stripped ≤ 30 MB (today 36: miss, section 8), `magic` ≤ +1 MB over 14.36.

## 1. Spot checks of the study

| claim (study)                                                                                                                                                                       | result                                                                                                                                                                                                                         |
| ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| O1, O3, action panel missing, `View::Detail` plugin-only (plain / md), recents = last 10 without counts, release profile = `lto = "thin"`, `Item.icon` = text glyph (`rows.rs:100`) | all confirmed                                                                                                                                                                                                                  |
| O4 row click wired, O5 preedit drawn                                                                                                                                                | confirmed; `layer_input.rs:543` always sets `ContentPurpose::Normal`                                                                                                                                                           |
| bundled plugin = child `<exe> --plugin <name>`                                                                                                                                      | confirmed (`host/mod.rs` `spawn_spec`); built-ins are in-process `Mode` impls                                                                                                                                                  |
| O7 "teach's git runner takes a ref (check)"                                                                                                                                         | confirmed: `clone_spec(url, dest, git_ref, …)` in `magic/src/cmd/teach/git.rs`                                                                                                                                                 |
| O8 "`toml_edit` already in the tree? (check)"                                                                                                                                       | **stale/no**: in `Cargo.lock` only for other tools; not a dependency of `magic` or `magic-palette`                                                                                                                             |
| O6 "ashpd is a `magic` dep"                                                                                                                                                         | confirmed, optional feature `portal`; not in `magic-palette` (zbus is, via secret-service)                                                                                                                                     |
| U12 "icons need svg/png decoders" (new size)                                                                                                                                        | **wrong**: `image` (png, jpeg, gif, webp) and `usvg` are already linked through `blitz-dom` (feature `svg`) and `anyrender_svg`. Icons add lookup code and RSS, not decoders. The same crates are a size lever if unused (L6). |
| "idle wakeups while hidden: manual strace" (project.md)                                                                                                                             | **stale**: `tests/perf.rs` asserts 0 context switches over 3 s hidden                                                                                                                                                          |
| proto additive changes are safe                                                                                                                                                     | proto structs have no `deny_unknown_fields` → yes. **But** `manifest.rs`, `settings.rs`, `theme.rs`, `registry.rs` do: a new manifest / `palette.toml` key fails on an older binary (section 6.5)                              |
| `magic` uses palette-core modes                                                                                                                                                     | only `modes::reserved_prefixes()` (`plugin_cli.rs:47`); `query` already execs `magic-palette`                                                                                                                                  |
| kaihuman `usage.rs` is tied to kaihuman                                                                                                                                             | **weaker than stated**: 1012 LOC, 2 `use crate` lines, own conf file → cheap to move                                                                                                                                           |
| free single-letter prefixes                                                                                                                                                         | taken: `a k s o t c w` + tools `l e m n i` (core), `b p r g gw f x d q j id u` (kaihuman). Free: `h v y z`                                                                                                                     |
| data-control protocols available                                                                                                                                                    | `wayland-protocols` (staging: ext-data-control) and `wayland-protocols-wlr` are already in the `magic-palette` tree                                                                                                            |

## 2. Answers to the study's questions (section 9)

1. **Packaging: option B, in-process.** New crate `palette-base` (UI-free, depends on
   `palette-core` only), linked into `magic-palette`, modes registered as in-process `Mode`
   impls exactly like today's built-ins. No child process, no JSON hop. Reason: the built-ins
   already run this way inside the key → paint budget; one more child = +5-10 MB RSS and a
   start cost; crash isolation is not needed for our own code. kaihuman stays a child.
2. **All built-in modes leave core except `search` (fallback mechanism), `runner` and help.**
   `magic palette query` keeps nothing without `magic-palette` (it already execs it). Core keeps
   a static `RESERVED_PREFIXES` table for `magic`'s plugin lint; a `palette-base` test asserts it
   equals the base table.
3. **First cut**: accepted with changes, section 3. Marketplace-only: F25 F26 F28.
4. **Clipboard: native event-driven watcher only**; no cliphist reader (second code path, and
   the owner's Omarchy setup does not run cliphist by default `(u)`). Section 6.3.
5. **Calculator: extend own `convert`.** No `fend-core`/`numbat`: own code is tested for parity
   with the original; a crate adds 0.5-2 MB against a missed size budget.
6. **Shared system code: small shared crate `magic-sys` for the hot pure parts** (window list
   parsing, `.desktop` parsing, input-tool detection); everything rare shells out to the tool
   itself (`powerprofilesctl`, `systemctl`, `wpctl`). `magic <cmd> --json` rows (F20) = stretch.
   Reason: windows/apps are queried per keystroke; a `magic` spawn per query costs ms and needs
   `magic` on PATH.
7. **Icons: stretch behind a spike gate**, apps and windows rows only. Section 6.2.
8. **Prefix map and alias format**: section 6.4.
9. **Protocol v1, additive** (new optional fields, new messages and effects gated by new
   `hello.caps`). No v2. Section 6.5.

## 3. Scope

Scored as value (H3 M2 L1) × fit (unlocks others, verifiable on headless sway) ÷ cost.

### 3.1 Must (round 4 scope)

| id      | item                                                                     | cut / shape                                                                                                                                                                     | session |
| ------- | ------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------- |
| —       | `palette-base` crate + mode move + proto/manifest additions (types only) | serial pre-step, lands before the parallel sessions                                                                                                                             | 0       |
| U3      | frecency + "Reset ranking"                                               | section 6.4                                                                                                                                                                     | A       |
| U4      | root search over mode titles, plugin global actions and `main` modes     | one ranking; mode rows open the mode (`>x ` typed for the user)                                                                                                                 | A       |
| U5      | aliases + prefix overrides                                               | `palette.toml`, section 6.4                                                                                                                                                     | A       |
| U6      | fallback commands, user-ordered                                          | default = today's list (parity)                                                                                                                                                 | A       |
| U10     | confirm convention                                                       | `confirm` on item / action → host y/N step (existing `Confirm` prompt kind)                                                                                                     | A       |
| U11     | pins                                                                     | pin / unpin from the action panel; pins lead the empty root list; Alt+1..9 picks row n of the visible list (any list)                                                           | A       |
| U1      | action panel                                                             | section 6.5                                                                                                                                                                     | B       |
| U2 / O2 | preview pane                                                             | section 6.5; emitted by files, clipboard, translate history, apps (kv), calc (steps)                                                                                            | B       |
| U8 / O1 | title / subtitle ellipsis                                                | char budget per column from measured average advance, cached per (text, width)                                                                                                  | B       |
| U16     | pointer in panel / pane                                                  | click; hover highlight only (design plan)                                                                                                                                       | B       |
| U9      | `type_text` effect (type or paste into the previous window)              | section 6.5; reuses `wlinput` detection from `magic-sys`                                                                                                                        | C       |
| F1      | apps                                                                     | `.desktop` scan (cached, dir mtime check on show), actions, terminal apps, uwsm / hyprctl / swaymsg / scope spawn; `main = true`; no icons unless the gate passes               | C       |
| F2      | windows                                                                  | Hyprland + sway: focus, close; "move to workspace" = stretch                                                                                                                    | C       |
| F5      | system                                                                   | lock, suspend, logout, reboot, poweroff (confirm), power profile via `powerprofilesctl`; DND = stretch                                                                          | C       |
| F3      | clipboard history                                                        | text only, native watcher, pin / delete / clear, Enter = paste (`type_text` paste) else copy                                                                                    | D       |
| F4      | calc additions                                                           | percentages, currency (Frankfurter, fetched on demand, cache with date), time zones (jiff zone names + ~30 city aliases), Enter = copy, history                                 | D       |
| F6      | emoji                                                                    | generated table (Unicode emoji-test + CLDR keywords, ≤ 250 KiB), skin tone as children, frecency, Enter = type else copy; replaces the 127-row `symbols.tsv` content, keeps `s` | D       |
| F15     | dev generators (in the calc family)                                      | uuid v4/v7, sha256/md5 of the query, base64, url-encode, jwt decode, json pretty; no new deps (sha2, base64, getrandom are linked)                                              | D       |
| F12     | web / quicklinks                                                         | `[[quicklink]]` in `palette.toml` (`name`, `url` with `{query}`, optional `alias`); ask + tools stay built-in modes of base                                                     | E       |
| F18     | claude                                                                   | `claude_code` + kaihuman `usage` → base group `claude` (section 5)                                                                                                              | E       |
| F7 F8   | files, network                                                           | moved only; files gains preview + "copy path" / "reveal" actions; VPN up/down for network                                                                                       | E       |
| F11     | translate                                                                | moved; key via `secret_set` (O3)                                                                                                                                                | E       |
| O3      | `secret_set`                                                             | keyring `magic-palette/<plugin>`, permission `secrets`, mock in-memory                                                                                                          | E       |
| O5      | `ContentPurpose::Password` on masked steps                               |                                                                                                                                                                                 | E       |
| O7      | `marketplace add --name/--ref`                                           | ref in `palette.toml` + lock                                                                                                                                                    | E       |
| O9      | `query --plugins`                                                        | declarative + bundled; exec only with `--plugins=all`, 5 s timeout                                                                                                              | E       |
| O10     | `[[action]] mode`                                                        |                                                                                                                                                                                 | E       |
| O4 O17  | stale notes in `project.md`, dead `palette-status/` reference            | docs                                                                                                                                                                            | E       |
| O16     | owner checklist `docs/plans/palette-manual-checks.md`                    | one section per new compositor-dependent feature                                                                                                                                | E       |
| O11 O12 | size                                                                     | section 8                                                                                                                                                                       | P       |

### 3.2 Stretch (only after a session's must list is green; each is independent)

| id              | item                                                                       | gate                                                                                             |
| --------------- | -------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------ |
| U12             | icons for apps / windows                                                   | spike in session B, section 6.2                                                                  |
| U13             | dmenu mode `magic palette pick`                                            | session A spare time; socket command + a one-shot list mode                                      |
| U7              | `magic doctor` prints compositor bind lines for `open <id>`                | S, session E                                                                                     |
| U17 U19         | query history on Up at empty input; HUD after hide via `notify`            | S, session A                                                                                     |
| F9 F10          | audio, bluetooth                                                           | as children of `system` rows (no own prefix); fakes for `wpctl` / `bluetoothctl`                 |
| F13             | local snippets (`{{param}}`)                                               | section 5                                                                                        |
| F19             | notes: one "Scratchpad" row → built-in editor on a file                    | S, session E                                                                                     |
| F14 F21 F16 F23 | process kill, ssh hosts; colour pick, screenshot (hide-then-run, after U9) | S each, session C / E                                                                            |
| F20             | magic rows (`eee`, `rr`, sync / backup now, `pp`)                          | needs `--json` on those commands first                                                           |
| O6              | `save_as` portal dialog                                                    | needs ashpd/zbus call in the daemon; own decision in round 5 if size allows                      |
| O8              | comment-preserving `palette.toml` edits                                    | `toml_edit` = new dep in `magic` (+0.3-0.5 MB vs a missed +1 MB budget): only if O12 lands first |
| O15             | inotify for the external editor file                                       | S                                                                                                |

### 3.3 Rejected for round 4

| id                                                              | reason                                                                                                   |
| --------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------- |
| U14 plugin settings UI                                          | M cost, no user yet; `palette.toml` keys suffice                                                         |
| U18 grid view                                                   | new layout in the pooled row document; emoji works as a list                                             |
| F3 images, cliphist reader                                      | RSS (decoded images) and a second code path                                                              |
| F17 github out of kaihuman                                      | needs its own auth (`gh auth token`) and repo context; kaihuman's login owns the token today (section 5) |
| F22 hyprland extras                                             | Hyprland-only and unverifiable here; windows (F2) covers the top use                                     |
| F24 media, F27 timers                                           | low value; timers need a daemon timer (wakeup budget)                                                    |
| F25 F26 F28                                                     | marketplace plugins (passwords must bypass recents/frecency: needs an `ephemeral` item flag first)       |
| O13 O14                                                         | owner / needs the browser extension                                                                      |
| snippet auto-expansion, tiling commands, Raycast-compatible API | not feasible on Wayland / compositor's job / needs a JS runtime                                          |

## 4. Sessions and merge plan

| session           | owns (files)                                                                                                                                                                                                                                                                                                                     | must not touch             |
| ----------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------- |
| 0 (serial, first) | new `crates/palette-base` (move `palette-core/src/modes/*` except `search`, `runner`), `crates/magic-sys` (move `share/wm.rs`, pure parts of `share/wlinput.rs`, `apps/group.rs::parse_desktop`), registration API, all additive proto / manifest / settings **types** from section 6.5 with no behaviour, alias map for old ids | behaviour                  |
| A engine          | `palette-core/src/engine/{frecency,alias,fallback,pins,root}.rs` (new), hooks in `state.rs`, `settings.rs`                                                                                                                                                                                                                       | `magic-palette/src/ui`     |
| B ui              | `magic-palette/src/ui/{panel,preview}.rs` (new), `rows.rs`, `doc.rs`, `list.rs`, `engine/{panel,preview}.rs` (new)                                                                                                                                                                                                               | `engine/rank.rs`, settings |
| C system          | `palette-base/src/{apps,windows,system}/`, `fx/type_text.rs`, daemon effect wiring, mock `bin/` fakes (hyprctl, swaymsg, systemctl, powerprofilesctl, wtype)                                                                                                                                                                     | engine                     |
| D data            | `palette-base/src/{clipboard,emoji,calc}/`, `magic-palette/src/shell/clip_watch.rs`, generator script for the emoji table                                                                                                                                                                                                        | engine                     |
| E items           | `palette-base/src/{claude,files,network,translate,web}/`, `fx/secret.rs`, `palette-kaihuman` manifest + `usage` removal, `magic` CLI flags, docs                                                                                                                                                                                 | engine, ui                 |
| P (serial, last)  | profiles, features, measurements (section 8); `project.md` numbers                                                                                                                                                                                                                                                               | features                   |

`engine/state.rs` (2.3 k LOC) is the hot spot: A and B add their state in new modules and touch
`state.rs` only at call sites (key dispatch, `rebuild`, view selection). Session 0 adds the empty
module files and the call-site seams so A and B edit different lines. C/D/E only add modes behind
the registration API. Every session: fakes in the mock, one sway e2e per user-visible feature
where sway can run it (windows, clipboard via `wl-copy`, type_text via `wtype` into foot).

## 5. kaihuman: what moves, how it keeps working

| part                                                                    | decision                                                                                                                                                                                                                                                                                                                                             |
| ----------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `modes/usage.rs` (Claude usage, `u`)                                    | **moves** to `palette-base` `claude` (with `claude_code`). Conf lookup: `$XDG_CONFIG_HOME/magic/palette/claude-usage.conf`, then the kaihuman path and `$OMARCHY_CLAUDE_USAGE_CONF` as read-only fallbacks; `KAIHUMAN_CLAUDE_API` kept as an alias of a new `MAGIC_PALETTE_CLAUDE_API`. kaihuman's manifest drops the mode; prefix `u` goes to base. |
| `github`, `github-work`, `repos`                                        | **stay** (475 LOC, bound to kaihuman's token and repo config). Later: own plugin.                                                                                                                                                                                                                                                                    |
| `commands` (`x`), `prompts` (`p`)                                       | **stay**. Stretch F13: the pure `{{param}}` template parser moves to `palette-core::template` (no deps); kaihuman and a base `snippets` mode (local `$XDG_CONFIG_HOME/magic/palette/snippets/*.md`, same file format) both use it. kaihuman must not depend on `palette-base` (it is also linked into `kh`).                                         |
| braindump editor                                                        | **stays**; the generic editor is already `palette-edit`. Stretch F19 is a separate local row.                                                                                                                                                                                                                                                        |
| engines / assistants / tools contribute                                 | unchanged: the `Contribute` registry stays in core; base `ask` / `tools` read it.                                                                                                                                                                                                                                                                    |
| bookmarks, capture, ideas, business, files, actions, login, native host | stay.                                                                                                                                                                                                                                                                                                                                                |

Keeps working because: still `runtime = "bundled"` child (`magic-palette --plugin kaihuman`), same
proto v1, same paths and keyring entries. Compatibility shims: (1) the engine's id alias map
(session 0) maps `kaihuman.usage` → `usage` for recents, `open kaihuman.usage` and mock scripts;
(2) moved built-ins **keep their plain mode ids** (`symbols`, `files`, `convert`, `translate`,
`wifi`, `claude_code`, `ask`, `tools`), so `recents.json`, help, tests and screenshots need no
migration. Base is one trusted unit: no consent prompt, no lock entry, not listed as a
marketplace plugin; `palette.toml` `[base] disable = ["wifi", …]` removes modes (and their
prefixes) at registration. Existing kaihuman tests stay the parity check; the `usage` tests move
with the file.

## 6. Architecture decisions

### 6.1 Crates and process model

```text
magic ──► palette-core (proto, manifest, engine, host, fx, search/runner, RESERVED_PREFIXES)
  └────► magic-sys (pure: wm, desktop entries, input-tool detection)         ◄── palette-base
magic-palette ──► palette-core, palette-base, palette-edit, palette-kaihuman
kh ──► palette-kaihuman ──► palette-core
```

- `palette-base`: `pub fn register(reg: &mut Registry, paths: &Paths, cfg: &BaseCfg)`; one module
  per mode group; each mode states its cold cost in a doc comment and scans nothing before its
  first query (apps: scan on the first show after start, on a worker thread, cached in memory;
  re-scan only when an applications dir mtime changed, checked on show, never on a timer).
- One daemon process + the kaihuman child (unchanged). Blocking work (CLI shell-outs, HTTP, file
  reads) runs on worker threads through the existing `Sink`; the UI thread never waits.
- `magic` gains only `magic-sys` (code it already contains) and loses nothing it uses.
- New crates come from the `rust-tool` piece (`add-piece`), not hand-made configs.

### 6.2 Icons (stretch, gated)

- Scope: apps and windows rows only; every other row keeps the text glyph.
- No new dependency: decode with the already linked `image` (PNG) and `usvg` path; own lookup
  (~300 LOC: `Icon=` → `index.theme` + `Inherits` + hicolor + `/usr/share/pixmaps`, PNG preferred,
  size nearest to 32 × scale). Lookup result cached in `$XDG_CACHE_HOME/magic/palette/icons.json`
  (name → path, theme mtime), decoded bitmaps in an LRU of 64 (≤ 1.1 MB at 64 px RGBA).
- Proto: `Item.image: { name? , path? }` (additive; cap `row_images`); `Item.icon` stays a glyph
  and is the fallback.
- Gate (session B, half a day): one decoded 64 px image per visible row through Blitz must keep
  key → commit p95 ≤ 8 ms and add ≤ 2 MB RSS, and lever L6 (dropping the `svg` features) must not
  be needed for the 30 MB budget. If any fails: PNG-only, or defer icons to round 5.
- Decode happens off the UI thread; a row paints its glyph first and the image on the next frame.

### 6.3 Clipboard history vs the idle budget

- Watcher lives in the SCTK layer shell loop (`shell/clip_watch.rs`): bind `ext-data-control-v1`,
  else `wlr-data-control-v1`; neither (Mutter, winit shell) = the mode shows one "not supported on
  this compositor" row. No polling, no timer: the daemon wakes only on a `selection` event, i.e.
  when the user copies.
- Per event: accept `text/plain;charset=utf-8` / `text/plain` / `UTF8_STRING` only; skip offers
  carrying `x-kde-passwordManagerHint` = `secret`, skip the palette's own copies marked secret
  (effect `copy` gains `secret: bool`, additive); read the pipe as a calloop fd source, stop at
  64 KiB + 1 (larger = dropped), 500 ms deadline armed only while a read is open.
- Store: `$XDG_STATE_HOME/magic/palette/clipboard.jsonl`, 0600, one appended line per entry (one
  small write per copy, no flush timer), compacted on daemon start and on "clear"; dedupe by
  sha256 (move to front); cap 200 entries, expiry 7 days applied on load and on show; pinned
  entries exempt. RSS bound: 200 × 64 KiB worst case = 12.8 MB → keep only the first 4 KiB of
  each entry in memory and read the rest from the file on paste (bound ≈ 0.8 MB).
- Config `[clipboard] history = true|false` (default true), `max`, `days`, `ignore_apps` is not
  possible (data-control has no source app): stated in the docs. `false` = the global is never
  bound.
- Perf test: hidden, no copies → 0 wakeups (existing assert, unchanged); new: N `wl-copy` calls →
  history has N entries and the per-event CPU stays < 2 ms; RSS after 200 max-size entries.
- Never stored in recents / frecency by content: clipboard rows use ids = hash, titles are not
  written to `recents.json` (new `Item.ephemeral: bool`, additive: no recents, no frecency, no log).

### 6.4 Frecency, aliases, pins, fallback, prefixes: storage and rules

| data                                                                                    | where                                                                                                            | why there                                |
| --------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------- | ---------------------------------------- |
| aliases, prefix overrides, fallback order, quicklinks, base disable, clipboard switches | `palette.toml` (config, user-written)                                                                            | intent; survives state resets            |
| frecency, pins                                                                          | `$XDG_STATE_HOME/magic/palette/usage.json` (`{v:1, items:{"<mode>\x1f<item>":[score,last_day]}, pins:[Recent]}`) | learned; "Reset ranking" deletes `items` |
| recents                                                                                 | `recents.json` unchanged                                                                                         | parity                                   |
| clipboard                                                                               | `clipboard.jsonl` (6.3)                                                                                          |                                          |

- Frecency: on choose `score = score × 0.5^(Δdays/14) + 1`. Rank: a bounded bonus
  `min(1 tier-width − ε, k·log2(1 + score))` inside a match tier of `rank.rs`; it never lifts a
  fuzzy match over a word-prefix match; empty query in a mode = pins, then frecency order, then
  mode order. Rows with plugin `score` keep plugin order unless the mode sets `frecency = true`.
  Cap 2000 keys (lowest decayed score evicted). Written atomically on hide when dirty: no timer.
  Budget: lookup is one hash probe per ranked row; root search over 2 k rows stays ≤ 0.5 ms
  (perf assert).
- Aliases:

  ```toml
  [alias]
  ff = "apps:firefox.desktop" # item: exact alias match = first row of the root search
  cb = "clipboard" # mode: typed like a prefix (`>cb `)
  gh = "https://github.com/search?q={query}" # quicklink
  
  [prefix]
  wifi = "wf" # override; "" removes the prefix
  
  [fallback]
  order = ["search:google", "ask", "translate", "files", "run"]
  ```

  A user alias / prefix that clashes with a manifest prefix wins; one stderr problem line names
  the loser (same style as theme problems). Absent `[fallback]` = today's behaviour exactly.

- Default prefix map: unchanged core letters (`a k s o t c w`, tools `l e m n i`), kaihuman
  unchanged minus `u`; new: `u` claude usage (base), `v` clipboard, `h` windows, `z` system,
  `y` free. Apps: no prefix (`main = true`, in the root search; `open apps` and aliases reach the
  mode). Audio / bluetooth (stretch): children of `system` rows. Calc also answers `=` at the
  start of the root query. No new two-letter prefix starts with a taken single letter (that makes
  the short prefix wait for disambiguation, see the `bz` fix).

### 6.5 Protocol v1 additions (all optional; old plugins and old hosts unaffected)

| addition                                                                                             | direction     | gate (`hello.caps`) | behaviour                                                                                                                                                                                                         |
| ---------------------------------------------------------------------------------------------------- | ------------- | ------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `ItemAction.confirm: string`, `.destructive: bool`; `Item.confirm`                                   | plugin → host | `confirm`           | host runs a y/N step before sending `action`; without the cap plugins keep their own prompts                                                                                                                      |
| `Item.preview: bool`                                                                                 | plugin → host | `preview`           | row can be previewed                                                                                                                                                                                              |
| `HostMsg::Preview { id, mode, item }`                                                                | host → plugin | `preview`           | sent 80 ms after the selection settles; superseded requests get the existing `cancel`                                                                                                                             |
| `PluginMsg::Preview { id, item, title?, format, text, kv? }`                                         | plugin → host | `preview`           | terminal for that id; `format` = `plain` / `md` / `kv`; text cut at 64 KiB; a late or mismatching `item` is dropped                                                                                               |
| `Item.ephemeral: bool`, `Item.image`                                                                 | plugin → host | — / `row_images`    | 6.3 / 6.2                                                                                                                                                                                                         |
| `Effect::TypeText { text, how: "type" \| "paste" }`                                                  | plugin → host | `type_text`         | host hides, waits for the surface unmap + 60 ms, then `wtype` / `ydotool` (paste = copy + Ctrl+V; `Shift+Insert` for terminals is a config key); cap only announced when a tool is usable; no tool = copy + toast |
| `Effect::Copy.secret: bool`                                                                          | plugin → host | —                   | 6.3                                                                                                                                                                                                               |
| `secret_set` implemented                                                                             |               | `secrets` (exists)  | O3                                                                                                                                                                                                                |
| manifest schema 1: `[[action]] mode`, `[[mode]] preview`, `[[mode]] frecency`, `[permissions] input` | —             | —                   | `input` is shown in the install consent; `type_text` without it = effect error                                                                                                                                    |

- **Action panel** (no round trip, so it cannot affect key → paint): Ctrl+K opens it for the
  selected row; content = `Item.actions` in plugin order (first = Enter, second = Ctrl+Enter),
  then host actions: Copy / Open URL / Copy URL (when `copy` / `url` exist), Pin / Unpin, Reset
  ranking (root only). Typing filters; Enter runs; Esc closes only the panel; `key` shortcuts are
  shown and work with the panel closed (as today). Rows without any action still get the host
  actions. Choosing sends the existing `action { action, item }`. Engine state in
  `engine/panel.rs`; the model gains `UiModel.panel: Option<PanelView>`.
- **Preview pane**: shown for modes with `preview = true` (the column is reserved for the whole
  mode, so the list does not jump per row); content from an inline answer of the mode's own
  `Mode::preview` (built-ins) or the `Preview` exchange; a stale pane keeps the previous text
  dimmed until the answer arrives (design plan decides the look); the list never waits for it.
  `View::Detail` (full view) stays as is. Toggle key and narrow-panel fallback (pane hidden under
  a width threshold): design plan decides, default = visible.
- **Compatibility**: proto structs ignore unknown fields (checked). Manifest and settings structs
  use `deny_unknown_fields` and the manifest has no minimum-version key: session 0 adds
  `min_palette = "<version>"` and, for older binaries that fail on it, the parse error text is
  the only signal (acceptable: `magic` and `magic-palette` ship together; noted in the docs).
- Security: `type_text` and clipboard read are host-side only; plugins never receive clipboard
  history (it is a base mode, not an effect). Marketplace plugins asking for `input` get the
  consent line "can type into other windows".

## 7. Budgets per feature (asserted in `tests/perf.rs`, session that adds it)

| feature                | budget                                                                                                    |
| ---------------------- | --------------------------------------------------------------------------------------------------------- |
| root search (U4)       | ≤ 0.5 ms for 2 k rows incl. frecency bonus                                                                |
| apps                   | cold scan ≤ 30 ms / 300 entries off-thread; warm query ≤ 0.3 ms; RSS ≤ +1 MB                              |
| action panel, ellipsis | open → commit p95 ≤ 8 ms; 9 long rows key → commit p95 ≤ 8 ms (cache hit)                                 |
| preview                | key → commit unchanged with a 200 ms-late preview answer (mock `latency`)                                 |
| clipboard              | 6.3; idle RSS ≤ +1 MB with a full history                                                                 |
| emoji                  | table ≤ 250 KiB in the binary; query ≤ 0.5 ms over ~1.9 k rows                                            |
| hidden / idle          | 0 wakeups (existing assert) with clipboard history on and no copies; idle RSS ≤ 45 MB with all base modes |

## 8. Size and perf levers for the final round (session P)

Baseline first: `cargo bloat --release -p magic-palette --crates` and `-n 50`, stripped size, the
perf table. Estimates are from typical results on stylo/servo-sized trees, **not measured here**.
Every lever is re-measured against section 7 before it is kept; apply in this order.

| #   | lever                                                                                                                                                                                                                 | est. saving (of 36 MB stripped) | risk                                                                                                                                                                                                                                         |
| --- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| L1  | `strip = "symbols"` in the release profile (today the archive step strips)                                                                                                                                            | 0 (makes 36 the build output)   | none                                                                                                                                                                                                                                         |
| L2  | `codegen-units = 1` + `lto = "fat"`                                                                                                                                                                                   | 3-5 MB                          | link time and memory (CI runners); none at runtime, usually faster                                                                                                                                                                           |
| L3  | `panic = "abort"`                                                                                                                                                                                                     | 2-3 MB                          | the daemon must not rely on `catch_unwind` (check plugin host, worker threads, editor recovery file: write recovery on a panic hook instead); a panic kills the daemon → `magic palette` auto-restart already exists                         |
| L4  | `opt-level = "s"` for cold, big crates via `[profile.release.package.*]`: `stylo`, `selectors`, `cssparser`, `html5ever`, `markup5ever`, `xml5ever`, `usvg`, `image*`, `zbus*`, `regex-*`, `rustls`, `toml*`, `icu_*` | 4-6 MB                          | style recalculation slows (stylo): keep `vello_cpu`, `vello_common`, `parley*`, `harfrust`, `skrifa`, `taffy`, `blitz-paint`, `nucleo-matcher` at 3; verify key → commit p95; `"z"` for the same list (+0.5-1 MB, slower) only if still > 30 |
| L6  | drop `svg` from `blitz-dom` / `blitz-paint` (removes `usvg`, `anyrender_svg`, `fontdb`, `roxmltree`, `resvg` parts)                                                                                                   | 1.5-2.5 MB                      | only if no `<svg>` is rendered (none in `ui/` today; check `cascivo-blitz`) and icons are PNG-only (6.2)                                                                                                                                     |
| L7  | `image` formats: only `png` (today gif, webp, jpeg come in through blitz-dom defaults)                                                                                                                                | 0.4-0.8 MB                      | needs a feature route through `blitz-dom` (maybe a patch / upstream flag); skip if it needs a fork                                                                                                                                           |
| L8  | fonts: `woff` feature off (system fonts only), check for embedded font data in `cascivo-blitz` / `parley_data`                                                                                                        | 0.2-1 MB                        | theme `font` must resolve through fontconfig; glyph fallback for emoji (colour emoji in Blitz CPU is unverified, check with F6)                                                                                                              |
| L9  | ICU data: `icu_segmenter_data` (line break dictionaries / LSTM), `icu_normalizer_data`, `icu_properties_data` are linked twice in spirit (stylo + parley); check for compiled-data feature trims                      | 1-3 MB                          | segmentation of CJK / Thai text degrades if dictionaries go; acceptable only with a visible fallback                                                                                                                                         |
| L10 | winit backends: X11 (`winit-x11`, `x11rb` ×2 versions, `x11-dl`) off on Linux when the layer shell is the default; winit shell Wayland-only                                                                           | 1-1.5 MB                        | loses the X11 / Xvfb path (tests use it; GNOME on X11): make it a cargo feature `x11`, default on, off in release archives only with the owner's OK                                                                                          |
| L11 | one TLS / HTTP stack: `ureq` + `rustls` + `ring` + `webpki-roots` is single already; check `cargo tree -d` for duplicate majors (seen: `x11rb` 0.13 + 0.14, `aes` 0.8 + 0.9, `zbus_utils`)                            | 0.2-0.6 MB                      | version pins of betas may block unification                                                                                                                                                                                                  |
| L12 | keyring: `secret-service` + `zbus` + `tokio` only for Secret Service → `busctl`/`secret-tool` shell-out or a minimal blocking D-Bus call                                                                              | 1.5-2.5 MB                      | behaviour change in secrets (kaihuman reads entries of the original palette): needs the unverified real-desktop check first; last resort                                                                                                     |
| L13 | `regex` in `palette-kaihuman`: `default-features = false` + only needed unicode tables, or `regex-lite`                                                                                                               | 0.3-0.8 MB                      | unicode classes in kh formats; tests decide                                                                                                                                                                                                  |
| L14 | `magic` (+1.4 vs +1 MB): hand parser for `lock.toml`, share manifest serde types with teach, `RESERVED_PREFIXES` instead of linking `modes` (done by session 0)                                                       | 0.3-0.5 MB of `magic`           | low                                                                                                                                                                                                                                          |

Expected: L2 + L3 + L4 ≈ 9-14 MB → 22-27 MB stripped, inside the budget without touching
features; L6-L13 are reserves. New code in round 4 is estimated at +0.8-1.5 MB (emoji table
0.25, base modes, magic-sys reuse), so the target for session P is ≤ 30 MB **after** the
features. Root `Cargo.toml` is template-owned: session P tries the levers locally, records the
numbers, and the profile change goes through the seed-file route or `docs/OWNER_TODO.md` (the
guard hook asks before template-owned edits; in unattended runs that is a denial).

## 9. Input for round 3

Round 3 turns section 3.1 into tasks per session (section 4): the exact seams of session 0,
test-first lists per task (unit, mock script, sway e2e, perf assert from section 7), the fake
tool scripts, the emoji generator inputs (pinned Unicode version; the data file is committed,
not fetched in CI), the `palette.toml` schema additions with problem-line texts, and the
session P checklist from section 8. Open for round 3 only: the order of U4 vs U3 in session A.
