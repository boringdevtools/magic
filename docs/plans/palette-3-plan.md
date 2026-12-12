# palette, round 3: implementation plan

Base: `palette-1-study.md` (R1), `palette-2-eval.md` (R2, decisions stand unless changed here),
`palette-0-kaihuman-inventory.md` (INV), `palette-ref/` (REF: kaihuman TypeScript, port source).
Owner decisions: companion binary `magic-palette` approved; Claude usage (`u`) stays private to the
kaihuman plugin and opt-in; release workflow is human-owned (OWNER_TODO entry + `cargo install --git`
docs only). Result: **one PR** in `boringdevtools/magic`, no kaihuman repo change.

Marks: **[GUI]** needs a display (headless sway or Xvfb), **[U]** stays unverified after the task.

## 0. Rules for every implementation session

1. All sessions commit to the **same branch** (`claude/vibrant-archimedes-759v36`; the orchestrator
   creates them with that outcome branch). Before each push: `git fetch origin <branch> && git merge
   --no-edit FETCH_HEAD`, then push. No rebase, no force. Small commits, `feat:`/`test:`/`docs:`.
2. A session edits **only the files its tasks own** (section 5). Shared files are frozen after M0:
   every `Cargo.toml`, `Cargo.lock`, every `lib.rs` / `mod.rs` / `main.rs` module list, the mode
   registries, `proto/`, `manifest.rs`. M0 creates all module files as stubs so later tasks only fill
   bodies. Need a new dependency or a contract change → one commit that touches nothing else, subject
   `chore(palette): lock …` or `feat(palette-core)!: proto …`, pushed at once; other sessions merge it.
3. Test first. Port the REF test tables to Rust before the code (`*.test.ts` → `#[cfg(test)]` tables in
   the same file, or `tests/fixtures/palette/` for golden text). A REF case that is not ported is listed
   in the status file with the reason.
4. Each task writes `docs/plans/palette-status/<task-id>.md` (≤ 15 lines: done, deviations, unverified,
   perf numbers). T5.3 folds these into `docs/agents/project.md` and deletes the folder.
5. Acceptance = the task's command passes **and** `cargo clippy -p <crate> --all-targets -- -D
   warnings` + `cargo fmt -p <crate> --check`. `unsafe_code = "forbid"` applies to all new crates.
6. REF has only the TypeScript side. The kaihuman Rust backend (`github.rs`, `braindumps.rs`,
   `console_login.rs`, `native_host.rs`, `wifi.rs`, `files.rs`, `translate.rs`, `claude.rs`) is **not**
   available: those parts are written from INV sections 5, 6, 9 and the TS protocol types (`protocol.ts`)
   and are marked [U] against the original.
7. GUI tools are not preinstalled (only `Xvfb`): `apt-get install -y sway grim wtype libfontconfig1-dev
   libxkbcommon-dev libxkbcommon-x11-0 libwayland-dev pkg-config`. Headless sway:
   `WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman sway -c /dev/null`.

## 1. Crate layout (final)

```text
crates/palette-core/            lib, UI-free, musl-safe (serde, serde_json, toml, sha2, nucleo-matcher, ureq)
  src/lib.rs
  src/proto/{mod,msg,item,effect}.rs    protocol types + (de)serialisation            T0.3
  src/manifest.rs                       plugin.toml parse + lint                       T0.3
  src/paths.rs                          XDG paths, socket path                         T0.3
  src/model.rs                          UiModel (what a front end renders), PaletteKey T0.3
  src/modes/mod.rs                      trait Mode, registry (all built-ins pre-registered as stubs) T0.3
  src/engine/{prefix,keys,state,rank,window,recents,help}.rs                           T1.1
  src/link.rs  src/settings.rs          buildLinkUrl, default lists, palette.toml      T1.2
  src/sock.rs                           socket line protocol, client, stale handling   T1.3
  src/fx/{mod,open,clip,notify,term,bg,secret,save}.rs  effect executors (pure argv + spawn) T1.9
  src/modes/{search,ask,tools}.rs                                                      T2.1
  src/modes/convert/{mod,units,color,calc,time,text}.rs                                T2.2
  src/modes/symbols.rs + src/modes/symbols.tsv                                         T2.3
  src/modes/files.rs                                                                   T2.4
  src/modes/wifi.rs                                                                    T2.5
  src/modes/translate.rs                                                               T2.6
  src/modes/{claude_code,runner}.rs                                                    T2.7
  src/host/{mod,child,declarative,registry,hash}.rs   plugin host                      T3.1
  tests/perf.rs                         ignored release test (section 8)               T1.1, T5.2
