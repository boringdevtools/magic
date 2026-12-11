# palette, round 2: evaluation and decisions

Input: `palette-1-study.md` (R1), `palette-0-kaihuman-inventory.md` (INV). Output: every decision round 3
needs. No product code changed. Marks: **[V]** verified here 2026-12-11 (source read, crates.io API, or
spike run), **[K]** prior knowledge, **[U]** not verifiable here.

Constraint: all of it lands as **one PR in `boringdevtools/magic`**; no change in the kaihuman repo;
cascivo-blitz gaps are worked around inside magic and listed for upstream (section 9).

## 1. Spike results [V]

Throwaway crate (not committed): cascivo-blitz at `cascivo/cascivo@2dfcdee7`, blitz `=0.3.0-beta.6`,
winit `=0.31.0-beta.4`, `anyrender_vello_cpu 0.19` (softbuffer), `smithay-client-toolkit 0.21.1`.
Machine: 4 vCPU cloud VM, **no GPU**, release + thin LTO + strip. Document: `<input>` + 12 rows, filter
over 5000 strings, 720x460 panel.

| Measurement                                                                        | Result                                                   |
| ---------------------------------------------------------------------------------- | -------------------------------------------------------- |
| winit window, CPU renderer, X11 (Xvfb): process start → 1st frame                  | 18-21 ms; RSS 28 MB                                      |
| same, Wayland xdg_toplevel (sway 1.9 headless, pixman)                             | 22-26 ms; RSS 27-28 MB                                   |
| **layer-shell** overlay 1920x1080 (own SCTK loop + blitz-dom + vello_cpu → wl_shm) | 18-22 ms to first frame; RSS 30 MB; mapped on sway       |
| layer-shell, keystroke → input + resolve + full-output repaint + commit            | 6.5-9 ms (1920x1080, 1 thread, no buffer reuse)          |
| DOM patch + style + layout per keystroke, headless, 12 / 50 / 500 rows             | 0.09 / 0.41 / **27** ms avg                              |
| 5000 row nodes                                                                     | not finished in 3 min: never render the full list        |
| vello_cpu paint of 720x460 + PNG encode                                            | 8.5-9.7 ms (paint alone is less)                         |
| Binary: winit+softbuffer shell / layer shell                                       | 25.0 MB / 20.6 MB                                        |
| Cold build of the stack (release, 4 cores)                                         | 4.5 min from empty; +4 min for the spike bins            |
| `x86_64-unknown-linux-musl` build                                                  | **fails**: `yeslogic-fontconfig-sys` (C lib, pkg-config) |
| Run without `libxkbcommon-x11.so`                                                  | winit panics at start (xkbcommon-dl)                     |

Source facts [V]: `InteractiveDocument: blitz_dom::Document`, so magic can host it in its own loop;
`blitz_shell::WindowConfig::with_attributes(doc, renderer, WindowAttributes)` exists (undecorated,
transparent, level, size all accepted); `BlitzApplication` fields and `View.window` are `pub`, so a
wrapping `ApplicationHandler` works; `BlitzShellProxy::wake_up()` wakes the loop from another thread;
`anyrender_vello_cpu` ships a softbuffer `WindowRenderer`; winit `0.31.0-beta.4` has no layer-shell
(`WindowType` = `Window | Popup`); `cascivo-blitz 0.1.0` **is on crates.io** (R1 said git only);
`blitz-*` is at `0.3.0-beta.7`, cascivo pins beta.6.

Not covered by the spike [U]: Hyprland, real keyboard/pointer/IME (headless sway has no seat keyboard;
keys were injected with `doc.input`), exclusive keyboard focus, HiDPI/fractional scale, 4K repaint, GPU
renderer cold start, `<textarea>` editing, macOS/Windows.

## 2. Critique of round 1

| #   | Finding                                                                                                                                                                                                                      |
| --- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| C1  | Wrong premise: "wgpu init dominates, so resident-only". With the CPU renderer cold start is ~20 ms. The daemon is still needed, but for warm plugins, caches and background sync, not for the window                         |
| C2  | Wrong priority: "A (winit + WM rules) first, layer-shell as a later spike in cascivo". The owner wants Hyprland first-class, kaihuman already has an exclusive-keyboard overlay (INV 1, 9.2), and the spike shows B works    |
| C3  | Wrong: "`WindowConfig` may not take attributes → fork". It does. Wrong: cascivo-blitz "git dep only"                                                                                                                         |
| C4  | Gap: winit on Wayland cannot hide a toplevel (`set_visible` is unsupported there [K]); "hidden window, show on toggle" only works on X11/macOS/Windows. On Wayland the surface must be destroyed and re-created              |
| C5  | Gap: R1 put fixes "in cascivo". That is a second repo and a second PR. Everything needed must be reachable from magic through public blitz/cascivo API (it is: section 1)                                                    |
| C6  | Gap: R1's repo split puts the kaihuman plugin in the kaihuman repo and the default marketplace in a new repo. Both break the one-PR constraint                                                                               |
| C7  | Under-specified: "plugins return data only (items, detail, forms)". kaihuman needs an **editor window** (braindump), background timers, a loopback login listener, a Chrome native-messaging entry point and a CLI           |
| C8  | Weak: WASM "deferred, decide after measuring". For kaihuman the needed host API (HTTPS, keyring, listen socket, spawn, timers, fs) is the whole OS; a sandbox with all of that granted protects nothing. Decide now: no WASM |
| C9  | Weak: "P1 feature inside `crates/magic`" was kept as an option. musl cannot link fontconfig or `dlopen`, and magic forbids `unsafe`; P1 is not buildable for the Linux release target                                        |
| C10 | Missing: release packaging. `magic-release.yml` builds `-p magic` for musl + macOS only and is human-owned (guard). A companion binary does not ship until the owner adds targets                                            |
| C11 | Missing: list cost model. Blitz resolves the whole document per flush; rows must be a fixed small pool (measured: 50 rows fine, 500 not)                                                                                     |
| C12 | Theater: "permissions" in the index for process plugins. Nothing enforces them. Keep them as a consent text and say so; enforce only where the host performs the effect                                                      |
| C13 | Missing: fidelity source. INV lists features, not the static data (symbol table, 463-line unit table, 15 engine URLs, DeepL language list, markdown formats). "ALL functions kept" cannot be proven from INV alone           |
| C14 | Over-scoped for one PR: TUI front end (P3), in-process global hotkey, Windows release, GPU renderer, OS sandbox. Each is cut or reduced to a seam below                                                                      |

