# palette, round 1: study

Goal: generic cross-OS command palette in `magic`, pure Rust, UI on Blitz via `cascivo-blitz`,
GitHub-based plugins (default + user marketplaces); kaihuman's palette becomes one plugin.

Evidence tags: **[V]** read in code here, **[S]** fetched web source, **[K]** prior knowledge, not
re-checked, **[U]** unknown. Nothing in this round was built or measured.

## 0. Blocker: kaihuman inventory not done

Attaching `kaihuman-hq/kaihuman` was denied in this session, so `apps/desktop-palette` and
`packages/palette` were **not read**. Study item (1) is open: no feature list, no deps/APIs, no
proof that "all current functions stay available". Sections 5 and 6 give the split rule and the
checklist to fill once the repo is readable. Round 2 must not fix the plugin API before that.

## 1. cascivo-blitz (cascivo/cascivo, `crates/cascivo-blitz`) [V unless tagged]

| Topic     | Finding                                                                                                                                                                                                                                                    |
| --------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| What      | `.cv` DSL or raw HTML → `cascivo-html` → Blitz `HtmlDocument`; Rust closures, no JS, no Dioxus                                                                                                                                                             |
| API       | `App::{from_cv,from_html}.on(selector, Event, FnMut(&mut Ctx))`, `bind_text/attr/class`, `reactive::{Signal,Computed,Effect}` (single thread, `Rc`), `InteractiveDocument` (headless click/press/input/screenshot/audit), `launch_document(impl Document)` |
| Pins      | blitz-* `=0.3.0-beta.6`, winit `0.31.0-beta.4`, vello 0.12, wgpu 30, parley 0.13, stylo 0.24, taffy 0.16; Rust ≥ 1.91; git dep only (not on crates.io)                                                                                                     |
| Features  | `window` (blitz-shell + GPU Vello), `screenshot` (vello_cpu PNG), `cli`                                                                                                                                                                                    |
| Window    | One path: `launch_document` creates default event loop, one `WindowConfig`, blocks until close. No window attributes exposed at all                                                                                                                        |
| Input     | `KeyDown/KeyUp/Input/Click/Focus/Blur`, `ctx.key()`, `ctx.input_value()`; **modifiers not exposed in `Ctx`**; native `<input>` editing from Blitz                                                                                                          |
| Lists     | No list component, no virtualization, no scroll-into-view; `.cv-select` roving nav is the nearest model                                                                                                                                                    |
| Updates   | Patches flushed after each event; whole-doc style+layout resolve per flush; change outside an event shows only on next event/`poll`                                                                                                                        |
| Perf docs | None (no size, cold start or frame numbers)                                                                                                                                                                                                                |

Gaps for a palette:

| Need                                                   | State                                        | Where to fix                                                                                                        |
| ------------------------------------------------------ | -------------------------------------------- | ------------------------------------------------------------------------------------------------------------------- |
| Undecorated, transparent, always-on-top, size/position | absent                                       | cascivo-blitz: pass `WindowAttributes` (if blitz-shell `WindowConfig` takes them: **[U]**, read blitz-shell source) |
| Hide/show without exit, resident loop                  | absent                                       | cascivo-blitz: non-blocking handle or own loop over blitz-shell                                                     |
| Wake from background thread (async results)            | absent; signals are `!Send`                  | cascivo-blitz: channel + `BlitzShellProxy` embedder event, drained in `poll`                                        |
| Modifiers in handlers (Ctrl+K, Alt+1)                  | absent                                       | cascivo-blitz `Ctx`                                                                                                 |
| Virtual list + scroll selected into view               | absent                                       | cascivo-blitz component, or palette renders top N rows only                                                         |
| CPU window renderer (no GPU / fast start)              | absent, GPU Vello hard-coded                 | cascivo-blitz option                                                                                                |
| Layer-shell                                            | absent; impossible through winit             | separate shell (section 2)                                                                                          |
| Global hotkey, tray, icon-theme lookup, image cache    | absent                                       | palette (not a UI-kit job)                                                                                          |
| Blur / `backdrop-filter`                               | not with Vello **[S, cascivo research doc]** | compositor rule (Hyprland `layerrule`/`windowrule`)                                                                 |
| IME composition                                        | Blitz calls winit IME; quality **[U]**       | test with CJK                                                                                                       |

## 2. Blitz maturity, Wayland, hotkeys

- Blitz: self-described beta, "many bugs and missing features" [S]. blitz-shell `0.3.0-beta.7`
  (2026-12-09), a beta every 1-3 weeks, winit pinned to `=0.31.0-beta.5` [S]. Stable is 0.2.3.
  AccessKit on by default [S]. `overflow:auto` unsupported, `overflow:scroll` works [S, cascivo doc].
