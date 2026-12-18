# share-pick: xdph custom picker with app filter and previews (plan)

Goal: `magic-palette share-pick` replaces the stock `hyprland-share-picker` for Chrome/Zoom/Meet
shares on Hyprland: windows grouped and filterable by app (class), one preview per window, plus
monitors and region. Scope: Hyprland + xdph only. No workspace sharing, no config file, no daemon.

## Contract (xdph source, tags v1.3.9 to v1.5.0 and master `src/shared/ScreencopyShared.cpp`)

- Start: `CProcess(<screencopy:custom_picker_binary or "hyprland-share-picker">, args).runSync()`.
  No shell: the value is ONE binary (PATH lookup or absolute path), so `magic-palette share-pick`
  needs a wrapper script. xdph blocks until the picker exits.
- Args: `--allow-token` only when `screencopy:allow_token_by_default = true` (omarchy: true). Nothing else.
- Env: `WAYLAND_DISPLAY`, `QT_QPA_PLATFORM=wayland`, `XCURSOR_SIZE`, `HYPRLAND_INSTANCE_SIGNATURE`,
  `XDPH_WINDOW_SHARING_LIST`; v1.5.0 adds `XDPH_OUTPUT_SHARING_LIST`
  (`<len>:<name>:<x>:<y>:<w>:<h>;` logical) and `XDPH_WORKSPACE_SHARING_LIST{,_V2,_V3}` (ignored).
- Window list: per window `<id>[HC>]<class>[HT>]<title>[HE>]<addr>[HA>]`, no separator.
  `<id>` = low 32 bits of xdph's own toplevel-handle pointer (decimal): NOT a Hyprland id, only
  valid for this run, must be echoed back. `<addr>` = Hyprland window address as decimal u64
  (0 without `hyprland_toplevel_mapping_v1`) = `hyprctl clients -j` `address` (hex). v1.3.9 and
  older have no `<addr>[HA>]` field. Class/title: `' " $` and backtick become spaces, `>]` becomes `> `.
- Answer on stdout, one line: `[SELECTION]<flags>/<target>\n`. Flags: `r` = allow restore token
  (other letters are logged and ignored). Targets: `screen:<output name>`,
  `window:<id>`, `region:<output>@<x>,<y>,<w>,<h>` (output-relative, logical; w,h > 0).
  The `\n` is required: <= v1.4.0 does `output.pop_back()` on `screen:`; v1.5.0 cuts at the first `\r\n`.
- Cancel = no `[SELECTION]` on stdout. The exit code is never read. An unknown id/output = no share.
- Reference picker (WhySoBad/hyprland-preview-share-picker, GTK4 + layer shell): parses the same
  list, previews through its own Wayland client on `hyprland_toplevel_export_manager_v1`
  (`capture_frame(<addr>)`, shm, resized to 200 px), region = `slurp -f '%o@%X,%Y,%W,%H'`,
  prints `[SELECTION]{r}/{target}` and exits 0.

## Decisions

- D1 UI = own Blitz document on the existing shells (`shell::choose`: layer shell on Hyprland,
  winit elsewhere/tests), a new `Handler`, separate short-lived process. Why not annotate-style
  softbuffer: its font is a 12-glyph bitmap, titles need real text; Blitz gives theme, fonts,
  `<img>`, keys (`keymap.rs`), pointer, no float rule (Lua window rules are unverified).
  Why not the daemon: xdph needs a blocking child with stdout; a daemon round trip adds a
  failure mode. Cold start measured in palette-4 spike: start -> first frame 128-151 ms.
- D2 Previews = `grim -T <stableId> -s <f> -t png -l 1 <tmp>/<id>.png` per window, `grim -o <name>`
  per monitor; `f` so the long side is about 480 px. stableId from `hyprctl clients -j` joined on
  `<addr>` (fallback when addr is 0/missing: unique class+title match, else no preview). No `-g`
  fallback (would show covering windows). No grim `-T`/no stableId = monogram tile only.
  Protocol capture (toplevel-export, like WhySoBad) is a later option: needs protocol codegen.
- D3 Never block: first frame is built from the env list alone (tiles = monogram + class + title).
  `hyprctl` and grim run on worker threads (4), results arrive through `Wake`; each grim child has
  a 2 s kill limit; a tile swaps to `<img src=file://…>` when its file is ready (image decode of a
  480 px PNG on the UI thread is under 2 ms). Temp dir 0700 under `$XDG_RUNTIME_DIR`, removed on exit.
  One capture per window per run (static preview, no refresh).
- D4 Layout: search line, chip row (`All 12 · chrome 5 · kitty 3 · … · Screens 2 · Region`), tile
  grid (4 columns, pooled nodes, scroll by row). Windows sorted by app group size then title;
  the focused window's app first.
- D5 Keys: typing filters (class + title, fuzzy as in palette-core), Tab / Shift+Tab cycle chips,
  arrows move in the grid, Enter picks, Esc clears the filter then cancels, Alt+R toggles the
  restore token (starts from `--allow-token`), Alt+1..9 picks tile n. Mouse: click chip = filter,
  click tile = select, second click/double click = pick; hover fill only. Click outside = cancel.
- D6 Region: hide the surface, run `slurp -f '%o@%X,%Y,%W,%H'`, print it; slurp missing = chip
  hidden; slurp cancel = picker cancel.
- D7 Exit codes: 0 picked, 1 cancelled, 2 usage, 3 UI could not start (nothing printed; the
  omarchy wrapper then runs the stock picker). stdout carries only the selection line.
- D8 Monitors: `XDPH_OUTPUT_SHARING_LIST` when set, else `hyprctl monitors -j` (thread; the
  Screens chip fills in late). Only names from one of the two are ever printed.