## 3. Decisions

Scores 1 (bad) to 5 (good): perf / Wayland+Hyprland / security / effort (5 = little) / cross-OS.

### 3.1 Packaging

| Option                                                       | P   | W   | S   | E   | X   | Note                                                   |
| ------------------------------------------------------------ | --- | --- | --- | --- | --- | ------------------------------------------------------ |
| P1 feature in `crates/magic`                                 | 4   | 2   | 3   | 2   | 1   | musl build fails [V]; +20 MB and +4 min on every build |
| **P2 companion binary `magic-palette`, CLI part in `magic`** | 5   | 5   | 4   | 4   | 4   | glibc/macOS targets; magic stays static                |
| P3 = P2 + TUI front end                                      | 5   | 5   | 4   | 2   | 5   | second UI to keep in parity                            |

**Decision: P2.** Three new workspace crates:

| Crate                     | Kind                | Content                                                                                                                                 |
| ------------------------- | ------------------- | --------------------------------------------------------------------------------------------------------------------------------------- |
| `crates/palette-core`     | lib, UI-free        | manifest + protocol types, prefix/mode engine, matcher, recents, link builder, built-in modes, plugin host (process, JSON lines), paths |
| `crates/palette-kaihuman` | lib                 | the kaihuman plugin: speaks the plugin protocol over stdio; no UI dependency                                                            |
| `crates/magic-palette`    | bin `magic-palette` | daemon, shells (layer, winit), Blitz views, socket server; `--plugin kaihuman` runs the bundled plugin as a child                       |

`crates/magic` gains `cmd/palette.rs` (+ `palette/`): `toggle|show|hide|quit|open <view>` socket client
(starts the daemon when no listener), `plugin`/`marketplace` management, `query --json` (headless, for
tests and scripts), `doctor` lines. It depends on `palette-core` only (serde, toml, sha2, nucleo-matcher:
all pure Rust, musl-safe). Subcommand `magic palette`, alias **`pal`** (free in `main.rs` [V]; `pl` is
avoided: legacy SWI-Prolog binary name).

Release: the PR cannot edit `magic-release.yml`. Until the owner adds
`{x86_64,aarch64}-unknown-linux-gnu` + macOS jobs for `-p magic-palette` (entry in `docs/OWNER_TODO.md`),
install is `cargo install --locked --git https://github.com/boringdevtools/magic magic-palette`;
`magic palette toggle` without the binary prints that line and exits 1. P3 is not built; `palette-core`
being UI-free keeps it possible.

### 3.2 Window shell

| Option                                                    | P   | W   | S   | E   | X   | Note                                                          |
| --------------------------------------------------------- | --- | --- | --- | --- | --- | ------------------------------------------------------------- |
| A winit toplevel + shipped WM rules                       | 4   | 2   | 3   | 5   | 5   | focus not exclusive; cannot hide on Wayland (C4); user config |
| B own SCTK layer-shell loop hosting blitz-dom             | 5   | 5   | 4   | 2   | 1   | spike works [V]; input mapping is ours to write               |
| C `layershellev` 0.19                                     | 4   | 5   | 4   | 3   | 1   | extra dep, still a custom shell; less control over buffers    |
| **D B on wlr-layer-shell compositors, A everywhere else** | 5   | 5   | 4   | 2   | 5   | two shells behind one trait                                   |

**Decision: D.** `trait Shell` in `magic-palette` (`show(view)`, `hide`, `redraw`, `wake`); selection at
start: Wayland + `zwlr_layer_shell_v1` global present → `shell/layer.rs`; else `shell/winit.rs`
(blitz-shell, softbuffer). `MAGIC_PALETTE_SHELL=layer|winit` overrides.

- Layer shell (Hyprland, sway, river, niri, KDE): overlay layer, namespace `magic-palette`, anchor all
  edges, exclusive zone -1, `KeyboardInteractivity::Exclusive`, click outside the panel closes (parity
  INV 9.2). It also creates the plain xdg_toplevel for editor views (SCTK `Window`), so winit is not
  loaded on these compositors. Hide = destroy the surface, keep the document.
