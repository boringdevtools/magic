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
