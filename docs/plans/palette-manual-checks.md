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