- winit shell (X11, GNOME, macOS, Windows): undecorated, transparent, always-on-top, centered. Hide =
  `set_visible(false)` on X11/macOS/Windows, drop the window on Wayland. `magic doctor` prints
  float/pin/stayfocused rules for compositors without layer-shell where they exist.
- Shell owns: keyboard (xkb → `keyboard_types::Key` + modifiers), pointer, scroll, scale, clipboard,
  key repeat, IME (`zwp_text_input_v3`: preedit + commit forwarded as Blitz IME events).
- Repaint only the panel rectangle (`paint_scene` takes offsets) and damage only that; the dim
  background is painted once per show. Buffers are reused (the spike allocated one per frame).

### 3.3 Renderer

| Option                              | P   | W   | S   | E   | X   | Note                                                       |
| ----------------------------------- | --- | --- | --- | --- | --- | ---------------------------------------------------------- |
| **vello_cpu** (softbuffer / wl_shm) | 4   | 5   | 5   | 5   | 5   | measured; no driver or GPU init; works in VMs and over RDP |
| vello GPU (wgpu 30)                 | ?   | 4   | 3   | 4   | 4   | cold start unmeasured [U]; +wgpu in binary and RSS         |

**Decision: CPU only.** No `wgpu` in the dependency tree. Revisit only if 4K panel repaint misses the
budget; first lever is `vello_cpu/multithreading`.

### 3.4 Process model

**Decision: resident daemon, started on demand** (C1). Socket `$XDG_RUNTIME_DIR/magic/palette.sock`
(mode 0600, dir 0700; fallback `$TMPDIR/magic-<uid>/`), one line `<cmd> <sent_at_ms>\n`, commands
`toggle show hide quit daemon open <view>` (INV 9.1; `braindump` becomes `open kaihuman.braindump`).
Reply: one line `ok` or `err <text>`. The client measures show latency from `sent_at`
(`--debug` prints it). Second daemon start = socket connect succeeds → exit 0. Stale socket (connect
refused) is unlinked. Windows named pipe: deferred with the Windows target. No tray. Hotkey: the
compositor or DE binds `magic palette toggle` (doctor prints the Hyprland/sway line); no in-process
global hotkey in v1 (C14).

### 3.5 Plugin runtime

| Option                                         | P   | W   | S   | E   | X   | Note                                       |
| ---------------------------------------------- | --- | --- | --- | --- | --- | ------------------------------------------ |
| WASM (wasmtime 51 / wasmi 2.0)                 | 4   | 5   | 4   | 1   | 5   | C8; guest toolchain; big host API          |
| Native dylib                                   | 5   | 5   | 1   | 2   | 1   | needs `unsafe`; crash kills host           |
| Embedded script                                | 4   | 5   | 4   | 2   | 5   | a new language runtime for one consumer    |
| **Declarative TOML + process with JSON lines** | 4   | 5   | 3   | 4   | 4   | any language; crash isolated; data-only UI |

**Decision:** three runtimes, one item/action model.

| `runtime`     | What                                                                                               | Trust                                                     |
| ------------- | -------------------------------------------------------------------------------------------------- | --------------------------------------------------------- |
| `declarative` | TOML only: modes with static items, URL templates (`{query}`), copy text, argv templates           | host performs every effect; permissions are enforced      |
| `exec`        | long-lived child, JSON lines on stdin/stdout, stderr → daemon log; argv from the manifest          | user privileges; consent + sha256 pin; permissions = text |
| `bundled`     | same protocol, child = `magic-palette --plugin <name>`; code ships inside the magic-palette binary | as trusted as magic itself; still off until enabled       |

Built-in modes (section 6) are Rust in `palette-core`, in-process, behind the same `Mode` trait the
plugin host implements, so the UI sees one interface. kaihuman is `bundled` now and can become `exec`
with a release asset later without a protocol change. Children start lazily on the first query of one of
their modes (or at daemon start when the manifest sets `background = true`), are killed after
`idle_secs` (default 300; never while `background`), and get at most 1 restart per minute.

### 3.6 Plugin UI

**Decision: data only, host-rendered**, four view kinds: `list` (items, sections, badges, children),
`prompt` (steps: text, masked, choice, confirm-word), `detail` (plain text / small markdown subset),
`editor` (text area + status line + declared key bindings, C7). No plugin HTML, CSS or script reaches
Blitz. Plugins never get window handles or raw key events.

### 3.7 Marketplace

| Option                                             | P   | W   | S   | E   | X   |
| -------------------------------------------------- | --- | --- | --- | --- | --- |
| Copy teach's git/index/lock code                   | 5   | 5   | 3   | 3   | 5   |
| Move it to a shared `src/market/` (refactor teach) | 5   | 5   | 4   | 2   | 5   |
| **Reuse in place: palette calls teach's modules**  | 5   | 5   | 4   | 4   | 5   |

**Decision: reuse in place.** `cmd/palette/market.rs` calls `cmd::teach::{git, store}` and
`index::{normalize_url, check_ref, check_market_name}` (made `pub(crate)` where needed); only functions
that hard-code `teach` paths get a parameter. No file moves (repo rule: no drive-by refactor).

- Config `$XDG_CONFIG_HOME/magic/palette.toml`: `default = true`, `[[marketplace]] name,url,ref`,
  `[plugins] enabled = [...]`, built-in mode switches, theme.
- Index `palette-index.toml` (schema 1) at the marketplace root: `[[plugin]] name, path, runtime,
  summary, version, sha256` (sha256 of the canonical file list + contents under `path`).
