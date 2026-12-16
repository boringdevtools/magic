# shot: screenshot + annotate (plan)

Today (omarchy): `grim -g "$(slurp)" | satty`, `hyprshot -m region|window|output`. Goal: one tool in magic.

## Flow

`magic shot [region|window|screen] [--no-edit] [--copy|--save|--both]` (`magic ss` or symlink `shot`; no `ss` symlink: it would hide iproute2 `ss`; default `region`):

1. Capture to a temp PNG (0600):
   - region: `slurp` geometry, then `grim -g`.
   - window: active window (`--pick` = slurp `-r` over window boxes from `magic_sys::wm`, Hyprland/sway); grim via `wm::grim_target`.
   - screen: output under the cursor (`grim -o <name>`); `--all` = every output.
2. Edit (unless `--no-edit`): run `magic-palette annotate` (contract below), beside `magic` or on PATH.
3. Output: copy (`wl-copy --type image/png`, X11 `xclip -t image/png`), save to `dir`, or both. Print the saved path (stdout), notify-send on success (`notify = true`).

Exit codes: 0 ok, 1 error, 2 usage, 3 cancelled (Esc / slurp cancel).

## Config and state

- `$XDG_CONFIG_HOME/magic/shot.toml` (`deny_unknown_fields`, every key optional):
  `dir = "~/Pictures/Screenshots"`, `name = "%Y%m%d-%H%M%S"` (strftime via jiff, `.png` added),
  `colors = [10 x "#rrggbb"]` (default: red, orange, yellow, green, teal, blue, purple, pink, black, white),
  `width = 4` (stroke px), `action = "both"` (Enter in the editor: copy|save|both), `notify = true`.
  `magic shot config --init` writes it (never overwrites).
- `$XDG_STATE_HOME/magic/shot.json`: `{ "v":1, "color": <0..9>, "tool": "rect"|"arrow", "last": "<path>" }`; atomic write.
- Bad config value: one stderr line, default used.

## Editor contract (`magic-palette annotate`)

```
magic-palette annotate --in <png> --out <png> --colors "#a,#b,…(10)" --color <0..9> --tool rect|arrow --width <px> --action copy|save|both
```

- Window: winit toplevel titled `magic shot` (float rule by title), image at 1:1 (scaled down to fit the monitor, output keeps full resolution).
- Tools: `r` rect, `a` arrow; drag draws; `1`..`9`,`0` pick color (`0` = 10th); `Ctrl+Z` undo, `Ctrl+Shift+Z` redo; color bar with the 10 swatches + tool at the bottom (clickable).
- `Enter` = `--action`, `Ctrl+C` = copy, `Ctrl+S` = save, `Esc` = cancel. The bar also has right-aligned buttons `COPY CTRL+C` / `SAVE CTRL+S` (own 5x7 bitmap font in `draw.rs`, hint dropped when narrow; window width at least `bar_min_width`); a click acts like the key (same JSON line).
- Writes the annotated PNG to `--out` (except cancel) and prints one JSON line on stdout:
  `{"action":"copy|save|both|cancel","color":N,"tool":"rect|arrow"}`. `magic shot` does copy/save and stores color/tool in state.
- Exit 0 (also on cancel), 1 error. Drawing is pure (`annotate/draw.rs`: shapes → RGBA over the image, arrow head geometry), tested without a window.

## Palette mode

Base mode `shot` in `palette-base`, prefix `ss` (add to `RESERVED_PREFIXES`, prefix test stays green), also in main search:
rows `Region`, `Window` (active), `Pick window…`, `Screen`, `All screens`, `Open folder`, `Last screenshot` (copy again).
Enter = `RunBackground` `magic shot <mode>` (palette hides first; `magic` via `MAGIC_PALETTE_MAGIC_BIN` > beside exe > PATH, like `tools_magic`).
Action `alt+enter` = same without editor (`--no-edit`).

## Lanes

- A (`claude/shot-cli`): `crates/magic` `cmd/shot.rs` + `shot/{config,state,capture,output}.rs`, symlink `shot`, `magic doctor` line (grim, slurp, wl-copy), palette mode, docs.
- B (`claude/shot-annotate`): `crates/magic-palette` `annotate/` (winit + anyrender_vello_cpu, no new deps if possible), subcommand.
- Integration: merge both into `claude/project-thread-ygmnk2`, one PR.

Unverified until run on a real compositor: slurp/grim on Hyprland, float rule, wl-copy image paste.
