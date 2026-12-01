# Project notes

Repo-specific notes for AI agents. `CLAUDE.md` imports this file; template updates never touch
it.

- What this project is: `magic`, one Rust binary (`crates/magic`) bundling ee (env switcher), eee (repo switcher), rr (per-dir command runner), bt (terminal tools) and `share` (window/screen in the browser, read-only or `--control` interactive).
- Commands beyond `pnpm check` and `pnpm run ci`: `cargo test -p magic`; `magic init bash|zsh|fish` prints shell glue; `magic share --help`. Locally set `npm_config_manage_package_manager_versions=false` if pnpm 12 fails with "Exec format error"; CI needs cargo-nextest.
- Decisions:
  - Single binary; argv0 aliases (`ee`, `eee`, `rr`, `bt` symlinks) dispatch in `main.rs`; `share` only as a subcommand.
  - ee/eee print only shell code (`source '<f>'`, `cd '<dir>'`, shell-quoted) on stdout; the shell wrappers from `magic init` eval it. Everything else goes to stderr.
  - TUI draws on /dev/tty (ratatui + cascivo-tui theme in `src/tui`), so stdout stays clean for eval.
  - share backends: xdg portal ScreenCast + gst-launch (Wayland, feature `portal`), grim, ffmpeg; MJPEG over plain HTTP, 127.0.0.1 by default, random per-run `?k=` key.
  - share grim `--window <q>`: Hyprland (`hyprctl clients -j`) or sway (`swaymsg -t get_tree`), match title/class case-insensitively (ambiguous → first + warning; `""` = active window); geometry re-read ≤1/s, `grim -g "x,y wxh"`; pure parsing/matching in `share/wm.rs`. `--windows` lists compositor clients, or notes X11/Hyprland-only on other Wayland.
  - share portal gst pipeline: `pipewiresrc ! video/x-raw` (system memory, no DMA-BUF) `! videoconvert ! I420 ! jpegenc`; `MAGIC_SHARE_GST_CAPS` overrides the source caps; `--debug` = gst `-v` + frame sizes; black-frame hint from JPEG size.
  - share `--control`: viewer JS posts text lines to `POST /input` (`share/input.rs`, keysym table tested there); injection reuses the portal session (RemoteDesktop + ScreenCast on one session) or runs `xdotool`; macOS/Windows unsupported (enigo unverifiable here).
  - share picker: no target + tty (or `--pick`) on Hyprland/sway opens `share/picker.rs` (windows, monitors, all screens, portal; pure `key`/`should_pick`/`apply`); window choice follows the exact client id (`Follower::by_id`); `--output <name>` = `grim -o`. Keys: `j k c q /` are commands only while not filtering. Grim `--control` (`share/wlinput.rs`, pure `tools_reason`/`commands`): Hyprland `hyprctl movecursor` + ydotool(+ydotoold) or wlrctl + wtype; sway `swaymsg seat - cursor` + wtype. wlrctl fallback = click on release only (no drag); sway `cursor set` with negative-offset outputs and button/wheel sign conventions unverified on real compositors.
  - `pp` (cmd/power): powerprofilesctl → PowerProfiles D-Bus via busctl (ppd/tuned-ppd) → tuned-adm → macOS pmset; `ap` (cmd/apps): sysinfo + /proc cgroup units (app-*.scope/service → .desktop Name), else process-tree root/exe; grouping pure in `apps/group.rs`, `ap --once` prints a table.
  - Site in `site/` is built with cascivo-web and deployed to Cloudflare Pages (project `magic`, magic.boringdevtools.com; also magic-7zg.pages.dev) by `magic-release.yml`; releases: release-plz (`release-plz.toml`, `.github/workflows/release-plz.yml`, git-only, tags `v<version>`) opens a release PR from conventional commits (`fix:` → patch; `feat:` → patch while 0.x); merging it tags + creates the GitHub release and calls `magic-release.yml` (workflow_call) to attach the archives. Never bump the version or push tags by hand.