crates/palette-kaihuman/        lib, no UI dep (palette-core proto, ureq, serde, secret-service)
  src/lib.rs  src/plugin.rs             stdio loop, dispatch table (stubs pre-registered)  T0.2 / T4.1
  src/{config,cache}.rs  src/gh/{client,paths}.rs  src/auth/token.rs                   T4.1
  src/formats/{prompts,commands,settings,safe_url,dates}.rs                            T4.2
  src/formats/{entries,todos,todo_repeat,events,action_log}.rs                         T4.3
  src/formats/{ideas,braindumps}.rs                                                    T4.4
  src/formats/business/*.rs                                                            T4.5
  src/modes/{bookmarks,prompts,commands,contribute}.rs                                 T4.6
  src/modes/{files,ideas,capture,business,actions}.rs                                  T4.7
  src/modes/{repos,github,work}.rs                                                     T4.8
  src/auth/login.rs  src/cli.rs  src/native_host.rs                                    T4.9
  src/braindump/{store,reconcile,sync,editor,dumps}.rs  src/modes/braindumps.rs        T4.10
  src/modes/usage.rs                                                                   T4.11
  tests/it/{main,fake_github}.rs                                                       T4.1 (helpers), each task its own file
crates/magic-palette/           bin `magic-palette` (glibc / macOS only; Blitz, SCTK, winit)
  src/main.rs                           argv: daemon | --plugin <n> | chrome-extension://… T0.2 / T1.7
  src/{daemon,app}.rs                   socket server, engine ↔ ui ↔ shell glue        T1.7
  src/ui/{mod,doc,rows,list,prompt,detail,theme}.rs   Blitz views                      T1.4
  src/ui/editor.rs                                                                     T3.3
  src/shell/mod.rs                      trait Shell, selection                         T0.3
  src/shell/{layer,layer_input,keymap,buffers}.rs                                      T1.5
  src/shell/winit.rs                                                                   T1.6
  src/shell/toplevel.rs                 editor window on both shells                   T3.3
  tests/{ui,smoke,perf}.rs                                                             T1.4 / T1.5+T1.6 / T5.2
crates/magic/                   existing; depends on palette-core only
  src/cmd/palette.rs                    arg parse + dispatch (stub lists all subcommands) T0.2
  src/cmd/palette/{client}.rs                                                          T1.3
  src/cmd/palette/{query,doctor}.rs  (+ one call in cmd/doctor.rs)                     T1.8
  src/cmd/palette/{market,plugin_cli,consent}.rs  (+ pub(crate) in teach/{git,store,index}.rs) T3.2
  tests/it/{palette,palette_market}.rs                                                 T1.8 / T3.2
plugins/kaihuman/plugin.toml  plugins/links-example/plugin.toml  palette-index.toml    T3.2
scripts/palette-deps.sh         CI system libs for magic-palette (called from its package.json) T0.2
```

`magic` gets subcommand `palette`, visible alias `pal`, argv0 alias `pal`. `magic palette` CLI:
`toggle|show|hide|quit|daemon|open <view>`, `query [--mode m] [--json] <text>`, `marketplace
add|list|remove`, `plugin install|update|remove|enable|disable|list|lint [dir]|run <name> -- <argv>`.
Exit codes: 0 ok, 1 error, 2 usage, 4 integrity (lock/sha mismatch).

## 2. Plugin manifest (final, schema 1)

`plugin.toml`, ≤ 64 KiB, ≤ 40 modes, ≤ 500 static items. Unknown key = lint error.

```toml
schema = 1
protocol = 1
name = "kaihuman" # [a-z0-9-]{1,32}; ids are "<name>.<id>"
version = "0.1.0"
summary = "…" # ≤ 120 chars, one line
runtime = "bundled" # declarative | exec | bundled
exec = [] # exec only: ["./bin/x"] or ["python3","main.py"]; argv[0] relative to the
# plugin dir or one of: sh bash python3 node deno bun
background = true # start with the daemon; gets `tick`; default false
idle_secs = 300 # kill an idle child (ignored while background)

[permissions] # consent text; enforced only for runtime = "declarative"
net = ["api.github.com"] # host names
run = ["xdg-open"] # program names
secrets = ["github-token"] # host keyring: service "magic-palette/<plugin>", user <name>
listen = "127.0.0.1" # loopback only
fs = ["$XDG_DATA_HOME/kaihuman"] # must start with an XDG variable or $HOME/

[[mode]]
id = "bookmarks" # [a-z0-9-]{1,24}
prefix = "b" # [a-z]{1,3}; clash with a built-in or enabled plugin = error at enable
title = "Bookmarks"
placeholder = "Search bookmarks"
main = true # also queried for the unprefixed search (inline offers, bookmarks)
submit = false # true: query sent on Enter only
history = false # true: plugin supplies items for the empty query
debounce_ms = 30 # as-you-type delay for plugin modes (0-500)
url = "" # declarative: link mode, https:// (or http://localhost), {query} in path/query only
params = [] # declarative: [{ key, value, empty? }] as buildLinkUrl
[[mode.item]] # declarative static item (title, subtitle?, then one of url | copy | run = [argv])
title = "…"

[[action]] # global actions list (and `?` help)
id = "sync-now"
title = "Sync with GitHub now"

[[view]]
id = "braindump" # `magic palette open kaihuman.braindump`
kind = "editor" # only kind in schema 1
keys = [
  "ctrl+n",
  "ctrl+o",
  "ctrl+enter",
  "ctrl+i",
  "ctrl+s",
] # forwarded to the plugin; rest is host
window = { title = "kaihuman-braindump", width = 760, height = 520 }

[cli]
commands = ["login", "logout", "native-host"] # `magic palette plugin run kaihuman -- login --paste`
```

Changes against the R2 draft: `protocol` moved next to `schema`; `placeholder`, `debounce_ms`,
`params`, `[[mode.item]]`, `[[view]].keys` added; dynamic modes are not allowed (link tools from plugin
settings go through `ready.contribute`).

## 3. Protocol (final, version 1)

Built-in editor additions (cap `editor_builtin`, event `save`, `rev`/`base_rev`/`keys`/`syntax`/
`read_only`/`placeholder`/`cursor`/`close`, socket `edit`): `palette-editor-plan.md` section 4.

Transport: child stdin/stdout, UTF-8 JSON, one object per line, ≤ 1 MiB per line (longer = plugin
killed, counts as a crash), stderr → daemon log (never parsed). Unknown fields are ignored; unknown
`type` → `error`. Host ids (`id`) are increasing integers; plugin-side effect ids (`rid`) are strings
chosen by the plugin. `hello` must be answered by `ready` within 3 s; a `protocol` other than 1 →
plugin disabled with one error item. A newer `query` for the same mode makes older ids stale (the host
sends `cancel`, and drops late answers). Every `query` / `children` / `action` / `cli` ends with
exactly one **terminal** message for its id: `items` with `more:false`, `prompt`, `detail`, `done` or
`error`. Soft timeout: 10 s without any message for an id → row "plugin <name> is not answering".

Host → plugin:

| `type`          | Fields                                                                           | Notes                                                             |
| --------------- | -------------------------------------------------------------------------------- | ----------------------------------------------------------------- |
| `hello`         | `v:1, host:"magic-palette/<ver>", locale, dirs{config,data,state,cache}, caps[]` | caps: `editor save_as secrets terminal notify clipboard tty`      |
| `query`         | `id, mode, text, submit:bool, main:bool`                                         | `main` = unprefixed search; answer fast, few rows                 |
| `children`      | `id, item`                                                                       | Tab / Right at end on an item with `children:true`                |
| `action`        | `id, action, item?, inputs{}?`                                                   | Enter (`action:"default"`), a listed action, or a finished prompt |
| `editor`        | `view, event: open \| changed \| key \| pick \| hidden, text?, key?, item?`      | `changed` debounced 400 ms; `hidden` carries the final text       |
| `cli`           | `id, argv[], tty:bool, cwd`                                                      | from `plugin run`                                                 |
| `effect_result` | `rid, ok:bool, value?, error?`                                                   | answer to an effect that carried `rid`                            |
| `event`         | `name: show \| hide \| tick`                                                     | `tick` every 30 s, only while `background`                        |
| `cancel`        | `id`                                                                             |                                                                   |
| `shutdown`      |                                                                                  | SIGTERM after 2 s, SIGKILL after 4 s                              |

Plugin → host:

| `type`    | Fields                                              | Notes                                                                |
| --------- | --------------------------------------------------- | -------------------------------------------------------------------- |
| `ready`   | `v:1, contribute{engines[],assistants[],tools[]}?`  | entries `{name,prefix?,url,params[{key,value,empty?}],description?}` |
| `items`   | `id, items[], more:bool, replace:bool, empty_text?` | ≤ 500 items per id in total; host windows to 50 rows                 |
| `prompt`  | `id, title, action, item?, steps[]`                 | host collects, then sends `action{action,item,inputs}`               |
| `detail`  | `id, title, text, format: plain \| md`              | md subset: `#`, lists, `code`, links (no HTML)                       |
| `editor`  | `view, text?, status?, title?, list[]?`             | `list` opens the switcher; choice comes back as `editor.pick`        |
| `effect`  | `do, rid?, …args`                                   | list below                                                           |
| `cli_out` | `id, stream: out \| err, text`                      | then `done`                                                          |
| `done`    | `id, code?:int, toast?`                             | `toast` = one-line status shown for 2 s                              |
| `error`   | `id?, message`                                      | shown as one row with tone `bad`                                     |

Item: `{id, title, subtitle?, icon?, badge?{text,tone: ok|warn|bad|info}, section?, score?,
children?:bool, actions?[{id,title,key?}], copy?, url?, recent?:bool}`. `score` absent = host
fuzzy-ranks on `title` + `subtitle`; present = plugin order kept. `url` / `copy` set and no `actions` =
host performs Enter itself (no round trip). `recent:true` items are stored as `{plugin, mode, id,
title}` and replayed as `action{action:"default", item:id}`: ids must be stable.

Prompt step: `{name, label, kind: text|masked|choice|confirm, placeholder?, value?,
choices?[{id,title}], word?}`. `confirm` passes only when the typed text equals `word`. Masked values
are never logged; `--debug` traces print `"***"` for them and for `secret_get` results. Prompts also
work without the daemon: `plugin run` renders them on the tty (`tty:false` → `error`).

Effects (`do`), each tied to a `permissions` entry shown at consent:

| `do`             | Args                      | Result (`effect_result.value`)                                                            |
| ---------------- | ------------------------- | ----------------------------------------------------------------------------------------- |
| `open_url`       | `url` (http/https/mailto) | -                                                                                         |
| `copy`           | `text, keep?:bool`        | - (`wl-copy` / arboard-free fallbacks; survives hide)                                     |
| `notify`         | `title, body`             | - (best effort)                                                                           |
| `run_terminal`   | `argv[]`                  | - (`$TERMINAL`, else ghostty, foot, kitty, alacritty; script gets `$1`, `[exit N]` pause) |
| `run_background` | `argv[], notify:bool`     | `{code, last_stderr}`; notification text as INV 9.6                                       |
| `secret_get`     | `name`                    | string or null                                                                            |
| `secret_set`     | `name, label`             | bool; value typed into a host masked prompt, never sent by the plugin                     |
| `save_as`        | `suggested, text`         | saved path or null; never overwrites                                                      |
| `hide`           |                           | -                                                                                         |
| `open_view`      | `view`                    | -                                                                                         |
| `set_query`      | `text`                    | -                                                                                         |
| `refresh`        | `mode`                    | host re-sends the current `query` for that mode                                           |

Goldens: `crates/palette-core/tests/fixtures/proto/*.jsonl`, one file per message type, plus
`unknown-field`, `unknown-type`, `oversize`, `stale-id` cases (T0.3).

## 4. Milestones

M0 is serial and first. M1-M4 run in parallel after M0 (dependencies in the tables). M5 is serial and
last. "∥" = parallel-safe with every other task of M1-M4 once its `After` column is done.

### M0 foundations (one session, serial)

| Task | Files                                                                                                                                                                                             | Steps (test first)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             | Acceptance                                                                                                                                                   |
| ---- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| T0.1 | `.prettierignore`, `docs/OWNER_TODO.md`, `release-plz.toml`                                                                                                                                       | `.prettierignore` with `docs/plans/palette-ref/` (checked in round 3: `pnpm format:check` fails on 88 REF files without it, passes with it). OWNER_TODO: release matrix for `-p magic-palette` (`x86_64`/`aarch64-unknown-linux-gnu`, macOS) in `magic-release.yml`. `release-plz.toml`: `[[package]] release = false` for the three new crates (git-only tags `v<version>` belong to `magic`)                                                                                                                                                                                                                                                                                                                                                                 | `pnpm format:check`                                                                                                                                          |
| T0.2 | all new `Cargo.toml` / `package.json` / `turbo.json` / `AGENTS.md`, every stub file of section 1, `Cargo.lock`, `scripts/palette-deps.sh`, `crates/magic/src/{main.rs,cmd/mod.rs,cmd/palette.rs}` | `add-piece` skill (rust-tool) ×3; if splice is not usable, copy `crates/magic/{package.json,turbo.json,AGENTS.md,CLAUDE.md}` and adapt names (`build` only for `magic-palette`). **All dependencies of all tasks now**, pinned: `cascivo-blitz = "=0.1.0"` (no default features), `blitz-dom`/`blitz-paint`/`blitz-shell` `=0.3.0-beta.6`, `anyrender_vello_cpu 0.19`, `winit =0.31.0-beta.4`, `smithay-client-toolkit 0.21.1`, `nucleo-matcher 0.3.1`, `keyboard-types`, `ureq 3`, `secret-service 6` (as in magic), `serde`, `serde_json`, `toml`, `sha2`. `magic-palette` scripts run `bash ../../scripts/palette-deps.sh &&` first (apt libs on Linux CI only). Stubs: every module file with a `todo`-free empty body, mode registries listing every mode | `cargo check -p palette-core -p palette-kaihuman -p magic-palette -p magic --all-targets`; `cargo tree -p magic \| grep -c 'blitz\|winit'` = 0; `pnpm check` |
| T0.3 | `palette-core/src/{proto/*,manifest.rs,paths.rs,model.rs,modes/mod.rs}`, `magic-palette/src/shell/mod.rs`, fixtures                                                                               | Goldens first (section 3), then types. Manifest lint table (section 2 rules; bad prefix, clash, URL template, argv[0], fs). `trait Mode { fn meta(); fn query(&mut self, q, sink); fn children(); fn action(); }`, `UiModel { view: List                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       | Prompt                                                                                                                                                       | Detail | Editor, input, rows[≤50], selected, status, toast }`, `PaletteKey`, `trait Shell { show, hide, redraw, wake, open_toplevel }` | `cargo nextest run -p palette-core -E 'test(/proto::/) \| test(/manifest::/)'` |
| T0.4 | `docs/plans/palette-4-spike.md` only (throwaway crate outside the workspace) [GUI]                                                                                                                | Blitz `<textarea>`: type, select, paste, undo, 5k-line text, CJK preedit via `doc` IME events; panel paint at 3840x2160 scale 2 on a headless output. Decide: editor view in Blitz, or the R2 fallback (`$EDITOR` in a terminal on the autosave file). Runs beside T0.1-T0.3 (no shared file)                                                                                                                                                                                                                                                                                                                                                                                                                                                                  | doc has numbers + the decision; T3.3 follows it                                                                                                              |

### M1 engine, UI, shells, daemon

| Task   | After                           | Files (owner)                                                                                        | Steps (test first)                                                                                                                                                                                                                                                                                                                                                                                                                          | Acceptance / budget                                                                                                                 |
| ------ | ------------------------------- | ---------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------- |
| T1.1 ∥ | T0.3                            | `palette-core/src/engine/*`, `tests/perf.rs`                                                         | Port the engine cases of REF `palette/command-palette.test.ts` (prefix parse, `>l` vs `>le` space rule, `?` help, Esc / Backspace-on-empty / Tab / Right-at-end / Up-Down wrap / Enter / Ctrl+S / Ctrl+Enter, mode stack, prompt flow incl. masked + choice + confirm, `filterModeItems`, main-search merge of `main` modes, recents 10 + per mode, atomic write). Window = 50 rows over ≤ 500 items                                        | `cargo nextest run -p palette-core -E 'test(/engine::/)'`; fuzzy 10k ≤ 2 ms, key → `UiModel` ≤ 0.3 ms (perf test)                   |
| T1.2 ∥ | T0.3                            | `palette-core/src/{link,settings}.rs`                                                                | Port REF `formats/palette-settings.test.ts` (`buildLinkUrl`: `{query}` in URL + params, `empty`, `+` encoding; 15 engines, 5 assistants, tools `m n i`; merge order built-in < `palette.toml` < plugin `contribute`). `palette.toml`: `default`, `[[marketplace]]`, `[plugins] enabled`, `[modes] <id> = false`, `theme`, `terminal`                                                                                                        | `cargo nextest run -p palette-core -E 'test(/link::/) \| test(/settings::/)'`                                                       |
| T1.3 ∥ | T0.3                            | `palette-core/src/sock.rs`, `magic/src/cmd/palette/client.rs`                                        | Line `<cmd> <sent_at_ms>\n` → `ok` / `err <text>`; dir 0700, socket 0600, stale socket unlinked, second daemon exits 0, auto-start (`magic-palette daemon` next to `magic`, then `$PATH`; missing → the `cargo install --locked --git https://github.com/boringdevtools/magic magic-palette` line, exit 1), `--debug` latency                                                                                                               | `cargo nextest run -p palette-core -E 'test(/sock::/)'`; `cargo nextest run -p magic -E 'test(/palette::client/)'`                  |
| T1.4 ∥ | T0.3                            | `magic-palette/src/ui/{mod,doc,rows,list,prompt,detail,theme}.rs`, `tests/ui.rs`                     | Headless `InteractiveDocument` tests: `UiModel` in → DOM text, selected row, badge tone, masked input shows dots, prompt step, detail md subset. Raw HTML + `cascivo_html::stylesheet`, 50 pooled row nodes, cached `NodeId`s, no selectors per key, no transitions                                                                                                                                                                         | `cargo nextest run -p magic-palette -E 'test(/ui::/)'`; apply `UiModel` (50 rows) + resolve ≤ 0.5 ms                                |
| T1.5 ∥ | T0.3                            | `magic-palette/src/shell/{layer,layer_input,keymap,buffers}.rs`, `tests/smoke.rs` (layer part) [GUI] | `keymap` table tests first (xkb keysym + mods → `PaletteKey` / text). SCTK loop: overlay, namespace `magic-palette`, all anchors, zone -1, exclusive keyboard, click outside panel = hide, key repeat, pointer + scroll, integer + fractional scale, `zwp_text_input_v3`, wl_shm buffer reuse, panel-rect paint + damage, destroy surface on hide. Smoke on headless sway: show → first frame (grim screenshot not empty), keys via `wtype` | `cargo nextest run -p magic-palette -E 'test(/keymap::/) \| test(/smoke::layer/)'` (smoke skips without sway); show → frame ≤ 30 ms |
| T1.6 ∥ | T0.3                            | `magic-palette/src/shell/winit.rs`, `tests/smoke.rs` (winit part) [GUI]                              | blitz-shell + softbuffer `WindowRenderer`; undecorated, transparent, on top, centered; hide = `set_visible(false)` (X11/macOS/Windows) or drop (Wayland); missing `libxkbcommon-x11` → clear error instead of a panic; `MAGIC_PALETTE_SHELL` override. Smoke under Xvfb                                                                                                                                                                     | `cargo nextest run -p magic-palette -E 'test(/smoke::winit/)'`                                                                      |
| T1.7   | T1.1 T1.3 T1.4 + (T1.5 or T1.6) | `magic-palette/src/{main,daemon,app}.rs`                                                             | Daemon: socket server thread → shell `wake`; `app` maps `PaletteKey` → engine → `UiModel` → ui; effects through `palette_core::fx`; document stays resolved while hidden; plugins and caches load after the first frame. Test: daemon with a null shell (`MAGIC_PALETTE_SHELL=null`, records frames) driven over the socket                                                                                                                 | `cargo nextest run -p magic-palette -E 'test(/daemon::/)'`; toggle → frame ≤ 30 ms warm, ≤ 150 ms cold [GUI for the real number]    |
| T1.8 ∥ | T1.1                            | `magic/src/cmd/palette/{query,doctor}.rs`, one call in `cmd/doctor.rs`, `tests/it/palette.rs`        | `query --json`: engine without UI, prints the `UiModel` rows (seam for tests and scripts). Doctor (pure `palette_lines`): binary found, runtime libs (fontconfig, xkbcommon, wayland) with distro package, layer-shell yes/no, bind + blur + float lines for Hyprland (legacy syntax; Lua form [U]) and sway                                                                                                                                | `cargo nextest run -p magic -E 'test(/palette/)'`; `magic` release binary growth ≤ 1 MB                                             |
| T1.9 ∥ | T0.3                            | `palette-core/src/fx/*`                                                                              | Pure argv builders + thin spawn: `xdg-open`/`open`, `wl-copy` (detached, outlives hide) → `xclip` → `pbcopy`, `notify-send`, terminal script (`$1`, `[exit N]` pause), background run + notification text (`✓` / `✗ … — exit N: last stderr line`), keyring (secret-service / security-framework; reads old kaihuman entries), save-as (create_new)                                                                                         | `cargo nextest run -p palette-core -E 'test(/fx::/)'`                                                                               |

### M2 built-in modes (all ∥, after T0.3; T2.1 and T2.6 also after T1.2)

| Task | Files                             | Port source and steps                                                                                                                                                                                                                  | Acceptance                                                                   |
| ---- | --------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------- |
| T2.1 | `modes/{search,ask,tools}.rs`     | Web search fallback (first engine = Enter), `a` assistants (open + copy question), link tools `m n i` + contributed ones; REF `command-palette.ts` `toolMode` and its tests                                                            | `cargo nextest run -p palette-core -E 'test(/modes::(search\|ask\|tools)/)'` |
| T2.2 | `modes/convert/*`                 | REF `palette/convert.ts`, `units.ts` (463-line table), `convert.test.ts`: colors, bases, arithmetic, timestamps, metric ↔ US, px ↔ cm at 80/150/300 dpi, case, lorem; inline offers (`main`)                                           | `… -E 'test(/modes::convert/)'`; query ≤ 0.2 ms                              |
| T2.3 | `modes/symbols.rs`, `symbols.tsv` | REF `palette/symbols.ts` table → TSV via a one-off script (not committed), `include_str!`; Enter copies                                                                                                                                | `… -E 'test(/modes::symbols/)'` (row count = REF)                            |
| T2.4 | `modes/files.rs`                  | REF `palette/local-files.ts` + test: names, `c:`, `a:`, 25+25, 10 s / 30 s, exclusions, `fd`→`find`, `rg`→`grep -r`; Enter open, children: folder / terminal; submit mode. Real run on a temp tree                                     | `… -E 'test(/modes::files/)'`                                                |
| T2.5 | `modes/wifi.rs`                   | REF `palette/wifi.ts` + test: `nmcli -t` parsing with `LC_ALL=C`, radio row, sort, bars, masked connect prompt, 30 s wait; Linux only (not registered elsewhere). Fake `nmcli` on `PATH`                                               | `… -E 'test(/modes::wifi/)'`; real nmcli [U]                                 |
| T2.6 | `modes/translate.rs`              | REF `palette/translate.ts` + test: targets EN-US + DE, `fr:` prefix, free vs pro host by `:fx`, key chain env > `envvars/deepl.env` > keyring, last 20, action "Set the DeepL API key…"; fake DeepL server (`MAGIC_PALETTE_DEEPL_URL`) | `… -E 'test(/modes::translate/)'`; real DeepL [U]                            |
| T2.7 | `modes/{claude_code,runner}.rs`   | `c`: repos from magic's eee history (`EEE_HISTORY_FILE` honoured) → `https://claude.ai/code?prompt=&repo=&branch=main`. `runner`: Copy / Run in terminal / Run in background items for any command text (used by `x`)                  | `… -E 'test(/modes::(claude_code\|runner)/)'`                                |

### M3 plugins, marketplace, editor

| Task   | After                        | Files                                                                                                                                                                    | Steps (test first)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 | Acceptance / budget                                                                                      |
| ------ | ---------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------- |
| T3.1 ∥ | T0.3                         | `palette-core/src/host/*`, `palette-core/tests/bin/fakeplugin` (sh)                                                                                                      | Fake plugin first: lazy start on first query, `hello`/`ready` 3 s, cancel + stale ids, terminal-message rule, 1 MiB line cap, crash → 1 restart/min, idle kill, `background` + `tick`, `shutdown` ladder, sha256 re-check at start (mismatch = not started + item), effect routing + `effect_result`, redaction in traces. `declarative.rs`: manifest → `Mode` with enforced permissions                                                                                                                                                                                                                                           | `cargo nextest run -p palette-core -E 'test(/host::/)'`; first rows ≤ 50 ms after the query (warm child) |
| T3.2 ∥ | T0.3 (T3.1 for `plugin run`) | `magic/src/cmd/palette/{market,plugin_cli,consent}.rs`, visibility in `cmd/teach/{git,store,index}.rs`, `tests/it/palette_market.rs`, `palette-index.toml`, `plugins/**` | Reuse teach in place (R2 3.7): only `pub(crate)` + a path parameter where `teach` is hard-coded; teach tests stay green. Local bare repos: add/list/remove marketplace, install (nothing runs), consent text (runtime, argv, permissions, commit, diff), `--yes` / tty `y/N`, lock (url, 40-hex commit, sha256), update diff, enable (prefix clash), disable, remove, lint, mismatch = exit 4, `MAGIC_PALETTE_DEFAULT_URL`, file URLs only with `MAGIC_TEACH_ALLOW_FILE=1`. `plugin run`: spawn the child directly, relay `cli_out`, prompts on the tty. In-repo index with `kaihuman` (bundled) and `links-example` (declarative) | `cargo nextest run -p magic -E 'test(/palette_market/) \| test(/teach/)'`                                |
| T3.3   | T1.5 T1.6 T1.7 T0.4          | `magic-palette/src/ui/editor.rs`, `shell/toplevel.rs` (+ the `open_toplevel` bodies in `layer.rs` / `winit.rs`) [GUI]                                                    | Per T0.4 decision. Editor view: text area, status line, title from manifest (WM float rules match `kaihuman-braindump`), declared keys → `editor.key`, Esc → `hidden` with text, host-side Ctrl+F find + highlight (Enter / Shift+Enter), switcher list → `pick`, `changed` debounce 400 ms. Headless document tests + sway smoke                                                                                                                                                                                                                                                                                                  | `cargo nextest run -p magic-palette -E 'test(/editor/)'`; key → frame ≤ 8 ms on a 5k-line text           |

### M4 kaihuman plugin (`crates/palette-kaihuman`)

T4.2-T4.5 are pure format ports: ∥ from T0.2 on. T4.6-T4.11 are ∥ after T4.1 (+ the format task named).
Each format task starts with `grep` of what REF `palette/*.ts` actually imports from the module and
ports that closure plus its tests; an exported function nothing in `palette/` calls is listed in the
status file as not ported.

| Task    | After                               | Files                                                                                           | Port source and steps                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      | Acceptance                                                                                     |
| ------- | ----------------------------------- | ----------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------- |
| T4.1    | T0.3                                | `plugin.rs`, `config.rs`, `cache.rs`, `gh/*`, `auth/token.rs`, `tests/it/{main,fake_github}.rs` | Fake GitHub server first (pattern of `magic/tests/it/slack.rs`, `KAIHUMAN_GITHUB_API`). Client: contents GET/PUT/DELETE with sha, tree, `/repos/{r}`, `/search/code`, `/search/issues`, `/user/repos`, `Accept` header, ETag + `If-None-Match`. Write allowlists (`is_note_path`, `is_knowledge_path`, `is_idea_path`, `is_entry_path`, `is_capture_write_path`). Token: env `KAIHUMAN_GITHUB_TOKEN` > keyring `kaihuman-palette`/`github-token`. Repo choice `kaihuman/palette.json`. Caches with TTL, atomic JSON. Stdio loop + dispatch stubs for every mode                                                            | `cargo nextest run -p palette-kaihuman -E 'test(/gh::/) \| test(/plugin::/)'`; real GitHub [U] |
| T4.2 ∥  | T0.2                                | `formats/{prompts,commands,settings,safe_url,dates}.rs`                                         | REF `formats/{prompts,commands,palette-settings,safe-url,dates}.ts` + tests                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                | `… -E 'test(/formats::(prompts\|commands\|settings\|safe_url\|dates)/)'`                       |
| T4.3 ∥  | T0.2                                | `formats/{entries,todos,todo_repeat,events,action_log}.rs`                                      | REF `formats/{entries,todos,todo-repeat,events,action-log}.ts` + tests (`read-later.ts` only if the import check finds a caller)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           | `… -E 'test(/formats::(entries\|todos\|todo_repeat\|events\|action_log)/)'`                    |
| T4.4 ∥  | T0.2                                | `formats/{ideas,braindumps}.rs`                                                                 | REF `formats/{ideas,braindumps}.ts` + tests (646 + 33 lines; 332-line test)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                | `… -E 'test(/formats::(ideas\|braindumps)/)'`                                                  |
| T4.5 ∥  | T0.2                                | `formats/business/*.rs`                                                                         | Closure of what REF `palette/business.ts` uses from `formats/business/` (`actions/{capture,time,clients,drafts}`, `paths`, `repo`, `jsonl`, `yaml`, `ids`, …) + their tests                                                                                                                                                                                                                                                                                                                                                                                                                                                | `… -E 'test(/formats::business/)'`                                                             |
| T4.6 ∥  | T4.1 T4.2                           | `modes/{bookmarks,prompts,commands,contribute}.rs`                                              | `b` + main search (`.kh/browser.bookmarks.json`, ETag, 1 h, bg refresh, `score` absent), Tab = code search children; `p` (`*.prompts.md`, 5 min cache, copy); `x` (`.commands.md`, `{{name}}` → `prompt`, then runner effects); `contribute` from `.kh/command-palette.settings.json` (5 min; tools `l e`). REF `bookmarks.ts`, `actions.ts` + tests                                                                                                                                                                                                                                                                       | `… -E 'test(/modes::(bookmarks\|prompts\|commands\|contribute)/)'`                             |
| T4.7 ∥  | T4.1 T4.3 T4.4 T4.5                 | `modes/{files,ideas,capture,business,actions}.rs`                                               | `f` (REF `entries.ts`), `id` (REF `ideas.ts`: open by activity, search, "New idea: …", `slug: text`, blob-sha cache, author `human`), `q` (REF `knowledge.ts`: `.kh/raw/<epoch>-<slug>.md`, create-only), business offers (REF `business.ts`: `todo acme:`, `log acme:`, `timer`, `stop timer`), actions: Add a note…, Switch repository…, Sync now, Open console                                                                                                                                                                                                                                                          | `… -E 'test(/modes::(files\|ideas\|capture\|business\|actions)/)'`                             |
| T4.8 ∥  | T4.1                                | `modes/{repos,github,work}.rs`                                                                  | `r` (`/user/repos`, rank by eee counts `$EEE_COUNTS_FILE`, 12 sub-pages as children), `g` (repo → issues/pulls → term → search URL), `gw` (`GITHUB_WORK_QUERIES` from REF `protocol.ts`)                                                                                                                                                                                                                                                                                                                                                                                                                                   | `… -E 'test(/modes::(repos\|github\|work)/)'`                                                  |
| T4.9 ∥  | T4.1                                | `auth/login.rs`, `cli.rs`, `native_host.rs`                                                     | `login [--paste] [--repo o/n]` (open `https://app.kaihuman.com/auth/cli?port=&state=`, listen 127.0.0.1 random port 5 min, POST form `token,state,repo`, state check, legacy query redirect, `can_read_repo` before storing), `logout`, action "Log in with the kaihuman console"; native host `com.kaihuman.palette` (4-byte native-endian length + JSON, `SYNC_REPO` newest wins, manifest install for chrome/chromium/brave/edge/vivaldi, lifosy migration). `magic-palette chrome-extension://…` calls `native_host::run` directly                                                                                     | `… -E 'test(/auth::login/) \| test(/native_host/)'`; console + Chrome [U]                      |
| T4.10   | T4.1 T4.4 (T3.3 for the live check) | `braindump/*`, `modes/braindumps.rs`                                                            | Port REF `braindump-window.test.ts` (476 lines) as a state-machine table: autosave 400 ms to `$XDG_DATA_HOME/kaihuman/braindumps/<owner>/<name>/<id>.md` + `<id>.json`, empty = delete, untouched new = never created, reconciliation table, keep-both, delete only the last seen version, timers (hide/switch, 30 s idle, 120 s typing, 60 s retry, start) driven by `tick` + `editor.changed` with an injected clock, status line, Ctrl+N / Ctrl+O / Ctrl+Enter / Ctrl+I promote / Ctrl+S save-as (`suggested_filename`), `d` mode (New first, search, Open / Delete with `confirm` word `DELETE`), old local dumps (25) | `… -E 'test(/braindump/)'`                                                                     |
| T4.11 ∥ | T4.1                                | `modes/usage.rs`                                                                                | REF `claude-usage.ts` + test (rows, pace, reset text, money, age tone, 5 min bg refresh). Mode `u` answers only when `$XDG_CONFIG_HOME/kaihuman/claude-usage.conf` (or `OMARCHY_CLAUDE_USAGE_CONF`) exists; credentials write-back 0600, a failure never deletes the file. Not a magic built-in (owner decision)                                                                                                                                                                                                                                                                                                           | `… -E 'test(/modes::usage/)'`; real endpoint [U]                                               |

### M5 integration, perf, docs (one session, serial, after everything)

| Task | Files                                                                                                                                                      | Steps                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     | Acceptance                                                                   |
| ---- | ---------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------- |
| T5.1 | `magic-palette/tests/e2e.rs` [GUI]                                                                                                                         | Headless sway: daemon + bundled kaihuman + fake GitHub; walk section 6 row by row (toggle, type, each prefix, prompt, children, editor open/hide/sync); fix gaps in the owning files                                                                                                                                                                                                                                                                                                      | `cargo nextest run -p magic-palette -E 'test(/e2e/)'`                        |
| T5.2 | `magic-palette/tests/perf.rs`, `palette-core/tests/perf.rs`                                                                                                | Section 8 numbers, release build; CI factor 3 via `MAGIC_PALETTE_PERF_FACTOR`                                                                                                                                                                                                                                                                                                                                                                                                             | `cargo test --release -p magic-palette --test perf -- --ignored --nocapture` |
| T5.3 | `docs/agents/project.md`, `README.md`, `site/pages/docs.md`, `crates/*/AGENTS.md`, `docs/OWNER_TODO.md`, `docs/agents/index.md`, `THIRD_PARTY_LICENSES.md` | project.md: one `palette` bullet (crates, paths, env switches, protocol version, exit codes, unverified list from the status files). README + site docs: what it is, install (`cargo install --locked --git …`), bind line for Hyprland/sway, plugin + marketplace commands, kaihuman migration (same keyring, same XDG dirs, new socket + bind). `pnpm agents:index`, `node scripts/licenses.mjs`. **Delete** `docs/plans/palette-ref/`, `.prettierignore`, `docs/plans/palette-status/` | `pnpm format:check`; `git ls-files docs/plans/palette-ref \| wc -l` = 0      |
| T5.4 | -                                                                                                                                                          | `reviewer` subagent on the whole diff; `pnpm run ci`; one push; `gh` PR with: parity table (section 6) with pass / unverified per row, perf numbers, upstream list (section 9), anything not ported                                                                                                                                                                                                                                                                                       | CI green                                                                     |

## 5. File ownership check

- Disjoint by construction: every path in section 1 has exactly one owning task. Exceptions, all serial:
  `layer.rs` / `winit.rs` get the `open_toplevel` body in T3.3 (after T1.5 / T1.6); `cmd/doctor.rs` one
  line (T1.8); teach visibility (T3.2); `tests/perf.rs` (T1.1 creates, T5.2 extends).
- Test files: one per task; no shared `tests/it/main.rs` edits after T0.2 / T4.1 (they declare all
  `mod` lines up front, stub files exist).
- `Cargo.lock` only changes in T0.2 or a `chore(palette): lock` commit (rule 2).

## 6. kaihuman parity checklist (every INV row → task)

| INV        | Item                                                                                                   | Task                             |
| ---------- | ------------------------------------------------------------------------------------------------------ | -------------------------------- |
| 1, 9.1     | Daemon, toggle client, socket line protocol, auto-start, latency from `sent_at`                        | T1.3 T1.7                        |
| 1, 9.2     | Layer-shell overlay, namespace, exclusive keyboard, zone -1, click-outside                             | T1.5                             |
| 1, 9.2     | Fallback plain window (GNOME/X11)                                                                      | T1.6                             |
| 1, 5       | Second window titled `kaihuman-braindump` (float rules)                                                | T3.3 T4.10                       |
| 1          | No tray, no global hotkey, compositor binds toggle                                                     | T1.8 (doctor)                    |
| 1          | External tools `xdg-open wl-copy notify-send ghostty bash`                                             | T1.9                             |
| 2          | Bookmarks in main search, fuzzy as you type                                                            | T4.6 T1.1                        |
| 2          | Web search fallback, 15 engines, first = default                                                       | T1.2 T2.1                        |
| 2          | Tab = repo code search                                                                                 | T4.6                             |
| 2, 4       | Actions list, multi-step prompts, masked, children, choices                                            | T1.1 T4.7                        |
| 2          | Recents (10) + per-mode ids                                                                            | T1.1                             |
| 2          | Inline offers: Capture, Search files, conversions                                                      | T4.7 T2.4 T2.2                   |
| 2          | Help `?`                                                                                               | T1.1                             |
| 2          | Keys (Esc, Up/Down wrap, Tab/Right, Backspace-on-empty, Enter, Ctrl+S, Ctrl+Enter)                     | T1.1 T1.5 T1.6                   |
| 2          | Prefix rule (`>l` vs `>le`)                                                                            | T1.1                             |
| 2          | Styling, centered panel                                                                                | T1.4                             |
| 3 `b`      | Bookmarks mode                                                                                         | T4.6                             |
| 3 `a`      | Ask AI, 5 assistants, copies the question                                                              | T2.1                             |
| 3 `p`      | Prompts                                                                                                | T4.2 T4.6                        |
| 3 `t`      | DeepL translate, key chain, history 20                                                                 | T2.6                             |
| 3 `r`      | Repos + sub-pages, eee counts ranking                                                                  | T4.8                             |
| 3 `g` `gw` | GitHub search, GitHub work                                                                             | T4.8                             |
| 3 `f`      | Repo files: todo, action log, events, prompts, commands; open / add entry                              | T4.3 T4.7                        |
| 3 `x`      | Commands library, `{{name}}`, Copy / terminal / background + notify                                    | T4.2 T4.6 T2.7 T1.9              |
| 3 `d`      | Braindumps list, New, search, Open / Delete (DELETE), old dumps (25)                                   | T4.10                            |
| 3 `c`      | Claude Code (eee history → claude.ai/code URL)                                                         | T2.7                             |
| 3 `u`      | Claude usage (plugin-private, opt-in)                                                                  | T4.11                            |
| 3 `w`      | Wi-Fi (nmcli)                                                                                          | T2.5                             |
| 3 `k`      | Convert                                                                                                | T2.2                             |
| 3 `s`      | Symbols / emoji / kaomoji                                                                              | T2.3                             |
| 3 `q`      | Capture to `.kh/raw/`, create-only                                                                     | T4.7                             |
| 3 `id`     | Ideas                                                                                                  | T4.4 T4.7                        |
| 3 `o`      | Local files                                                                                            | T2.4                             |
| 3 tools    | `m n i` built-in; `l e` + "more from settings" via contribute                                          | T2.1 T4.6                        |
| 3          | Business capture                                                                                       | T4.5 T4.7                        |
| 3          | Browser-only `tabs`, `tabs-save`, `import-chrome-bookmarks`                                            | not ported (hidden on desktop)   |
| 4          | Add a note…, Switch repository…, Sync now, Open console                                                | T4.7                             |
| 4          | Set the DeepL API key…                                                                                 | T2.6                             |
| 4, 6       | Log in with the console; CLI `login [--paste] [--repo]`, `logout`                                      | T4.9 T3.2 (`plugin run`)         |
| 4          | CLI `toggle show hide quit daemon braindump`                                                           | T1.3 (`open kaihuman.braindump`) |
| 4, 6       | `native-host install`, `chrome-extension://` mode, `SYNC_REPO`, lifosy migration                       | T4.9                             |
| 5          | Editor: autosave, sync timers, reconciliation, keep-both, status line                                  | T4.10                            |
| 5          | Editor keys Esc, Ctrl+N/O/Enter/I; Ctrl+F find                                                         | T4.10 / T3.3                     |
| 5          | Save-as, never overwrite, `suggested_filename`                                                         | T1.9 T4.10                       |
| 6          | Token store + env override; GitHub API + ETag + `KAIHUMAN_GITHUB_API`; console deep links; repo choice | T4.1                             |
| 7          | Repo file formats (bookmarks, settings, prompts, commands, ideas, braindumps, raw, business, entries)  | T4.2-T4.5                        |
| 7          | Local caches/state under `$XDG_*/kaihuman/`, atomic; write allowlists                                  | T4.1                             |
| 9.3        | Async load, bg refresh, tone/age badges, submit modes, history on empty                                | T1.1 T3.1                        |
| 9.4        | Ranking: bookmarks, `filterModeItems`, eee counts, ideas by activity, wifi                             | T1.1 T4.8 T4.7 T2.5              |
| 9.5        | `buildLinkUrl`, default lists                                                                          | T1.2                             |
| 9.6        | Exact external behaviours (nmcli, fd/rg, terminal script, notification text, wl-copy)                  | T2.5 T2.4 T1.9                   |
| 9.9        | Env overrides (`KAIHUMAN_*`, `DEEPL_AUTH_KEY`, `EEE_*`, `OMARCHY_CLAUDE_USAGE_CONF`)                   | T4.1 T2.6 T2.7 T4.8 T4.11        |
| 9.11       | IME text input, masked input, list scrolling, textarea find, focus on show                             | T1.4 T1.5 T3.3                   |
| 9.11       | Webview bridge, Tauri dialog, `GDK_BACKEND` workaround                                                 | dropped                          |