- Cold start, RSS, binary size, transparency, multi-window: **no figures anywhere [U]**. Must measure.
- winit has **no layer-shell**: issue #2582 open (P-low); PR #4044 open since 2024-12, changes
  requested, waits on the wayland backend split [S].
- blitz-shell is tied to winit, but blitz-dom is shell-agnostic (`ShellProvider` trait) and paint
  goes through anyrender; a custom smithay-client-toolkit shell is feasible in design, no known
  project does it [S/U].
- GlobalShortcuts portal: Hyprland (ignores suggested triggers, user binds by hand), KDE, GNOME
  since 2025; not wlroots/sway [S]. X11 `XGrabKey`, macOS/Windows via `global-hotkey` crate [K].
- Only timing found: Walker ~14-16 ms cold vs 0.8-2.1 ms as a service [S, vendor, old]. A wgpu
  app started per keypress will be dominated by GPU init [K] → resident process.
- macOS: winit makes `NSWindow`, not a non-activating `NSPanel`; needs objc2 on the raw handle.
  Windows: `WS_EX_TOOLWINDOW`/`NOACTIVATE` via platform ext [K, unverified]. Both need `unsafe`
  or a helper crate (magic forbids `unsafe_code`).

Wayland window options:

| Option                                                                                            | Pro                                                                | Con                                                                      |
| ------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------ | ------------------------------------------------------------------------ |
| A. xdg_toplevel (winit) + shipped Hyprland/sway rules (float, center, pin, stayfocused, noborder) | works today with blitz-shell; same code on X11/macOS/Windows/GNOME | depends on user config; focus not exclusive; map round trip, may animate |
| B. Own SCTK layer-shell shell hosting blitz-dom                                                   | exclusive keyboard, overlay layer, no rules, `layerrule` blur      | unproven, new crate, tracks Blitz betas; not on GNOME                    |
| C. `layershellev` as event loop                                                                   | less code than raw SCTK                                            | still a custom Blitz shell; extra dep                                    |

Recommendation: **A first**, `magic doctor` prints the rule snippet; **B as a spike in round 3**,
living in cascivo (`cascivo-blitz` feature `layer-shell`) if it works, since it is generic.

## 3. Plugin models and prior art

Web coverage was thin: rows tagged [K] are not re-verified.

| Launcher          | Runtime                                            | API shape                           | Distribution                | Sandbox                                                        |
| ----------------- | -------------------------------------------------- | ----------------------------------- | --------------------------- | -------------------------------------------------------------- |
| Raycast           | Node child, V8 isolate per extension [S]           | React list/detail/form/actions      | reviewed monorepo store [K] | none [S]                                                       |
| Alfred            | script per query, JSON items [K]                   | items + modifier actions            | workflow bundles            | none                                                           |
| Ulauncher         | Python processes [S]                               | items + actions, manifest API range | git URL                     | none found                                                     |
| Vicinae           | Node + React, C++/Qt host [S]                      | Raycast-like, not fully compatible  | store / source              | [U]                                                            |
| Walker + Elephant | Go daemon + Go providers, unix socket protobuf [S] | items                               | separate install            | [U]                                                            |
| Anyrun            | Rust cdylib via `abi_stable` [S]                   | init/info/matches                   | user builds                 | none, in-process                                               |
| Kunkun            | Tauri host, Deno processes [S]                     | headless + UI                       | JSR/GitHub, CI-signed       | manifest permissions shown at install, scoped fs/shell/net [S] |
| Flow Launcher     | JSON-RPC over stdio (ndjson), .NET in-process [S]  | query → results + context menu      | manifest repo               | none found                                                     |
| rofi / fzf        | script per interaction, lines [K]                  | lines                               | none                        | none                                                           |

Lessons: built-ins native + external long tail is the common shape; only Kunkun has a consent
model; no launcher found with lockfile/hash pinning [U]; Flow's pain = loose protocol docs and
user-managed runtimes; Walker's = two daemons to run.

| Model                                                           | Speed                                                                     | Security                                                  | Fit                                                                        |
| --------------------------------------------------------------- | ------------------------------------------------------------------------- | --------------------------------------------------------- | -------------------------------------------------------------------------- |
| 1. Process, JSON lines over stdio, persistent                   | spawn ~1-5 ms native, 20-100 ms Python/Node [K]; then one pipe round trip | user privileges; crash isolated; OS sandbox = per-OS work | any language; **needed for kaihuman** if it must reach its own app/backend |
| 2. WASM (wasmtime / wasmi)                                      | fast instantiate with precompiled modules [S], no µs figures [U]          | capability-based, best                                    | +1.2-19 MB host [S]; guests need a toolchain; one artifact for all OSes    |
| 3. Native dylib (`abi_stable`)                                  | fastest                                                                   | none; crash kills host; per-OS builds; needs `unsafe`     | reject for a marketplace                                                   |
| 4. Embedded script (Lua, Rhai, QuickJS)                         | ~1 ms start [K]                                                           | only exposed host functions                               | text-only distribution, middle ground                                      |
| 5. Declarative TOML (static commands, exec argv, URL templates) | zero                                                                      | smallest; exec still user-level                           | covers many plugins, reviewable by diff                                    |

