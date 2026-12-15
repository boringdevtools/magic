#!/usr/bin/env bash
# Regenerate docs/screenshots/*.png: magic-palette (profile `palette`) in mock mode (`--mock --script`,
# fake GitHub/DeepL/Claude, no real keyring/network/files) on a headless sway output at scale 2,
# captured with grim (script step `grim`). Needs sway, grim, foot; pngquant/optipng if present.
#   bash scripts/palette-screenshots.sh            # all shots
#   KEEP=1 bash scripts/palette-screenshots.sh     # keep the temp dir (sway log, script)
set -euo pipefail
cd "$(dirname "$0")/.."
for t in sway grim foot; do
  command -v "$t" >/dev/null || {
    echo "palette-screenshots: missing $t (apt-get install -y sway grim foot)" >&2
    exit 1
  }
done
out=$PWD/docs/screenshots
mkdir -p "$out"
cargo build --profile palette -q -p magic-palette
cargo build -q -p magic
pal=$PWD/target/palette/magic-palette
magic=$PWD/target/debug/magic

tmp=$(mktemp -d)
chmod 700 "$tmp"
sway_pid=
cleanup() {
  [ -n "$sway_pid" ] && kill "$sway_pid" 2>/dev/null || true
  [ -n "${KEEP:-}" ] && echo "kept $tmp" || rm -rf "$tmp"
}
trap cleanup EXIT

# Logical 800x520 (the panel is 720x460), 2x pixels.
cat >"$tmp/sway.cfg" <<'EOF'
output HEADLESS-1 resolution 1600x1040 scale 2 bg #2e3440 solid_color
default_border none
font pango:monospace 10
EOF
mkdir -p "$tmp/run"
chmod 700 "$tmp/run"
XDG_RUNTIME_DIR=$tmp/run WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman \
  sway -c "$tmp/sway.cfg" >"$tmp/sway.log" 2>&1 &
sway_pid=$!
for _ in $(seq 100); do
  sock=$(find "$tmp/run" -maxdepth 1 -name 'wayland-*' ! -name '*.lock' | head -1)
  [ -n "$sock" ] && break
  sleep 0.1
done
[ -n "${sock:-}" ] || {
  echo "palette-screenshots: sway did not start (see $tmp/sway.log)" >&2
  exit 1
}
export XDG_RUNTIME_DIR=$tmp/run WAYLAND_DISPLAY=$sock MAGIC_PALETTE_SHELL=layer
# No host .desktop files in the shots (the apps mode reads $XDG_DATA_DIRS).
mkdir -p "$tmp/data"
export XDG_DATA_DIRS=$tmp/data
swaysock=$(find "$tmp/run" -maxdepth 1 -name 'sway-ipc.*' | head -1)