Compatibility kept: repo files and formats, keyring entries, `$XDG_*/kaihuman/` paths, native-host
name. Changed for the user: binary + bind (`magic palette toggle`), socket
`$XDG_RUNTIME_DIR/magic/palette.sock`, terminal from `$TERMINAL` (ghostty stays the first default).

## 7. Hyprland / Wayland

- Selection (T0.3 `shell/mod.rs`): `MAGIC_PALETTE_SHELL=layer|winit|null` > Wayland with
  `zwlr_layer_shell_v1` → layer > winit. On layer compositors winit is never initialised.
- Layer surface: `Layer::Overlay`, namespace `magic-palette`, anchors all, exclusive zone -1,
  `KeyboardInteractivity::Exclusive`, output = the focused one (compositor default), one buffer per
  surface reused, dim painted once per show, panel-rect damage on keys, surface destroyed on hide.
- Editor = xdg_toplevel through SCTK on layer compositors (`app_id` `magic-palette`, title from the
  manifest), winit window elsewhere.
- Doctor prints (T1.8): Hyprland `bind = SUPER, SPACE, exec, magic palette toggle`, `layerrule = blur,
  magic-palette`, `windowrulev2 = float, title:^(kaihuman-braindump)$`; sway `bindsym $mod+space exec
  magic palette toggle`, `for_window [title="^kaihuman-braindump$"] floating enable`.