Recommendation: **tier 0** native built-ins in the host (apps, calc, windows, magic's own tools);
**tier 1** declarative TOML (model 5); **tier 2** persistent process with versioned JSON lines
(model 1), started lazily on first matching query, killed on idle. Plugins return **data only**
(items, actions, detail text/markdown, simple forms); the host renders, so no plugin code touches
the UI thread. WASM (model 2) deferred: decide after measuring host size and whether tier-2
plugins need a sandbox the OS cannot give cheaply. Reject 3.

## 4. Marketplace: reuse from `teach` [V]

| Part       | teach today                                                                           | Palette                                                                              |
| ---------- | ------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------ |
| Config     | `$XDG_CONFIG_HOME/magic/teach.toml`: `default = true`, `[[marketplace]] name,url,ref` | same shape, `palette.toml`                                                           |
| Index      | `teach-index.toml` at repo root, schema 1, `[[doc]]` + sha256, ≤ 1000                 | `palette-index.toml`, `[[plugin]] name,path,kind,summary,version,sha256,permissions` |
| Lock       | `lock.toml`: url, 40-hex commit, sha256, pinned                                       | same, plus per-file hashes of executables                                            |
| Git        | `git.rs`: hardened env/argv, `--depth 1`, hooks off, 60 s kill, 4 MiB cap             | reuse as is                                                                          |
| URL rules  | `owner/repo`, https, ssh, `git@`; file only with env opt-in                           | reuse                                                                                |
| Consent    | summary + diff on stderr, tty `y/N` or `--yes`                                        | reuse + show permissions, exec argv, commit                                          |
| Resolution | local, markets in config order, default last                                          | same                                                                                 |

Generic today (≈ 500 LOC): `git.rs` non-test, `index.rs` `normalize_url`/`check_ref`/
`check_market_name`, `store.rs` `read_capped`/`write_atomic`/`sha256_hex`, `market.rs` `confirm` +
fetch skeleton. Option: move these to `src/market/` shared by teach and palette (one refactor
task, tests move with it) vs copy. Recommend **share**.

Difference that matters: teach installs **data**, palette installs **code**. Extra rules:
no code runs at install or update; update never auto-applies (diff + consent each time); a hash
mismatch on a plugin file = refuse to start it (exit 4 analogue); prebuilt binaries come from the
plugin repo's GitHub release pinned by sha256 in the index, or the plugin is a script with a
declared interpreter. Default marketplace = separate repo (`boringdevtools/palette-plugins`),
same as `teach-docs`.

## 5. Fit in magic [V]

- Adding a tool touches: `main.rs` (`Cmd` variant, `alias()`, dispatch, overview), `cmd/mod.rs`,
  `cmd/<tool>.rs`, `update.rs` `ALIASES`, `init.rs` (bash/fish blocks + test), `doctor.rs`,
  `docs/agents/project.md`, `site/pages/docs.md`.
- Root lints: `unsafe_code = "forbid"`. Release targets: **musl** x86_64/aarch64 + macOS; **no
  Windows**. Default features `portal`, `keyring`, `onepassword`. No GUI dep, no listening unix
  socket, no clipboard code today.
- Reusable: `share/wm.rs` (Hyprland/sway detect, clients, monitors), `cmd/apps` `.desktop` dirs
  and parser (Name + Exec only: Icon/NoDisplay/full Exec missing), `tui/mod.rs` +
  `share/picker.rs` (filter list on /dev/tty), ashpd already present (GlobalShortcuts portal).

Conflict: wgpu/Wayland/GL are `dlopen`ed; a static musl binary cannot load them [K]. Options:

| Option                                                                                                                                                                                                       | Pro                                                                            | Con                                                                                          |
| ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------ | -------------------------------------------------------------------------------------------- |
| P1. Feature `palette` inside `crates/magic`, off by default                                                                                                                                                  | truly one binary                                                               | musl release cannot ship it; GUI deps slow every build; `unsafe` forbid blocks platform glue |
| P2. New crate `crates/magic-palette` (binary `magic-palette`, glibc/macOS/Windows targets); `magic palette` / alias `pl` execs it, CLI part (plugin/market management, `toggle` IPC client) stays in `magic` | musl magic unchanged; fast toggle client; heavy deps at a leaf; own lint scope | two artifacts; release workflow gains targets                                                |
| P3. P2 plus a TUI front end in `magic` on the same core                                                                                                                                                      | works over SSH and on musl                                                     | more surface                                                                                 |

Recommendation: **P2**, with the core (index, matcher, plugin host, protocol) in a UI-free module
so P3 stays cheap. "Single binary" decision is kept for the CLI; the GUI is a companion, stated
in project notes. Needs owner sign-off because it bends an existing decision.

Process model: resident `magic-palette` (window pre-created, hidden), unix socket
`$XDG_RUNTIME_DIR/magic/palette.sock` (named pipe on Windows); `magic palette toggle` sends one
line. Hotkey: compositor bind on Hyprland/sway (doctor prints it), portal on KDE/GNOME,
`global-hotkey` on X11/macOS/Windows. Start: systemd user unit / `exec-once` / login item.

## 6. Split between repos

| Repo                           | Owns                                                                                                                                                            |
| ------------------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| magic                          | palette host, protocol spec + JSON schema, built-ins, marketplace, IPC, doctor, CLI                                                                             |
| cascivo                        | window attributes, show/hide handle, thread wake, modifiers, virtual list/listbox component, optional CPU renderer, later layer-shell shell                     |
| kaihuman                       | one plugin (tier 2 process, or tier 1 if its commands are static) + whatever backend its palette calls today; ships in kaihuman's repo, listed in a marketplace |
| boringdevtools/palette-plugins | default marketplace index + small first-party plugins                                                                                                           |

Rule: anything kaihuman's palette does that is generic (app launch, calc, clipboard, window
switch) becomes a host built-in; anything that needs kaihuman data or auth stays in the plugin.

