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

## Lane E (moved modes, secrets, CLI)

- `>u` usage: with a real `claude-usage.conf` rows appear, a stale cache refreshes on the next
  query; an old `~/.config/kaihuman/claude-usage.conf` is still found.
- Translate: first use asks for the DeepL key, it is saved in the OS keyring (service
  `magic-palette/translate`, user `deepl-api-key`) and not asked again.
- Masked prompt step: the IME / on-screen keyboard shows a password field (no suggestions).
- Files: preview of a markdown and a plain file (cut at 64 KiB), "Copy path", "Reveal" in the
  file manager. Network: VPN up/down rows with a real NetworkManager VPN.
- Quicklinks: `[[quicklink]]` rows open the URL in the browser with the query percent-encoded.
- `magic palette marketplace add <url> --name N --ref R` against a real host; `magic palette
  query --plugins=all` with a real exec plugin.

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