- Verified in tasks: headless sway only. [U]: Hyprland (legacy and Lua config), exclusive focus with a
  real seat, real IME, fractional scale on real outputs, multi-monitor, KDE/niri/river, GNOME (winit
  path), macOS, Windows (compiles only if a runner exists; no named pipe → unsupported).

## 8. Performance budgets and benches

Reference 1920x1080, scale 1, 4 cores, CPU renderer, release. Ignored tests print a table; CI asserts
at `MAGIC_PALETTE_PERF_FACTOR` (3) times the budget.

| Metric                                     | Budget           | Test (owner)                               |
| ------------------------------------------ | ---------------- | ------------------------------------------ |
| Fuzzy match 10k candidates                 | ≤ 2 ms           | `palette-core/tests/perf.rs` (T1.1)        |
| Key → `UiModel` (built-in modes)           | ≤ 0.3 ms         | same (T1.1)                                |
| `UiModel` → DOM patch + resolve, 50 rows   | ≤ 0.5 ms         | `magic-palette/tests/perf.rs` (T1.4, T5.2) |
| Key → frame committed (panel rect)         | ≤ 8 ms           | T5.2 [GUI]                                 |
| Toggle → frame, daemon running             | ≤ 30 ms p95      | T5.2 [GUI], client `--debug`               |
| Toggle → frame, cold                       | ≤ 150 ms         | T5.2 [GUI]                                 |
| Plugin first rows after query (warm child) | ≤ 50 ms          | `host` test with fakeplugin (T3.1)         |
| Editor key → frame, 5k lines               | ≤ 8 ms           | T3.3 [GUI]                                 |
| Daemon idle RSS, no plugin child           | ≤ 60 MB          | T5.2 (`/proc/self/status`)                 |
| Idle wakeups while hidden                  | 0/s (tick 30 s)  | T5.2 (`strace -c` 5 s, manual)             |
| `magic-palette` binary / `magic` growth    | ≤ 30 MB / ≤ 1 MB | T5.2 (`ls -l`), T1.8                       |