- **Default marketplace = `boringdevtools/magic` itself** (C6): `palette-index.toml` at the repo root,
  plugins under `plugins/<name>/`. `MAGIC_PALETTE_DEFAULT_URL` overrides; moving to an own repo later is
  a URL change.
- Installed: `$XDG_DATA_HOME/magic/palette/plugins/<market>/<name>/` + `…/palette/lock.toml` (url,
  40-hex commit, sha256). The daemon re-hashes at plugin start; mismatch = plugin not started, one
  item "plugin <name>: files changed, run `magic palette plugin update`" (exit 4 in the CLI).
- Rules: nothing from a plugin runs at install or update; update never auto-applies; consent shows
  runtime, argv, declared permissions, commit, diff (`git diff --no-index`), tty `y/N` or `--yes`;
  `exec` argv[0] must be relative to the plugin dir or a bare interpreter name from a fixed list
  (`sh bash python3 node deno bun`); an installed plugin is disabled until `plugin enable`.
- CLI: `magic palette marketplace add|list|remove`, `plugin install|update|remove|enable|disable|list|
  lint [dir]`, `plugin run <name> -- <args>` (passes argv to the plugin's `cli` entry).

### 3.8 Remaining R1 questions

| Q                 | Decision                                                                                                                                                                         |
| ----------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Blitz fallback UI | none in v1; `magic palette query --json` is the seam (C14)                                                                                                                       |
| Windows           | code is `cfg`-gated and must compile with the winit shell; no release target, no named pipe, untested → documented as unsupported for now                                        |
| macOS             | winit shell, plain always-on-top borderless window (activates the app); non-activating `NSPanel` needs `unsafe`: later. Untested here                                            |
| Lints             | new crates inherit `unsafe_code = "forbid"`; spike needed no `unsafe`                                                                                                            |
| Theme             | cascivo theme by name in `palette.toml` (default `dark`); UI built from raw HTML + cascivo stylesheet (`cascivo_html::stylesheet`), not `.cv`, so row markup is fully controlled |
| Blur              | compositor rule on namespace `magic-palette` (doctor prints it)                                                                                                                  |

## 4. Plugin manifest (draft, schema 1)

`plugin.toml` in the plugin directory. Caps: file ≤ 64 KiB, ≤ 40 modes, ≤ 500 static items.

```toml
schema = 1
name = "kaihuman" # [a-z0-9-]{1,32}; mode ids are "<name>.<id>"
version = "0.1.0"
summary = "GitHub repo as a personal datastore: bookmarks, prompts, ideas, braindumps"
runtime = "bundled" # declarative | exec | bundled
exec = [] # exec only: ["./bin/plugin"] or ["python3", "main.py"]
background = true # start with the daemon (sync timers); default false
idle_secs = 300
protocol = 1

[permissions] # shown at consent; enforced only for runtime = "declarative"
net = ["api.github.com", "app.kaihuman.com"]
run = ["xdg-open", "wl-copy", "notify-send"]
secrets = ["github-token"] # host keyring entries, namespaced magic-palette/<plugin>/<name>
listen = "127.0.0.1" # loopback login callback
fs = ["$XDG_DATA_HOME/kaihuman", "$XDG_STATE_HOME/kaihuman", "$XDG_CACHE_HOME/kaihuman"]

[[mode]]
id = "bookmarks"
prefix = "b" # ">b"; a prefix that is a prefix of another needs a space (INV 2)
title = "Bookmarks"
main = true # also contributes to the unprefixed search
submit = false # true: query sent on Enter only (translate, capture, files)
history = false # true: plugin supplies items for the empty query

[[mode]] # declarative example (other plugin)
id = "npm"
prefix = "n"
title = "npm"
url = "https://www.npmjs.com/search?q={query}"

[[action]] # global actions list
id = "sync-now"
title = "Sync with GitHub now"

[[view]]
id = "braindump" # `magic palette open kaihuman.braindump`
kind = "editor"
window = { title = "kaihuman-braindump", width = 760, height = 520 }

[cli] # `magic palette plugin run kaihuman -- login --paste`
commands = ["login", "logout", "native-host"]
```

Lint (`plugin lint`, also run at install): unknown keys = error; prefix clash with a built-in or an
enabled plugin = error at enable, the later plugin loses; URL templates must be `https://` (or
`http://localhost`) and contain `{query}` only in path/query; argv templates substitute whole arguments
only (no shell); `fs` entries must start with an XDG variable or `$HOME/`.

## 5. Protocol (draft, version 1)

JSON lines, UTF-8, one object per line, ≤ 1 MiB per line, `"v":1` only in `hello`. Unknown fields are
ignored; unknown `type` = `error` reply. Request ids are host-chosen integers; a newer `query` for the
same mode cancels the older one (plugin may still answer; host drops stale ids).

Host → plugin:

| `type`     | Fields                                                             | Meaning                                                     |
| ---------- | ------------------------------------------------------------------ | ----------------------------------------------------------- |
| `hello`    | `v`, `host`, `locale`, `dirs{config,data,state,cache}`, `caps[]`   | first line; plugin answers `ready`                          |
| `query`    | `id`, `mode`, `text`, `submit`                                     | as-you-type or Enter (`submit`)                             |
| `children` | `id`, `item`                                                       | Tab / Right at end on an item with `children`               |
| `action`   | `id`, `item?`, `action`, `inputs{}`                                | Enter, secondary action, or finished prompt                 |
| `editor`   | `view`, `event` (`open` `changed` `key` `hidden`), `text?`, `key?` | editor view events; `changed` is debounced 400 ms           |
| `cli`      | `id`, `argv[]`, `tty`                                              | `plugin run`; plugin replies `cli_out` lines + `done{code}` |
| `event`    | `name` (`show` `hide` `tick`)                                      | `tick` every 30 s while `background`                        |
| `cancel`   | `id`                                                               |                                                             |
| `shutdown` |                                                                    | then SIGTERM after 2 s                                      |

Plugin → host:

| `type`   | Fields                                                                                                                   |
| -------- | ------------------------------------------------------------------------------------------------------------------------ |
| `ready`  | `modes[]?`, `contribute{engines[],assistants[],tools[]}?` (link providers merged into built-in lists)                    |
| `items`  | `id`, `items[]`, `more` (stream), `replace`, `empty_text?`                                                               |
| `prompt` | `id`, `steps[{name,label,kind: text \| masked \| choice \| confirm,choices?,word?}]` → host sends `action` with `inputs` |
| `detail` | `id`, `title`, `text`, `format` (`plain` `md`)                                                                           |
| `editor` | `view`, `text?`, `status?`, `title?`, `list[]?` (Ctrl+O switcher)                                                        |
| `effect` | `id?`, `do` + args: see below                                                                                            |
| `error`  | `id?`, `message`                                                                                                         |

Item: `{id, title, subtitle?, icon?, badge?{text,tone:ok|warn|bad|info}, section?, score?, children?,
actions?[{id,title,key?}], copy?, url?}`. `score` absent = host fuzzy-ranks; present = plugin order kept.

Effects (the only way a plugin touches the desktop; each maps to a `permissions` entry):
`open_url{url}`, `copy{text, keep?}` (survives hide), `notify{title,body}`, `run_terminal{argv}`
(`$TERMINAL`, default ghostty then foot/kitty/alacritty; `[exit N]` pause, INV 9.6),
`run_background{argv, notify}`, `secret_get{name}` / `secret_set{name}` (set always goes through a host
masked prompt; the value is never in a manifest), `save_as{suggested, text}` (host dialog, never
overwrites), `hide`, `open_view{view}`, `set_query{text}`, `refresh{mode}`.
`exec`/`bundled` plugins do their own network and file IO; `declarative` ones have only effects.

## 6. kaihuman feature mapping

Every INV row. **core** = host engine (`palette-core` + `magic-palette`), **builtin** = in-process mode in
`palette-core` (switchable in `palette.toml`), **kh** = `palette-kaihuman`.

| INV item                                                                                               | Target     | Note                                                                                                                                                                     |
| ------------------------------------------------------------------------------------------------------ | ---------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Daemon + toggle client, socket line protocol, auto-start, latency from `sent_at` (1, 9.1)              | core       | client in `magic`; socket path changes to `magic/palette.sock`                                                                                                           |
| Layer-shell overlay, exclusive keyboard, click-outside, fallback window (1, 9.2)                       | core       | 3.2                                                                                                                                                                      |
| Braindump as a second normal window titled `kaihuman-braindump` (1, 5)                                 | core + kh  | core: `editor` view + window title from manifest; kh: content                                                                                                            |
| Prefix grammar `>x`, longer-prefix-needs-space rule, `?` help (2, 9.3)                                 | core       | help lists built-ins + enabled plugins                                                                                                                                   |
| Keys: Esc, Up/Down wrap, Tab/Right children, Backspace-on-empty, Enter, Ctrl/Cmd+S, Ctrl/Cmd+Enter (2) | core       | handled in the shell before the document (section 9)                                                                                                                     |
| Recents: global last 10, per-mode ids (2)                                                              | core       | `$XDG_STATE_HOME/magic/palette/recents.json`, atomic                                                                                                                     |
| Children submenus, multi-step prompts, masked input, choices (2, 4)                                    | core       | `children`, `prompt`                                                                                                                                                     |
| Async load, background refresh, tone/age badges (9.3)                                                  | core       | `items.more`, `refresh`, `badge.tone`                                                                                                                                    |
| Submit-on-Enter modes, history on empty query (9.3)                                                    | core       | `mode.submit`, `mode.history`                                                                                                                                            |
| Inline offers in main search (Capture, Search files, conversions)                                      | core       | any mode with `main = true` contributes rows                                                                                                                             |
| Styling / placement center                                                                             | core       | cascivo theme instead of shadow DOM                                                                                                                                      |
| Web search fallback, 15 engines, first = default (2)                                                   | builtin    | defaults in `palette-core`; user list in `palette.toml`; kh adds via `contribute`                                                                                        |
| `buildLinkUrl`: `{query}` in URL + params, `empty` fallback, `+` encoding (9.5)                        | core       | pure fn + table tests                                                                                                                                                    |
| `a` ask AI (5 assistants, also copies the question)                                                    | builtin    |                                                                                                                                                                          |
| Link tools `m n i` (Maps, npm, IMDb)                                                                   | builtin    | declarative defaults                                                                                                                                                     |
| Link tools `l e` (Tsuga, LEO) and "more from settings"                                                 | kh         | via `contribute` from `.kh/command-palette.settings.json` (5 min cache)                                                                                                  |
| `k` convert (colors, bases, arithmetic, timestamps, units, px/cm, case, lorem)                         | builtin    | needs the source tables (C13)                                                                                                                                            |
| `s` symbols/emoji/kaomoji                                                                              | builtin    | needs the source table (C13)                                                                                                                                             |
| `o` local files (names, `c:`, `a:`, limits, exclusions, open / folder / terminal)                      | builtin    | fd/find, rg/grep command lines as INV 9.6                                                                                                                                |
| `w` Wi-Fi (nmcli)                                                                                      | builtin    | Linux only; hidden elsewhere                                                                                                                                             |
| `t` DeepL translate, key chain env > envvars file > keyring, last 20                                   | builtin    | keyring entry readable under both old (`kaihuman-palette`/`deepl-api-key`) and new name                                                                                  |
| Action "Set the DeepL API key..."                                                                      | builtin    | masked prompt → `secret_set`                                                                                                                                             |
| `x` runner: Copy / Run in terminal / Run in background + notify                                        | core       | effects `copy`, `run_terminal`, `run_background`                                                                                                                         |
| `x` `.commands.md` library, `{{name}}` prompts, 5 min cache                                            | kh         |                                                                                                                                                                          |
| `c` Claude Code (repo from eee history, opens claude.ai/code URL)                                      | builtin    | reads magic's own eee history; `EEE_HISTORY_FILE` honoured                                                                                                               |
| `u` Claude usage (OAuth usage endpoint, token refresh, writes `.credentials.json`)                     | kh         | stays private to the plugin, off unless configured: it reuses another product's OAuth client and rewrites its credentials file; not suitable as a generic magic built-in |
| `b` bookmarks + main-search bookmarks, ETag, 1 h cache, bg refresh                                     | kh         | fuzzy ranking by host (`score` absent)                                                                                                                                   |
| Tab = repo code search (`/search/code`)                                                                | kh         | `children` on the main-search row                                                                                                                                        |
| `p` prompts (`*.prompts.md`)                                                                           | kh         |                                                                                                                                                                          |
| `r` repos + Tab sub-pages, ranked by eee counts                                                        | kh         | shares the GitHub client and token; split into a `github` plugin later                                                                                                   |
| `g` GitHub search, `gw` GitHub work                                                                    | kh         | same                                                                                                                                                                     |
| `f` repo files: todo, action log, events, prompts, commands; open or add entry                         | kh         |                                                                                                                                                                          |
| `d` braindumps list, New, search, Open/Delete (type DELETE), old local dumps (25)                      | kh         | `prompt` kind `confirm` with `word = "DELETE"`                                                                                                                           |
| Braindump editor: autosave 400 ms, sync timers, reconciliation, keep-both, status line (5)             | kh         | on `editor.changed` / `tick`; data dirs unchanged (`$XDG_DATA_HOME/kaihuman/braindumps/...`)                                                                             |
| Braindump keys: Esc, Ctrl+N, Ctrl+O, Ctrl+Enter, Ctrl+I promote, Ctrl+F find (5)                       | core + kh  | find + highlight = host editor feature; others = `editor.key` → plugin                                                                                                   |
| Save-as dialog, never overwrite, `suggested_filename`                                                  | core + kh  | effect `save_as` (rfd via blitz-shell on winit; path prompt on the layer shell)                                                                                          |
| `q` capture to `.kh/raw/`, create-only                                                                 | kh         |                                                                                                                                                                          |
| `id` ideas (list, search, New idea, `slug: text` log)                                                  | kh         |                                                                                                                                                                          |
| Business capture (`todo acme:`, `log acme:`, `timer`, `stop timer`)                                    | kh         | main-search offers                                                                                                                                                       |
| Actions: Add a note, Switch repository, Sync now, Open console, Log in with console (4)                | kh         | `[[action]]`                                                                                                                                                             |
| CLI `login [--paste] [--repo]`, `logout` (4, 6)                                                        | kh         | `magic palette plugin run kaihuman -- login`; loopback POST callback with state, 5 min                                                                                   |
| Token store: keyring `kaihuman-palette`/`github-token`, env `KAIHUMAN_GITHUB_TOKEN` (6)                | kh         | same entry names, so an existing login keeps working                                                                                                                     |
| GitHub client: endpoints, ETag, `KAIHUMAN_GITHUB_API`, write allowlists (6, 7, 9.8)                    | kh         | `ureq` (already in magic) instead of reqwest                                                                                                                             |
| Console deep links, repo choice `kaihuman/palette.json`                                                | kh         |                                                                                                                                                                          |
| Chrome native host `com.kaihuman.palette`, `SYNC_REPO`, manifest install, lifosy migration (6)         | kh + core  | `magic-palette` dispatches `argv[1] = chrome-extension://…` to the bundled plugin; host name unchanged                                                                   |
| Local caches/state under `$XDG_*/kaihuman/` (7)                                                        | kh         | paths unchanged: old and new app can run side by side                                                                                                                    |
| CLI `toggle show hide quit daemon braindump`                                                           | core       | `magic palette …`; `braindump` = `open kaihuman.braindump`                                                                                                               |
| Browser-only: `tabs`, `tabs-save`, `import-chrome-bookmarks`                                           | not ported | hidden on desktop today (INV 3)                                                                                                                                          |
| `GDK_BACKEND` workaround, webview bridge, Tauri dialog                                                 | dropped    | INV 9.11                                                                                                                                                                 |

Compatibility promise: same repo files and formats (INV 7), same keyring entries, same XDG state, same
native-host name. User-visible changes: binary and bind name (`magic palette toggle`), socket path.

## 7. Performance budgets

Reference: 1920x1080 at scale 1, 4 cores, CPU renderer. Enforced by an ignored-by-default release test
that prints the numbers; CI asserts at 3x the budget (shared runners are noisy).

| Metric                                         | Budget                                          | Measured (section 1)             | Lever                                                            |
| ---------------------------------------------- | ----------------------------------------------- | -------------------------------- | ---------------------------------------------------------------- |
| `magic palette toggle` → frame, daemon running | ≤ 30 ms p95                                     | surface + first paint ≈ 10-12 ms | document kept resolved while hidden; panel-rect paint            |
| Cold: toggle → frame, daemon not running       | ≤ 150 ms                                        | 18-26 ms without plugins/themes  | plugins and caches load after the first frame                    |
| Key → frame, built-in modes                    | ≤ 8 ms                                          | 0.1-0.4 ms DOM + ≤ 7 ms paint    | ≤ 50 pooled row nodes, node ids not selectors, panel-rect damage |
| Plugin results after query                     | first rows ≤ 50 ms local, streamed              | -                                | persistent child; host shows built-in rows at once               |
| Fuzzy match 10k candidates                     | ≤ 2 ms                                          | -                                | `nucleo-matcher 0.3.1`, precomputed lowercase                    |
| Daemon idle RSS (no plugin child)              | ≤ 60 MB                                         | 28-30 MB + buffers               | one reusable buffer per surface, dropped on hide                 |
| Idle CPU                                       | 0 wakeups/s hidden, except plugin `tick` (30 s) | -                                | blocking dispatch, no animation timers                           |
| `magic-palette` binary                         | ≤ 30 MB                                         | 20.6-25 MB                       | no wgpu, no devtools, `file-dialog` only in the winit shell      |
| `magic` binary growth                          | ≤ 1 MB                                          | -                                | only `palette-core`                                              |

Rules that follow: never more than 50 row nodes in the document (C11); results beyond are windowed by
moving the data, not the DOM; no CSS transitions on rows; images/icons decoded off-thread and cached by
path + mtime.

## 8. Risks and mitigations

| #   | Risk                                                                                             | Mitigation                                                                                                                                                                                                                                                                                                                                 |
| --- | ------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| R1  | Fidelity: static tables and formats are not in INV and the kaihuman repo is not attachable (C13) | **Round 3 input**: orchestrator exports `convert.ts`, `units.ts`, `symbols.ts`, `palette-settings.ts` defaults, `packages/formats` (prompts, commands, ideas, entries, braindumps, business) and their tests into `docs/plans/palette-fixtures/`. Without them those rows ship as "re-implemented from the description", marked unverified |
| R2  | Size: ≈ 5.5k Rust + 7k TS to port, plus shells, host and marketplace, in one PR                  | commit slices S0-S5 (section 10), each green; kaihuman modes ordered by use; any row not done is listed in the PR body, not silently dropped                                                                                                                                                                                               |
| R3  | Layer shell input is new code: xkb, repeat, IME, fractional scale, multi-output                  | SCTK seat/keyboard helpers; headless-sway smoke test; `MAGIC_PALETTE_SHELL=winit` escape hatch; Hyprland check is manual [U]                                                                                                                                                                                                               |
| R4  | Blitz + winit betas, exact pins, cascivo behind by one beta                                      | pin via `cascivo-blitz = "=0.1.0"` and its blitz versions only; all Blitz use behind `magic-palette/src/ui/`; Renovate grouped, manual                                                                                                                                                                                                     |
| R5  | Blitz `<textarea>` / selection / IME quality unknown [U]                                         | T0 spike before the editor view: type, select, paste, CJK preedit. Fallback: braindump opens `$EDITOR` in a terminal on the autosave file; sync logic is unaffected                                                                                                                                                                        |
| R6  | Companion binary not in releases (C10)                                                           | OWNER_TODO entry with the exact matrix lines; `cargo install --git` documented; toggle prints the hint                                                                                                                                                                                                                                     |
| R7  | glibc runtime libs: fontconfig, xkbcommon(-x11), wayland                                         | `magic doctor` checks them and names the distro package; winit panic without xkbcommon-x11 is caught at shell selection                                                                                                                                                                                                                    |
| R8  | Plugin = arbitrary code with user privileges; permissions not enforced for `exec`                | off by default, consent with argv + diff, sha256 pin re-checked at start, no code at install, secrets only via host keyring namespace. Later: Landlock (safe crate) for `fs`, no-network namespace when `net` is empty                                                                                                                     |
| R9  | Socket abuse by another local user                                                               | runtime dir 0700 + socket 0600; commands carry no payload except a view id checked against manifests                                                                                                                                                                                                                                       |
| R10 | Secrets in logs or protocol traces                                                               | `secret_*` values never logged; `--debug` protocol dump redacts `inputs` of masked steps and `secret_get` replies                                                                                                                                                                                                                          |
| R11 | 4K / fractional scale repaint over budget                                                        | panel-rect paint (720x460 logical → ≤ 2.1 MP at 2x); `multithreading` feature; measured in T0 on a 3840x2160 headless output                                                                                                                                                                                                               |
| R12 | Two shells drift                                                                                 | all behaviour in `palette-core` + `ui/`; shells only translate events; same headless UI tests run for both                                                                                                                                                                                                                                 |
| R13 | macOS / Windows unverified, no CI for them here                                                  | compile check only if the template CI has those runners; documented as untested                                                                                                                                                                                                                                                            |
| R14 | Claude usage mode touches another tool's credentials                                             | plugin-private, opt-in, 0600 write-back kept, failure never deletes the file                                                                                                                                                                                                                                                               |
| R15 | New crates in a hull monorepo need `package.json` + `AGENTS.md` (turbo tasks)                    | add with the `add-piece` skill (rust-tool), not by hand                                                                                                                                                                                                                                                                                    |

## 9. cascivo-blitz gaps: workaround now, upstream later

| Gap                                           | Workaround inside magic                                                                    | Upstream to cascivo later                       |
| --------------------------------------------- | ------------------------------------------------------------------------------------------ | ----------------------------------------------- |
| One blocking `launch_document`, no attributes | own shells; `App::build()` → `InteractiveDocument` hosted by blitz-shell or the layer loop | `launch_with(WindowAttributes)`, `Shell` hook   |
| No hide/show, no resident loop                | shell keeps the document, drops/recreates the surface                                      | window handle with `show/hide`                  |
| No wake from other threads                    | `BlitzShellProxy::wake_up` / calloop channel, then `poll()`                                | `App::waker()`                                  |
| No modifiers in `Ctx`                         | shell maps keys to a `PaletteKey` enum before dispatch; the `<input>` only gets text edits | `Ctx::modifiers()`                              |
| No virtual list / scroll-into-view            | 50-node row pool, windowed data, no scroll container                                       | `list` component with windowing                 |
| GPU renderer hard-wired in `window` feature   | depend with `default-features = false`, use `anyrender_vello_cpu` directly                 | renderer choice in the `window` feature         |
| `system-fonts` forced (fontconfig C lib)      | accept on glibc; doctor check                                                              | optional feature + bundled font (unblocks musl) |
| Layer-shell                                   | `shell/layer.rs` in magic                                                                  | `cascivo-blitz` feature `layer-shell`           |
| Selector-based `set_text` cost                | cache `NodeId`s, patch through `Dom`                                                       | keyed list patch helper                         |

Nothing is vendored or forked; every workaround uses public API verified in section 1.

## 10. Test strategy and slices

| Layer               | How                                                                                                                                                                                    |
| ------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `palette-core` pure | table tests: prefix grammar, key → command, link builder, ranking, recents, convert/units, nmcli parsing, manifest lint                                                                |
| Protocol            | golden JSON lines per message (`tests/fixtures/palette/*.jsonl`); unknown-field and oversize-line cases                                                                                |
| Plugin host         | fake plugin shell script (`tests/it/bin/fakeplugin`): lazy start, cancel, crash + restart limit, idle kill, hash mismatch                                                              |
| Marketplace         | local bare repos as in `tests/it/teach_market.rs`: install, update diff, enable/disable, lock mismatch = exit 4                                                                        |
| kaihuman plugin     | fake GitHub server via `KAIHUMAN_GITHUB_API` (pattern of `tests/it/slack.rs`): ETag, allowlists, create-only, braindump reconciliation table, login callback with state; temp XDG dirs |
| UI                  | headless `InteractiveDocument`: `input`, `press_with`, assert DOM text / selected row / view kind; no pixel goldens                                                                    |
| Shells              | smoke: headless sway (`WLR_BACKENDS=headless`) + Xvfb, toggle → first frame, skipped when the tool is absent                                                                           |
| CLI                 | `magic palette query --json`, socket client against a test listener, exit codes (0 ok, 1 error, 2 usage, 4 integrity)                                                                  |
| Perf                | section 7 test, numbers in the PR body                                                                                                                                                 |

Unverifiable here and to be listed as such in project notes: Hyprland, real IME, macOS, Windows, real
GitHub/DeepL/nmcli, keyring on a desktop session, Chrome native messaging.

Commit slices inside the one PR (round 3 turns these into tasks with files and tests):

| Slice | Content                                                                                                                             |
| ----- | ----------------------------------------------------------------------------------------------------------------------------------- |
| S0    | crates via add-piece; `palette-core` engine + protocol + manifest; `magic palette query --json`; T0 spikes (textarea/IME, 4K paint) |
| S1    | `magic-palette`: UI views, winit shell, layer shell, socket, toggle client, doctor                                                  |
| S2    | built-in modes (search, ask, tools, convert, symbols, files, wifi, translate, claude code)                                          |
| S3    | plugin host (declarative, exec, bundled), marketplace CLI, in-repo default index                                                    |
| S4    | `palette-kaihuman`: GitHub client, auth, bookmarks, prompts, commands, files, ideas, capture, business, GitHub modes, usage         |
| S5    | editor view + braindumps, native host, docs (`project.md`, site docs, OWNER_TODO), perf numbers                                     |

## 11. Inputs for round 3

1. Source fixtures from kaihuman (R1 list). Blocking for "all functions kept" on convert, symbols,
   formats.
2. Owner: accept P2 (companion binary; bends "single binary" for the GUI only) and the OWNER_TODO
   release change.
3. Owner: confirm `u` (Claude usage) stays plugin-private and opt-in.