kaihuman inventory checklist (to fill, section 0): each command and its trigger; list vs detail
vs form views; actions and secondary actions; Tauri commands and plugins used (global-shortcut,
clipboard, shell, fs, http, store, window, tray, updater, deep link); network/auth; local state;
OS-specific code; settings UI; theming; telemetry. Each row then maps to built-in / protocol
feature / plugin-private.

## 7. Speed targets (to confirm by measurement)

| Metric                      | Target                | Lever                                                                                   |
| --------------------------- | --------------------- | --------------------------------------------------------------------------------------- |
| Hotkey → visible, resident  | ≤ 30 ms               | hidden window, IPC toggle, no re-layout on show                                         |
| Cold start to first frame   | ≤ 300 ms              | lazy plugins, cached app index, font subset instead of system scan, CPU renderer option |
| Keystroke → results painted | ≤ 16 ms for built-ins | in-process fuzzy match (`nucleo`), top N rows only, plugin results stream in later      |
| Idle RSS                    | measure first         | wgpu baseline is the unknown                                                            |

## 8. Decisions for round 2 (recommended option first)

1. Packaging: P2 companion binary / P1 feature / P3.
2. Wayland window: A rules first, B spike / B first.
3. Plugin tiers: 0+1+2 now, WASM later / WASM now / process only.
4. Plugin UI: data-only host-rendered views / plugin-supplied HTML.
5. Marketplace code: shared `src/market/` / copy.
6. Blitz risk: keep a TUI front end on the same core as fallback / GUI only.
7. Name + alias: `palette` / `pl` (check clashes in round 2).
8. Windows: add release target for the companion only / defer.

## 9. Open risks

- kaihuman features unknown (section 0): API may miss a view type or capability.
- Blitz and winit both beta and pinned; cascivo-blitz not on crates.io; breakage every few weeks.
- No measured cold start/RSS for Blitz + wgpu; targets in section 7 may be unreachable on GPU init
  alone → CPU renderer or resident-only.
- blitz-shell `WindowConfig` may not accept window attributes → fork or own loop.
- Scroll containers and large DOMs in Blitz; whole-document resolve per event.
- IME, accessibility focus, HiDPI/multi-monitor placement untested.
- Focus on Wayland without layer-shell depends on user rules; GNOME has no layer-shell at all.
- macOS non-activating panel and Windows tool window need `unsafe` glue (lint scope).
- Plugins run with user privileges in tier 2; consent + hash pinning is the only guard at first.
- Prior-art table partly from memory; verify rows before quoting them.

## 10. Round 2 inputs needed

1. Read access to `kaihuman-hq/kaihuman`, then the inventory.
2. Spike (half a day): Blitz window, undecorated + hidden/show, 5k-row filter; record cold start,
   toggle time, RSS, binary size on Hyprland.
3. Read blitz-shell `WindowConfig`/`BlitzApplication` source at the pinned beta.