## 9. cascivo-blitz: workarounds in magic, upstream candidates

R2 section 9 stands (nothing vendored or forked). Each workaround lives in one file so it can be
deleted when upstream lands; T5.4 copies this list into the PR body.

| Gap                                             | Where in magic                     | Upstream candidate                         |
| ----------------------------------------------- | ---------------------------------- | ------------------------------------------ |
| No window attributes / resident loop            | `shell/winit.rs`                   | `launch_with(WindowAttributes)`, show/hide |
| No layer-shell                                  | `shell/layer*.rs`                  | feature `layer-shell`                      |
| No wake from other threads                      | `shell/*`, `daemon.rs`             | `App::waker()`                             |
| No modifiers in `Ctx`                           | `shell/keymap.rs`                  | `Ctx::modifiers()`                         |
| No virtual list / scroll-into-view              | `ui/rows.rs`                       | windowed `list` component                  |
| Selector-based patch cost                       | `ui/doc.rs` (NodeId cache)         | keyed list patch helper                    |
| GPU renderer hard-wired in `window`             | `Cargo.toml` (no default features) | renderer choice                            |
| `system-fonts` forces fontconfig (no musl)      | accepted; doctor check             | optional feature + bundled font            |
| Textarea find / highlight (if T0.4 shows a gap) | `ui/editor.rs`                     | text area API for ranges                   |