# Clear the input (Backspace on an empty mode input leaves the mode).
clear() { for _ in $(seq 60); do echo "key backspace"; done; }
# Type text key by key (as a person would; every re-query answers).
keys() {
  local s=$1 i c
  for ((i = 0; i < ${#s}; i++)); do
    c=${s:i:1}
    if [ "$c" = " " ]; then echo "key space"; else echo "type $c"; fi
    echo "wait 30"
  done
}

# The built-in editor on a braindump-style markdown note (a temp copy: autosave writes there).
cat >"$tmp/braindump.md" <<'MD'
# Braindump: palette polish

Ideas from the **standup**, in no order:

- [x] gate the theme watcher on visibility (0 wakeups hidden)
- [ ] keep only the newest answer per query
- [ ] screenshots for the README, see `docs/screenshots/`

## Questions

1. Should `j` offers rank above web search?
2. Light theme for the editor too?

> The mock never touches the real keyring or network.

```sh
bash scripts/palette-screenshots.sh
```
MD

{
  echo "show"
  echo "wait 4000"
  echo "grim $out/root.png"
  keys ">id"
  echo "wait 1500"
  echo "grim $out/ideas.png"
  clear
  keys ">p"
  echo "wait 1500"
  echo "grim $out/prompts.png"
  clear
  keys ">b"
  echo "wait 1500"
  echo "grim $out/bookmarks.png"
  clear
  keys ">f todos"
  echo "wait 1500"
  echo "grim $out/files.png"
  echo "key enter"
  echo "wait 1000"
  echo "key down"
  echo "key enter"
  echo "wait 800"
  keys "call the bank #admin"
  echo "wait 500"
  echo "grim $out/todos.png"
  echo "key esc"
  echo "key esc"
  clear
  keys "todo acme-gmbh: send the draft"
  echo "wait 2500"
  echo "grim $out/business.png"
  clear
  # round-4 base modes on the mock's demo data (apps, clipboard, calc, emoji, windows)
  keys "text"
  echo "wait 1200"
  echo "grim $out/apps.png"
  clear
  keys ">v"
  echo "wait 1200"
  echo "grim $out/clipboard.png"
  clear
  keys ">k 12*7 + 15%"
  echo "wait 1500"
  echo "grim $out/calc.png"
  clear
  keys ">s heart"
  echo "wait 1200"
  echo "grim $out/emoji.png"
  clear
  keys ">h"
  echo "wait 1500"
  echo "grim $out/windows.png"
  clear
  keys ">u"
  echo "wait 2000"
  echo "grim $out/preview.png"
  clear
  keys ">pr"
  echo "wait 2500"
  echo "grim $out/github.png"
  clear
  # split preview (files mode answers previews) and the actions panel on the same row
  keys ">o .md"
  echo "key enter"
  echo "wait 2000"
  echo "grim $out/split.png"
  echo "key ctrl+k"
  echo "wait 400"
  echo "grim $out/actions.png"
  echo "key esc"
  clear
  keys ">p zzqx"
  echo "wait 1500"
  echo "grim $out/empty.png"
  clear
  clear
  # the root lists apps first: pick the prompt action by name
  keys "add a note"
  echo "wait 800"
  echo "key enter"
  echo "wait 800"
  echo "grim $out/prompt.png"
  echo "key esc"
  echo "wait 300"
  echo "show"
  echo "wait 500"
  clear
  for o in 'density = "compact"' 'font_size = 20'; do
    echo "theme { name = \"kaihuman\", overrides = { $o } }"
    echo "wait 800"
    keys ">p"
    echo "wait 1200"
    case $o in density*) echo "grim $out/density-compact.png" ;; *) echo "grim $out/font-20.png" ;; esac
    clear
  done
  echo "theme kaihuman"
  echo "wait 800"
  echo "latency 4000"
  keys ">id"
  echo "wait 300"
  echo "grim $out/loading.png"
  echo "wait 4500"
  echo "latency 0"
  clear
  for t in dark light midnight warm pastel cyberpunk; do
    echo "theme $t"
    echo "wait 800"
    keys ">p"
    echo "wait 1200"
    echo "grim $out/theme-$t.png"
    clear
  done
  echo "theme kaihuman"
  echo "hide"
  echo "edit $tmp/braindump.md"
  echo "wait 2500"
  echo "grim $out/editor.png"
  echo "quit"
} >"$tmp/script.txt"

"$pal" --mock --script "$tmp/script.txt"

# `magic palette theme list` in a terminal on the same output (own config dir).
mkdir -p "$tmp/cfg"
SWAYSOCK=$swaysock swaymsg -q exec \
  "env LANG=C.UTF-8 XDG_CONFIG_HOME=$tmp/cfg foot -o font=monospace:size=11 sh -c '$magic palette theme list; sleep 30'"
sleep 2
grim "$out/theme-list.png"

if command -v pngquant >/dev/null; then
  pngquant --force --skip-if-larger --quality 60-90 --ext .png "$out"/*.png || true
fi
if command -v optipng >/dev/null; then
  optipng -quiet -o2 "$out"/*.png
fi
du -ch "$out"/*.png | tail -1