## Tasks (tests first; pure before IO)

- T0 spike (0.5 d): a custom `Handler` + document on `shell::layer` outside `app.rs` (panel size
  about 960x600, pointer hit-test, hide + re-show around slurp); time start -> first frame on
  headless sway; `<img>` swap after load. Stop rule: > 300 ms or Handler not reusable = winit
  toplevel like the editor (`toplevel_winit.rs`) with title `magic share`.
- T1 `magic-sys/src/xdph.rs` (pure, new): `parse_windows(&str) -> Vec<Win {id: u32, class, title,
  addr: Option<u64>}>` (both formats, bad entries skipped), `parse_outputs`, `enum Pick {Screen,
  Window(u32), Region{output,x,y,w,h}}`, `selection_line(&Pick, restore) -> String` (ends in `\n`;
  refuses names with `\r \n`), `parse_slurp(&str) -> Option<Pick>`, `join(wins, clients) ->
  Vec<Option<stableId>>`. Tests: fixtures copied from the three xdph formats, sanitised `>]`,
  empty env, addr 0, duplicate class+title, round trip against a port of `parsePickerSelection`.
- T2 `magic-palette/src/share_pick/model.rs` (pure): `groups(wins)` (class normalised:
  lower case, last dot segment, `google-chrome` -> `chrome` table), `State {filter, chip, sel,
  restore}`, `key(State, Key) -> Step {None, Redraw, Pick(Pick), Region, Cancel}`, `visible()`,
  `click(x, y)`, `preview_argv(target, scale)`. Tests: every key in D5, chip cycling with empty
  groups, selection kept by window id across filter changes.
- T3 `share_pick/capture.rs`: worker pool, kill limit, grim `-T` probe (`wm::grim_help_has_t`),
  `Wake` on each result. Test with a fake `grim`/`hyprctl` in a temp `bin` (slow fake = UI model
  still answers; failing fake = no image, no error row).
- T4 `share_pick/{doc.rs,mod.rs}` + `main.rs` arm `share-pick [--allow-token] [--list]`
  (`--list` prints the parsed model as JSON, no window: debug + tests). Doc built from theme CSS
  (`ui/theme.rs`), `FileImages` rooted at the temp dir. UI test on the null shell: `shot` of the
  grid from a fixture env (as `tests/ui`).
- T5 e2e `tests/smoke/share_pick.rs` (headless sway, skip without sway/wtype): spawn with a
  fixture `XDPH_WINDOW_SHARING_LIST` + fake grim; wtype `kit`, Enter -> stdout is exactly
  `[SELECTION]r/window:<id>\n`, exit 0; Tab to Screens + Enter -> `screen:<name>`; Esc -> empty
  stdout, exit 1. Wait on `MAGIC_PALETTE_TRACE` lines, never on sleeps. Perf test: first frame
  budget 300 ms × `MAGIC_PALETTE_PERF_FACTOR` with a fake grim that sleeps 5 s.
- T6 `magic doctor` share (portal) section: line for `custom_picker_binary` (set, file exists,
  executable) and `grim -T` support. Docs: `docs/agents/project.md` entry, README line.
- T7 omarchy (separate PR, after a magic release holds T1-T5):
  - `bin/omarchy-share-picker` (new): find `magic-palette` (PATH, `~/.local/bin`, beside `magic`);
    run `magic-palette share-pick "$@"`; missing binary, old binary without `share-pick` (exit 2)
    or exit 3 = `exec hyprland-share-picker "$@"`. Exit 1 (cancel) does not fall back.
    `OMARCHY_SHARE_PICKER=stock` forces the stock one.
  - `config/hypr/xdph.conf`: `custom_picker_binary = @OMARCHY_BIN@/omarchy-share-picker`;
    `omarchy-setup-portals` renders the absolute path (hyprlang `~`/`$HOME` expansion is
    unverified; the xdph service PATH may lack `~/.local`), compares and installs the rendered
    text, then `systemctl --user restart xdg-desktop-portal-hyprland` when it changed.
  - `tests/test_session_portals.py`: `test_xdph_conf` now expects the wrapper path; wrapper tests
    with fake `magic-palette` (exit 0/1/2/3, missing) and fake stock picker; migration file that
    runs setup-portals; `omarchy-screenshare-diag` prints which picker would run.

Order: T0 -> T1 -> T2 -> (T3, T4 in parallel) -> T5 -> T6 -> T7. About 4-5 days.

## Risks / unverified

- Fedora versions: xdph (format with or without `[HA>]`), grim >= 1.5 with `-T` and `-s`
  together, Hyprland `stableId` in `hyprctl clients` (already marked unverified for `share`).
  Check on Adam's machine first: `rpm -q xdg-desktop-portal-hyprland grim hyprland`,
  `grim -h | grep -- -T`, `hyprctl clients -j | grep -c stableId`.
- `grim -T` of a window on a hidden workspace or minimised/special workspace may fail or give a
  stale frame: tile keeps the monogram.
- Layer shell with exclusive keyboard while Chrome's own portal dialog is open; slurp after hiding
  a layer surface; multi-monitor placement (focused output); fractional scale.
- A hung picker blocks xdph (runSync): no watchdog in scope; captures have kill limits, the UI
  thread runs no child.
- Binary size: `share_pick` adds no crate (Blitz, image, SCTK are linked); budget already missed.
- e2e runs on sway, where xdph, stableId and `grim -T` do not exist: real previews and the real
  xdph round trip are manual checks (add to `docs/plans/palette-manual-checks.md`).
- Chrome shows its own tab/window/screen dialog first on some builds; the picker only replaces the
  portal step.