## 10. Session split

Nine sessions, at most seven at once. Lanes own disjoint directories, so the repo rule "2-3 parallel
agents" (meant for overlapping files) is met in spirit; with fewer slots run the lanes of wave 1 in the
order C, B, F, H, D, E, G.

| Session | Model  | Wave | Tasks (in order)                                                | Touches                                                                                                         |
| ------- | ------ | ---- | --------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------- |
| A       | opus   | 0    | T0.1, T0.2, T0.3                                                | everything (alone)                                                                                              |
| B0      | opus   | 0    | T0.4 spike (beside A)                                           | `docs/plans/palette-4-spike.md` only                                                                            |
| B       | opus   | 1    | T1.5, T1.6, then T3.3 (after C's T1.7)                          | `magic-palette/src/shell/`, `ui/editor.rs`                                                                      |
| C       | opus   | 1    | T1.1, T1.8, T1.7 (after D's T1.4)                               | `palette-core/src/engine/`, `magic-palette/src/{daemon,app,main}.rs`, `magic/src/cmd/palette/{query,doctor}.rs` |
| D       | sonnet | 1    | T1.4, T1.2, T1.3, T1.9                                          | `magic-palette/src/ui/`, `palette-core/src/{link,settings,sock}.rs`, `fx/`, `magic/…/client.rs`                 |
| E       | sonnet | 1    | T2.2, T2.3, T2.4, T2.5, T2.7, T2.1, T2.6                        | `palette-core/src/modes/`                                                                                       |
| F       | opus   | 1    | T3.1, T3.2                                                      | `palette-core/src/host/`, `magic/src/cmd/palette/{market,plugin_cli,consent}.rs`, `plugins/`                    |
| G       | sonnet | 1    | T4.2, T4.3, T4.4, T4.5, then T4.7, T4.8, T4.11 (after H's T4.1) | `palette-kaihuman/src/formats/`, some `modes/`                                                                  |
| H       | opus   | 1    | T4.1, T4.6, T4.9, T4.10                                         | `palette-kaihuman/src/{gh,auth,braindump}/`, `plugin.rs`, some `modes/`                                         |
| I       | opus   | 2    | T5.1, T5.2, T5.3, T5.4 (opens the PR)                           | tests, docs                                                                                                     |

Haiku: only as read-only `Explore` subagents inside a session (REF lookups); no haiku lane, the ports
need judgement on number formatting and edge cases.

## 11. Stays unverified after the PR (goes into `project.md`)

Hyprland and every real compositor except headless sway; real keyboard seat, IME, fractional scale,
4K hardware; macOS, Windows; real GitHub, DeepL, nmcli, Claude usage endpoint; Secret Service on a
desktop session; kaihuman console login and Chrome native messaging; behaviour parity with the
kaihuman **Rust** backend (source not available, rule 6); `magic-palette` in release archives (owner).
