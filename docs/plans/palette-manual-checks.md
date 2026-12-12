# palette: manual checks (not run in CI)

## Lane C (apps, windows, system, type_text)

- Apps: launch one GUI app and one `Terminal=true` app from each session type (uwsm, plain
  Hyprland, plain sway, no compositor/systemd-run); a desktop action (e.g. "New Window").
- Windows on Hyprland (legacy and Lua config): `>h`, Enter focuses, Alt+action closes after the
  confirm. On sway the same. On GNOME/KDE: one note row.
- `type_text` / paste into a GUI app and into a terminal: wtype (Wayland), ydotool with a usable
  socket, paste key `ctrl+v` vs `shift+insert` (terminals), XWayland apps. No tool: text is
  copied and the toast says so.
- System: lock, suspend, power profile switch; reboot / power off / log out only after the
  confirm question.

## Lane D (clipboard, emoji, calc)

- Clipboard on Hyprland (and sway): copy 3 texts in different apps, `>v` lists them newest
  first, preview shows the full text, Enter pastes into the previously focused window, Pin keeps a
  row after "Clear history". On GNOME (Mutter, no data-control): the mode shows the note row.
- Password manager: copy a password from KeePassXC/1Password/Bitwarden (sets
  `x-kde-passwordManagerHint`): it must not appear. A manager that sets no hint will leak into
  the history: note which ones.
- Emoji: `>s grin` shows colour glyphs (Noto Color Emoji installed), Enter types into a GUI app and
  a terminal, Tab on 👋 lists the skin tones, Ctrl+C copies instead.
- Calc: `20% of 50`, `50 + 10%`, `100 usd to eur` (online: ECB rates + date; offline with a cache:
  stale note after 2 days), `time in tokyo`, `3pm london to new york`, `= 2+3*4` at the root,
  `uuid`, `sha256 abc`; `>k` with an empty query lists the last 20 copied results.
