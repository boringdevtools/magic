# palette, round 4 / step 1: study

Input for round 2 (evaluation) and round 3 (implementation plan). No code changed here.
Scope of round 4: (1) close the open palette items, (2) ship the generic parts of the original
kaihuman palette plus the usual launcher features as **base plugins**, (3) match the UX
conventions of popular launchers, (4) later: performance and binary size.

Method: two repo inventories (built-ins, original palette in `docs/plans/kh-ref`), two web
research passes (macOS/Windows launchers; Linux/Wayland launchers). Web claims carry a source
number `[n]` (section 8); `(u)` = not confirmed on a fetched page. Code claims were spot-checked
where a file is named.

## 1. Open items (goal 1)

Status checked against the code on `dc34ff2`. "Stale note" = `docs/agents/project.md` still lists
it as open but the code has it.

| #   | item                                                  | status today                                                                                                                                                        | work                                                                                                                                                             | cost |
| --- | ----------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---- |
| O1  | subtitle ellipsis                                     | Blitz has no `text-overflow`; no ellipsis code in `magic-palette/src/ui`                                                                                            | truncate in `ui/rows.rs` by measured width (or char budget per column width) + `…`; cache per row                                                                | S-M  |
| O2  | detail / preview pane                                 | `View::Detail` exists (`palette-core/src/model.rs`), only reachable by a plugin `detail` message; no built-in or kaihuman mode sends it; `Row` has no preview field | add side pane (`Item.preview` lazy, text/md/kv) + emit from files, translate, clipboard, apps, calc                                                              | M    |
| O3  | `secret_set` effect                                   | stub: `magic-palette/src/daemon.rs:67` "is not available yet"                                                                                                       | wire to keyring (`magic-palette/<plugin>`), permission `secrets`, mock = in-memory; move DeepL key on it                                                         | S    |
| O4  | pointer rows                                          | **stale note**: row click wired (`app.rs` `row_at` → `Engine::click`); no hover, wheel = selection                                                                  | fix the note; optional hover highlight; pointer on action panel / detail                                                                                         | S    |
| O5  | IME preedit                                           | **stale note**: preedit drawn (`#pe`), cursor rectangle set; unverified with fcitx5/ibus; masked steps keep purpose Normal                                          | fix the note; set `content_purpose` Password on masked steps; real-IME check = owner                                                                             | S    |
| O6  | `save_as` dialog                                      | writes to the download dir, `name (2).ext`                                                                                                                          | xdg-desktop-portal `FileChooser.SaveFile` (ashpd is already a `magic` dep for share; check it is not pulled into the wrong binary), fallback = current behaviour | M    |
| O7  | `marketplace add --name/--ref`                        | name from URL, default branch                                                                                                                                       | flags + `ref` in `palette.toml` + lock; teach's git runner already takes a ref (check)                                                                           | S    |
| O8  | CLI edits of `palette.toml` drop comments             | `toml::Table` round trip                                                                                                                                            | `toml_edit` (already in the tree? check `cargo tree -i toml_edit`), also for `teach.toml`                                                                        | S    |
| O9  | `query` loads no plugins                              | built-ins only                                                                                                                                                      | `--plugins` (opt-in, starts declarative + bundled; exec with timeout)                                                                                            | S-M  |
| O10 | global actions target the plugin's first mode         | deviation                                                                                                                                                           | `[[action]] mode = "<id>"` in manifest schema 1 (additive)                                                                                                       | S    |
| O11 | binary size: `magic-palette` 36 MB stripped vs 30     | root `Cargo.toml` release profile has only `lto = "thin"`                                                                                                           | later round (section 7); needs template-owned root `Cargo.toml` → owner / seed decision                                                                          | M    |
| O12 | `magic` +1.4 MB vs +1                                 | manifest/lock/settings serde                                                                                                                                        | later round; candidates: hand parser for lock, share serde types with teach                                                                                      | M    |
| O13 | `magic-palette` not in release archives               | `docs/OWNER_TODO.md`                                                                                                                                                | owner (workflow is template-owned); becomes urgent once base plugins make the palette useful alone                                                               | —    |
| O14 | kaihuman browser-only tabs / bookmark import          | not ported by design                                                                                                                                                | stays out (needs the extension)                                                                                                                                  | —    |
| O15 | external editor poll 200 ms; braindump immediate save | deviations                                                                                                                                                          | inotify for the external file (S); keep the rest                                                                                                                 | S    |
| O16 | unverified on real hardware                           | Hyprland (legacy + Lua), GPU compositors, fractional scale, multi-monitor, real seat, GNOME/macOS, terminals other than foot                                        | cannot be closed here; produce a manual checklist `docs/plans/palette-manual-checks.md` for the owner                                                            | S    |
| O17 | `docs/plans/palette-status/` referenced, gone         | only in git history                                                                                                                                                 | drop the reference or restore a short status file in round 3                                                                                                     | S    |

## 2. What exists today (have)

### 2.1 Built-in modes in `palette-core` (`src/modes/`)

| mode        | prefix   | does                                                                                                                   | shells out        | LOC   |
| ----------- | -------- | ---------------------------------------------------------------------------------------------------------------------- | ----------------- | ----- |
| search      | (main)   | web fallback rows per engine                                                                                           | —                 | 117   |
| ask         | `a`      | question → 5 assistants (copy + open)                                                                                  | —                 | 150   |
| tools       | `m n i`+ | link tools `<prefix> <term>`                                                                                           | —                 | 131   |
| convert     | `k`      | arithmetic (`+ - * / % ^`, parens, bases), units (metric↔US, px/dpi), colors (hex/rgb/hsl), unix/ISO time, case, lorem | —                 | ~1950 |
| symbols     | `s`      | symbols / emoji / kaomoji from `symbols.tsv` (127 rows)                                                                | —                 | 183   |
| files       | `o`      | names, `c:` contents, `a:` whole FS                                                                                    | fd/find, rg/grep  | 1072  |
| translate   | `t`      | DeepL, history                                                                                                         | HTTPS             | 860   |
| claude_code | `c`      | repo + prompt → claude.ai/code                                                                                         | reads eee history | 421   |
| runner      | —        | copy / terminal / background for a typed command                                                                       | effects           | 171   |
| wifi        | `w`      | NetworkManager list / toggle / connect                                                                                 | nmcli             | 787   |

Engine: nucleo ranking (word-in-title tier, then fuzzy), recents (global + per mode, last N; **no
frecency, no usage counts**), prefix rule, help `?`, children (Tab), `Item.actions` with optional
key (**exists in proto, no action panel UI**), prompts, masked input, toast, `View::Detail`.
No aliases, no per-command hotkeys (socket `open <plugin.view>` only), no pinned items, no
fallback-command config beyond the engine list.

Plugin system: runtimes `exec` (JSON lines), `bundled` (Rust crate linked into `magic-palette`),
`declarative` (url modes with `{query}`, static items with url / copy / run argv; no state, no
network). Effects: `open_url copy notify run_terminal run_background secret_get secret_set(stub)
save_as hide open_view set_query refresh`. Permissions: `net run secrets listen fs`.
Marketplace index: `kaihuman` (bundled), `links-example` (declarative).

### 2.2 Original kaihuman palette (`docs/plans/kh-ref/apps/desktop-palette`) → where it lives now

| original feature                                                             | generic? | today                                 | proposal                                                                                |
| ---------------------------------------------------------------------------- | -------- | ------------------------------------- | --------------------------------------------------------------------------------------- |
| web search fallback, 15 engines                                              | G        | core `search`                         | stay in core (the fallback mechanism); engines become config + declarative              |
| ask AI `>a`                                                                  | G        | core `ask`                            | base plugin `web` (declarative-able)                                                    |
| link tools `>l >e >m >n >i`                                                  | G        | core `tools`                          | base `web` = quicklinks (section 5, F12)                                                |
| convert / calc `>k` + inline                                                 | G        | core `convert`                        | base `calc`; add currency, time zones, more units                                       |
| symbols / emoji `>s`                                                         | G        | core `symbols` (127 rows)             | base `emoji`: full Unicode emoji + keywords, skin tone, frecency, type-into-window      |
| local files `>o`                                                             | G        | core `files`                          | base `files`; add preview pane, plocate option, open-with                               |
| translate `>t`                                                               | G        | core `translate`                      | base `translate`; key via `secret_set`; second backend optional                         |
| Wi-Fi `>w`                                                                   | G        | core `wifi`                           | base `network` (wifi + VPN + show-password / QR later)                                  |
| Claude Code launcher `>c`                                                    | G-ish    | core `claude_code`                    | base `dev` or own small plugin (optional, default on)                                   |
| Claude usage `>u`                                                            | G-ish    | kaihuman `usage.rs` (kaihuman conf)   | move to `dev`/`claude` plugin with its own config; kaihuman keeps a thin alias          |
| GitHub search `>g`, work `>gw`, repos `>r`                                   | G-ish    | kaihuman `github.rs work.rs repos.rs` | base `github` (token from `gh auth token` / keyring); kaihuman contributes repo context |
| commands runner `>x` (`{{param}}`)                                           | G runner | kaihuman (`*.commands.md` in repo)    | base `snippets`/`commands` with a local file source; kaihuman = a remote source         |
| prompts `>p`                                                                 | G runner | kaihuman                              | same base plugin: snippets with placeholders, local source                              |
| braindump editor window                                                      | G editor | kaihuman + `palette-edit`             | base `notes`: local scratchpad (floating note); kaihuman adds sync                      |
| recents, help, keys                                                          | G        | core engine                           | stay                                                                                    |
| bookmarks, capture, ideas, business, files `>f`, actions, login, native host | K        | kaihuman                              | stay                                                                                    |

Not in the original at all (new work): app launcher, window switcher, clipboard history, system /
power, audio, bluetooth, process killer, color picker, QR, uuid/hash generators, timers.

### 2.3 Reusable logic already in `magic`

| magic command | reusable part                                                                                              | palette use                                                                 |
| ------------- | ---------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------- |
| `ap` apps     | `cmd/apps/group.rs` pure (`parse_desktop`, grouping, pss)                                                  | process list / kill; `.desktop` Name parsing                                |
| `pp` power    | `cmd/power.rs` `Mode`, `power/backend.rs` parsers                                                          | power-profile rows in `system`                                              |
| `eee` repos   | `cmd/repo.rs` discover / sort / filter (private fns)                                                       | "open repo" mode (cd is meaningless; open terminal / editor / file manager) |
| `rr` runner   | `cmd/run.rs` parse / filter (private)                                                                      | per-dir commands as rows                                                    |
| `ee` env      | names only (`store.rs`)                                                                                    | low value in a GUI; skip                                                    |
| `sy`, `bk`    | `sync/plan.rs`, `backup.rs` run                                                                            | action rows "sync now", "backup now" (L)                                    |
| `slk`, `tch`  | clients are pub                                                                                            | later / marketplace                                                         |
| share         | `share/wm.rs` (hyprctl / swaymsg client parsing, matching), `share/wlinput.rs` (wtype / ydotool detection) | window switcher, type-into-window                                           |

These live in the `magic` binary crate; a palette crate cannot depend on it. Round 2 must choose:
move the pure modules to a small shared crate (`crates/magic-sys`?), or let the base plugin shell
out to `magic <cmd> --json` (no new crate, one process per query, needs `magic` on PATH).

## 3. Research: what launchers ship

### 3.1 Built-in features (macOS / Windows)

| feature                | Raycast [1]             | Alfred [2]   | Spotlight 26 [6]      | PT Run [4]                    | PT CmdPal [5]            | Flow [3][8]    | Sol [7]                   |
| ---------------------- | ----------------------- | ------------ | --------------------- | ----------------------------- | ------------------------ | -------------- | ------------------------- |
| app launcher           | Y                       | Y            | Y (Apps mode)         | Y                             | Y                        | Y              | Y                         |
| calculator inline      | Y                       | Y            | (u)                   | `=`                           | `=`                      | Y              | Y                         |
| units / currency       | both                    | (u)          | (u)                   | units only                    | (u)                      | Fend plugin    | —                         |
| date / time zones      | dates                   | (u)          | (u)                   | `)`                           | Y                        | Y              | —                         |
| clipboard history      | Y (text/img/file/color) | Powerpack    | Y (Cmd+4, 30 min–7 d) | —                             | Y                        | plugin         | Y                         |
| snippets / expansion   | Y                       | Powerpack    | Quick Keys only       | —                             | (u)                      | (u)            | (u)                       |
| quicklinks `{query}`   | Y                       | web searches | —                     | URI `//`                      | bookmarks + placeholders | Y              | Y                         |
| window switch / manage | Y (tiling too)          | —            | —                     | Window Walker                 | Y                        | plugin         | Y                         |
| file search            | Y                       | Y            | Y (`kind:`)           | `?`                           | `file`                   | Y (Everything) | (u)                       |
| system commands        | Y                       | Y            | —                     | Y                             | Y                        | Y              | Y                         |
| emoji                  | Y                       | (u)          | —                     | —                             | (u)                      | plugin         | Y                         |
| color picker           | extension               | (u)          | —                     | PowerToys module              | PowerToys module         | plugin         | —                         |
| shell command          | (u)                     | Y            | —                     | `>`                           | `>`                      | Y              | scripts                   |
| dev generators         | extensions              | workflows    | —                     | `#` GUID, hashes, base64, url | (u)                      | plugins        | uuid, nanoid, lorem, JSON |
| process kill           | extension (#1)          | (u)          | —                     | Window Walker                 | (u)                      | plugin         | Y                         |
| notes                  | Y                       | —            | —                     | OneNote search                | —                        | plugin         | scratchpad                |
| extensions             | Store (React/TS)        | Workflows    | App Intents           | C# plugins                    | .NET gallery             | `pm` store     | —                         |

Most installed Raycast extensions [9]: Kill Process 871k, Color Picker 703k, Google Chrome (tabs,
history, bookmarks) 642k, Google Translate 549k, Spotify Player 545k, VS Code (recent projects)
461k, Linear 453k, Slack 377k, Notion 310k, 1Password 284k. PowerToys Run built-in plugins [4]:
Calculator, Program, Folder, Windows Search, Shell, Window Walker, System, Services, Registry,
Settings, Terminal profiles, Time/Date, Unit Converter, Value Generator, URI, Web Search, VS Code
Workspaces, OneNote, History. CmdPal adds WinGet, perf monitors, Remote Desktop, dock/pins [5][14].
Flow featured [3][8]: Spotify, Steam, Clipboard+, Home Assistant, Colors, GitHub, Window Walker,
Process Killer, Fend calculator, Google Translate, Weather.

### 3.2 Linux launchers

| launcher                       | built-in providers                                                                                                                                                                       | note                                               |
| ------------------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------- |
| rofi 2.x [20][21]              | run, drun, window, ssh, filebrowser, keys, script, combi, dmenu                                                                                                                          | window mode wlr only; ecosystem of scripts         |
| fuzzel [22] / tofi [23] / wofi | drun, run, dmenu                                                                                                                                                                         | pickers other scripts drive                        |
| walker + elephant [16][17]     | apps, calc (qalc), files, runner, websearch, clipboard, symbols, provider list, menus, dmenu, arch pkgs, todo, bookmarks, bluetooth, windows, snippets, 1Password/Bitwarden, wireplumber | daemon + UI split; per-provider prefix (`/ : . ;`) |
| anyrun [18]                    | applications, symbols, rink (calc/units), shell, translate, kidex files, randr (Hyprland), stdin, dictionary, websearch, nix-run, niri-focus, actions (power)                            | `.so` plugins                                      |
| Vicinae [19]                   | apps, clipboard history, snippets, files, emoji, calculator, windows/workspaces, browser tabs, fonts, volume, AI, web search                                                             | Raycast-like, Raycast-compatible extension store   |
| Sherlock [25]                  | apps, calc, categories, widgets (weather, music); plugins wiki, dict, clipboard (cliphist)                                                                                               |                                                    |
| pop-launcher [24]              | calc, desktop entries, files, find, pop_shell (windows), pulse, recent, scripts, terminal, web                                                                                           | JSON over stdio plugins `(u)`                      |
| Ulauncher [26]                 | apps, calc, shortcuts, file browser + extension catalogue (bookmarks, clipboard, GitHub, Docker, VS Code, KeePassXC `(u)`)                                                               | hotkey/focus weak on Wayland                       |
| KRunner [28]                   | applications, calculator, bookmarks, windows, baloo files, locations… `(u)`                                                                                                              | D-Bus runners `org.kde.krunner1`                   |
| GNOME Shell `(u)`              | `org.gnome.Shell.SearchProvider2` providers of installed apps                                                                                                                            | a palette could be a _client_ of providers         |

Popular rofi-ecosystem scripts: rofi-calc (qalc: math, units, currency), rofimoji [30] (emoji +
Unicode, typers wtype / ydotool / wl-ime-type, frecency, skin tones), rofi-emoji [31],
networkmanager-dmenu [32] (wifi, VPN, WireGuard, hotspot, Wi-Fi QR / password), rofi-bluetooth
(bluetoothctl), cliphist [29] + picker, rofi-power-menu `(u)`, rofi-pass `(u)`.

Pattern: every Linux launcher that grew beyond `drun` converged on **daemon + providers that wrap
CLI tools**, with a prefix per provider. magic-palette already has that shape; the gap is the
provider set, not the architecture.

### 3.3 UX conventions

| convention                               | who                                                                                 | magic today                             |
| ---------------------------------------- | ----------------------------------------------------------------------------------- | --------------------------------------- |
| action panel (Ctrl/Cmd+K), Enter = first | Raycast [11], CmdPal (Ctrl+K, Ctrl+Enter secondary) [5], PT Run context buttons [4] | `Item.actions` in proto, **no panel**   |
| detail / preview pane                    | Raycast, Alfred Quick Look [2], Flow F1 [3], LaunchBar [10]                         | full-view `Detail` only, unused         |
| fallback commands, user-ordered          | Raycast [11]; `??` web in PT Run / CmdPal                                           | fixed engine list                       |
| aliases per command                      | Raycast [11], Alfred keywords, Spotlight Quick Keys [6], Flow action keywords       | fixed prefixes from manifests           |
| per-command global hotkey                | Raycast, Alfred; CmdPal command links                                               | `magic palette open <plugin.view>` only |
| frecency + reset                         | Raycast "Reset Ranking" [11], PT Run selected-item weight, rofimoji                 | recents list only                       |
| activation prefixes                      | all                                                                                 | yes (`>x`), plus inline offers          |
| inline answers in root search            | calc / convert everywhere                                                           | convert, symbols, tools offers          |
| arguments / forms                        | Raycast quicklink `{query}`, CmdPal placeholders, Alfred UI toolkit                 | prompts (multi-step), `{{param}}` in kh |
| pinned / favourites, Alt+1..9            | CmdPal [5], Raycast favourites                                                      | none                                    |
| navigation stack with breadcrumbs        | Raycast, CmdPal nested pages                                                        | trail + Esc chain (have)                |
| query history (Up on empty)              | Spotlight [6], PT Run `!!`                                                          | per-mode history for submit modes       |
| confirm for destructive                  | Raycast alerts; rofi-power-menu confirm                                             | prompts can do it; no convention        |
| toast / HUD after hide                   | Raycast HUD `(u)`                                                                   | toast while open; `notify` effect       |
| paste into the previous window           | Raycast, Alfred, Spotlight clipboard                                                | copy only                               |
| dmenu mode (stdin → pick → stdout)       | rofi, fuzzel, tofi, walker, Vicinae                                                 | none                                    |

## 4. Wayland / Hyprland feasibility per capability

| capability                 | how                                                                                                                                                                                                                               | caveats                                                                                                                                                                                                  | feasible |
| -------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------- |
| app launch                 | parse `.desktop` in `$XDG_DATA_DIRS/applications` (Name, Keywords, Exec codes, Terminal, Actions, NoDisplay, OnlyShowIn); spawn via `uwsm app --` when under uwsm, else `hyprctl dispatch exec` / `swaymsg exec` / detached spawn | detach from the daemon's cgroup or apps die with it (`systemd-run --user --scope` fallback); icons = new render cost (section 7)                                                                         | yes      |
| window switcher            | `hyprctl clients -j` + `dispatch focuswindow address:`; `swaymsg -t get_tree` + `[con_id] focus`; parsing exists in `share/wm.rs`                                                                                                 | Hyprland Lua config changes dispatch syntax (`HyprSyntax` in `wlinput.rs` handles it); generic = wlr-foreign-toplevel (not KWin/Mutter) [36]                                                             | yes      |
| clipboard history          | own watcher on `ext-data-control-v1` / `wlr-data-control` in the daemon (SCTK already linked), or read `cliphist list/decode` if installed [29]                                                                                   | not on Mutter [35]; a watcher = wakeups while hidden (breaks the 0-wakeup budget unless event-driven only); secrets in history → skip password-manager hints (`x-kde-passwordManagerHint`), cap + expiry | yes, M-L |
| paste / type into window   | hide, then `wtype` (virtual-keyboard) or ydotool; detection exists in `share/wlinput.rs`                                                                                                                                          | focus must return to the previous window first (layer surface unmap does it); Firefox quirks [30]                                                                                                        | yes      |
| power / session            | `systemctl suspend/reboot/poweroff`, `loginctl lock-session`, `hyprctl dispatch exit`, `swaymsg exit`                                                                                                                             | confirm step; lock needs hypridle/hyprlock listening `(u)`                                                                                                                                               | yes      |
| power profile              | `pp` backends (powerprofilesctl / busctl / tuned-adm)                                                                                                                                                                             | logic in `magic`                                                                                                                                                                                         | yes      |
| audio                      | `wpctl status/set-volume/set-mute/set-default`, fallback `pactl`                                                                                                                                                                  | parse `wpctl status` text (fragile) or `pw-dump` JSON                                                                                                                                                    | yes      |
| brightness                 | `brightnessctl -m`                                                                                                                                                                                                                | permissions `(u)`                                                                                                                                                                                        | yes      |
| bluetooth                  | `bluetoothctl devices/connect/disconnect/power`                                                                                                                                                                                   | text parsing; D-Bus `org.bluez` cleaner but heavier                                                                                                                                                      | yes      |
| wifi / VPN                 | nmcli (have); `connection up/down` for VPN; `device wifi show-password` [32]                                                                                                                                                      | iwd-only systems: `iwctl` (later)                                                                                                                                                                        | yes      |
| notifications DND          | `makoctl mode`, `swaync-client -d` `(u)`                                                                                                                                                                                          | per-daemon                                                                                                                                                                                               | yes, L   |
| screenshot / colour picker | `grim -g "$(slurp)"`, `hyprpicker -a`                                                                                                                                                                                             | palette must hide first; hyprpicker Hyprland-only `(u)`                                                                                                                                                  | yes      |
| media                      | `playerctl` or MPRIS D-Bus                                                                                                                                                                                                        | no D-Bus client in the palette today (busctl shell-out is enough)                                                                                                                                        | yes      |
| calculator                 | own `convert` (have); richer: `fend-core` / `numbat` crate `(u)` or shell `qalc`                                                                                                                                                  | crate adds size; qalc optional at runtime                                                                                                                                                                | yes      |
| currency                   | Frankfurter JSON (`api.frankfurter.dev/v1/latest`) [37], daily, cache in `$XDG_CACHE_HOME`                                                                                                                                        | needs `net`; offline = last cache with its date shown                                                                                                                                                    | yes      |
| time zones                 | `jiff` is in the tree (kh uses `TimeZone`) → `3pm berlin in tokyo`                                                                                                                                                                | city → zone table = data size                                                                                                                                                                            | yes      |
| file search                | fd / rg (have), `plocate` option                                                                                                                                                                                                  | preview pane needs text sniff + size cap                                                                                                                                                                 | yes      |
| passwords                  | `pass`, `rbw`, `op` (ee has an `op` client)                                                                                                                                                                                       | never in recents / history / logs; auto-clear clipboard                                                                                                                                                  | yes, M   |
| browser bookmarks/history  | Chromium `Bookmarks` JSON; Firefox `places.sqlite` (copy first) `(u)`                                                                                                                                                             | sqlite = new dep (size); Chromium JSON is free                                                                                                                                                           | partly   |
| ssh hosts                  | parse `~/.ssh/config` → `run_terminal ssh host`                                                                                                                                                                                   | `Include`, wildcards                                                                                                                                                                                     | yes      |
| process kill               | `/proc` (or `ap` grouping) → `kill`                                                                                                                                                                                               | confirm; own-uid only                                                                                                                                                                                    | yes      |
| systemd units              | `systemctl --user list-units --output=json`                                                                                                                                                                                       |                                                                                                                                                                                                          | yes, L   |
| keybind cheat sheet        | `hyprctl binds -j` `(u)`                                                                                                                                                                                                          | Hyprland only                                                                                                                                                                                            | yes      |
| workspaces / monitors      | `hyprctl workspaces -j`, `dispatch workspace`, `movetoworkspace` `(u)`                                                                                                                                                            | Hyprland / sway only                                                                                                                                                                                     | yes      |
| per-command global hotkey  | compositor binds calling `magic palette open <id>`; `magic doctor` prints the lines                                                                                                                                               | no portable global-shortcut API worth using (portal GlobalShortcuts is not on Hyprland by default `(u)`)                                                                                                 | yes      |
| snippet text expansion     | needs a global key grabber                                                                                                                                                                                                        | not possible cleanly on Wayland; offer "pick snippet → type" instead                                                                                                                                     | no       |
| window tiling commands     | compositor's job on Hyprland / sway                                                                                                                                                                                               | skip                                                                                                                                                                                                     | n/a      |

## 5. Candidate features

Value H/M/L (how often a launcher user needs it, weighted by the research above), cost S (≤ 1 day
of agent work), M (2-4), L (more). WL = Wayland/Hyprland feasibility. Target crate: `core` =
`palette-core`, `ui` = `magic-palette`, `base` = the new base-plugin crate (section 6), `decl` =
declarative plugin in `plugins/`, `kh` = `palette-kaihuman`, `magic` = CLI.

### 5.1 Framework (UX conventions)

| id  | feature                                                                                                 | value                            | cost | WL  | target                    |
| --- | ------------------------------------------------------------------------------------------------------- | -------------------------------- | ---- | --- | ------------------------- |
| U1  | action panel (Ctrl+K): lists `Item.actions`, filterable, shows keys; Ctrl+Enter = second action         | H                                | M    | ok  | core + ui                 |
| U2  | side preview pane (text / md / key-value; lazy `preview` request per selected item, debounced)          | H                                | M    | ok  | core + ui                 |
| U3  | frecency ranking (count + recency decay per item id, per mode + root; "reset ranking" action)           | H                                | S-M  | ok  | core                      |
| U4  | root search over all plugins' commands and `main` modes with one ranking                                | H                                | M    | ok  | core                      |
| U5  | aliases: `[alias]` in `palette.toml` (alias → mode / item / quicklink), user prefix overrides           | H                                | S    | ok  | core                      |
| U6  | fallback commands: ordered, user-editable list (web engines, ask, translate, files, run)                | M                                | S    | ok  | core                      |
| U7  | per-command entry points: `magic palette open <mode                                                     | item>`; doctor prints bind lines | M    | S   | ok                        | magic + ui |
| U8  | subtitle / title ellipsis (O1)                                                                          | H                                | S-M  | ok  | ui                        |
| U9  | paste-to-previous-window effect `type_text` / `paste` (wtype / ydotool), permission `input`             | H                                | M    | ok  | core + ui                 |
| U10 | confirm convention (`confirm = "…"` on item/action → y/N step)                                          | M                                | S    | ok  | core                      |
| U11 | pinned items + Alt+1..9 quick pick                                                                      | M                                | S    | ok  | core + ui                 |
| U12 | icons per row (themed icon lookup, svg/png decode)                                                      | M                                | L    | ok  | ui                        |
| U13 | dmenu mode: `magic palette pick [--prompt]` stdin → choice on stdout                                    | M                                | M    | ok  | magic + ui                |
| U14 | per-plugin settings from manifest (`[[setting]]` → `palette.toml [plugin.<name>]`, editable in-palette) | M                                | M    | ok  | core                      |
| U15 | `secret_set` (O3), `save_as` portal (O6), action `mode` (O10), `query --plugins` (O9)                   | M                                | S-M  | ok  | core + ui                 |
| U16 | pointer hover + click in panel / pane                                                                   | L                                | S    | ok  | ui                        |
| U17 | query history on Up at empty input                                                                      | L                                | S    | ok  | core                      |
| U18 | grid view (emoji, colours)                                                                              | L                                | M    | ok  | ui                        |
| U19 | HUD after hide ("Copied")                                                                               | L                                | S    | ok  | ui (notify effect exists) |

### 5.2 Base plugins

| id  | plugin / feature                                                                                                                               | value | cost     | WL                                 | target                         |
| --- | ---------------------------------------------------------------------------------------------------------------------------------------------- | ----- | -------- | ---------------------------------- | ------------------------------ |
| F1  | **apps**: `.desktop` launcher, desktop actions, frecency, terminal apps, uwsm-aware                                                            | H     | M        | ok                                 | base                           |
| F2  | **windows**: switch / close / move to workspace (Hyprland, sway)                                                                               | H     | S-M      | Hyprland + sway                    | base (reuse `share/wm.rs`)     |
| F3  | **clipboard** history: text first, images later; pin, delete, paste-to-window; cliphist reader as phase 1                                      | H     | M-L      | not GNOME                          | base (+ ui for native watcher) |
| F4  | **calc**: move `convert`; add currency (Frankfurter cache), time zones, percentages, more units; answer on Enter = copy, history               | H     | M        | ok                                 | base                           |
| F5  | **system**: lock, suspend, logout, reboot, poweroff, power profile, DND; confirm on destructive                                                | H     | S        | ok                                 | base                           |
| F6  | **emoji / symbols**: full Unicode emoji set with keywords (generated table), skin tone, frecency, type-into-window                             | H     | M        | ok                                 | base                           |
| F7  | **files**: move; preview pane, open-with, reveal, copy path, plocate option                                                                    | M     | S-M      | ok                                 | base                           |
| F8  | **network**: move wifi; VPN up/down, show password, later QR                                                                                   | M     | S        | NetworkManager                     | base                           |
| F9  | **audio**: output / input device switch, volume, mute (wpctl)                                                                                  | M     | S-M      | PipeWire                           | base                           |
| F10 | **bluetooth**: power, connect / disconnect paired                                                                                              | M     | S        | BlueZ                              | base                           |
| F11 | **translate**: move; key via `secret_set`; language picker                                                                                     | M     | S        | ok                                 | base                           |
| F12 | **web**: engines + ask + link tools as quicklinks with `{query}`; user quicklinks in `palette.toml`                                            | H     | S        | ok                                 | core (fallback) + decl         |
| F13 | **snippets / commands**: local `*.md` / toml snippets with `{{param}}`; copy / type / run in terminal / background (generalises kh `>x`, `>p`) | M     | M        | ok                                 | base; kh = remote source       |
| F14 | **process**: list by app (`ap` grouping), kill with confirm                                                                                    | M     | S-M      | ok                                 | base                           |
| F15 | **dev tools**: uuid (v4/v7), hashes, base64, url-encode, jwt decode, json pretty, epoch, lorem                                                 | M     | S        | ok                                 | base (calc family)             |
| F16 | **colour**: pick from screen (hyprpicker), convert (have), recent colours                                                                      | M     | S        | Hyprland                           | base                           |
| F17 | **github**: search, my work, repos (from kh), needs token                                                                                      | M     | M        | ok                                 | base or own plugin             |
| F18 | **claude**: Code launcher (core today) + usage (kh today)                                                                                      | M     | S-M      | ok                                 | own bundled plugin             |
| F19 | **notes**: local scratchpad / floating note in the built-in editor                                                                             | M     | S-M      | ok                                 | base (+ `palette-edit`)        |
| F20 | **magic**: rows for eee repos (open in terminal / editor / file manager), rr commands, sync / backup now, power profile                        | M     | M        | ok                                 | base via `magic --json`        |
| F21 | **ssh** hosts → terminal                                                                                                                       | M     | S        | ok                                 | base                           |
| F22 | **hyprland**: workspaces, keybind cheat sheet, dispatchers, monitors                                                                           | M     | S-M      | Hyprland only                      | base                           |
| F23 | **screenshot**: region / window / output → clipboard or file (grim + slurp)                                                                    | M     | S        | wlroots                            | base                           |
| F24 | **media**: play / pause / next, now playing (playerctl)                                                                                        | L     | S        | ok                                 | base                           |
| F25 | **passwords**: pass / rbw / op → type or copy with auto-clear                                                                                  | M     | M        | ok                                 | marketplace plugin             |
| F26 | **browser**: Chromium bookmarks JSON; tabs need an extension                                                                                   | L-M   | M        | ok                                 | marketplace plugin             |
| F27 | **timer / reminders**: `5m tea` → notify                                                                                                       | L     | S        | needs daemon timer (wakeup budget) | base                           |
| F28 | **dictionary**, **weather**, **packages** (dnf / pacman), **systemd units**, **docker**                                                        | L     | S-M each | ok                                 | marketplace                    |
| F29 | kaihuman: thin after F13/F17/F18/F19 move out; keeps bookmarks, capture, ideas, business, repo files, actions, login                           | —     | M        | —                                  | kh                             |

Suggested first cut for round 2 to challenge (covers the top of every launcher's list):
framework U1 U2 U3 U4 U5 U8 U9 U15, plugins F1 F2 F3 F4 F5 F6 F12, then moves F7 F8 F11.

## 6. Where base plugins should live (question for round 2)

| option                                                                                                                                                          | for                                                                                                                                                                                                            | against                                                                                                                                                                                                         |
| --------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| A. keep adding modes to `palette-core`                                                                                                                          | no new crate; `query` sees them                                                                                                                                                                                | core grows (already ~6 k LOC of modes); `magic` links core → risk for the +1 MB budget; no enable/disable, no permissions shown                                                                                 |
| B. one new crate `palette-base`, runtime `bundled`, one manifest per plugin (`plugins/base-*/plugin.toml`), linked into `magic-palette` like `palette-kaihuman` | same mechanism as kaihuman; per-plugin enable/disable, prefixes and permissions visible; core shrinks to engine + proto + host; in-process (no child start cost) if the bundled runtime allows, else one child | must check how `bundled` runs today (`--plugin kaihuman` = a child process of the same binary): one child per plugin = RSS and start cost × N; needs "default-installed" semantics (no consent prompt, no lock) |
| C. `exec` plugins shipped as scripts                                                                                                                            | no binary growth                                                                                                                                                                                               | slow start, per-OS scripts, no tests in the Rust suite                                                                                                                                                          |
| D. declarative only                                                                                                                                             | free                                                                                                                                                                                                           | only fits F12                                                                                                                                                                                                   |

Recommendation to evaluate: **B**, with one process for all base plugins (a single bundled
"base" host exposing several plugin manifests, or an in-process fast path for trusted bundled
plugins), plus **D** for web/quicklinks. Pure, dependency-free pieces (calc, emoji table) may stay
compiled into core if `magic palette query` must keep answering without the daemon binary; round 2
decides whether `query` moves entirely behind `magic-palette` (it already execs it).

Open design points: default-enabled plugin set and how a user disables one; prefix clashes
between base and kaihuman (`f`, `c`, `w`, `s` are taken); migration of `recents.json` ids when
modes move from `core.<mode>` to `base-<plugin>.<mode>`; where `share/wm.rs` / `wlinput.rs` /
`apps/group.rs` / `power/backend.rs` go (shared crate vs `magic --json`).

## 7. Performance and size (later round; note now, do not design around it yet)

- Today: 36 MB stripped; release profile = `lto = "thin"` only. Untested levers: `opt-level = "s"`
  for blitz/stylo/vello_cpu via `[profile.release.package.*]`, fat LTO, `codegen-units = 1`,
  `panic = "abort"` (check plugin-host unwinding assumptions), dropping unused Blitz/stylo
  features, one HTTP/TLS stack (check `cargo tree -d`), `cargo bloat --crates` as the baseline.
  Root `Cargo.toml` is template-owned → needs the owner or a seed-file route.
- New features that threaten the budgets: icons (U12: svg/png decoders, icon-theme lookup, image
  cache RSS), clipboard watcher (wakeups while hidden; must be purely event-driven and excluded
  from or added to the 0-wakeup test), full emoji table (~1 900 entries + keywords ≈ 150-250 KiB;
  colour emoji font rendering in Blitz **unverified**), currency (no new dep if the existing HTTP
  client is reused), time-zone city table, sqlite (F26: avoid).
- Each base plugin should state its cold cost (first query) and stay lazy: nothing scanned at
  daemon start except what the first frame needs; `.desktop` scan cached with mtime check.
- Perf tests to add with the features: root search over N plugins (U4) ≤ 0.5 ms for 2 k commands,
  apps cold scan ≤ 30 ms for 300 entries, preview request never blocks key → frame.

## 8. Risks and unknowns

1. **Verification gap**: nothing here runs on real Hyprland; headless sway is the only compositor.
   Window switcher, clipboard watcher, paste-to-window and power commands are exactly the parts
   that differ per compositor. Mitigation: fakes for `hyprctl`/`swaymsg`/`wpctl`/`bluetoothctl`
   in the mock `bin/` (as for nmcli), sway e2e where possible, owner checklist (O16).
2. **Blitz limits**: no `text-overflow`; side pane and action panel are new layouts in a pooled
   row document; images/icons and colour emoji are unproven with the CPU renderer.
3. **Wakeup and RSS budgets** vs clipboard history and timers (section 7).
4. **Security**: clipboard history stores secrets (need exclusion + expiry + 0600 store);
   `type_text`/paste = input injection (new permission, never for unreviewed marketplace plugins
   without consent); power commands need confirm; passwords plugin must bypass recents/logs.
5. **Scope**: the long list is ~3× what one round can ship; round 2 must cut. The framework items
   (U1-U5, U9) gate most plugin value and touch `engine/state.rs` (2.2 k LOC), a merge hot spot
   with parallel sessions on this branch.
6. **Crate move churn**: moving modes out of core changes mode ids (recents, help, docs, tests,
   mock scripts, README screenshots).
7. **Template-owned files**: release profile and release workflow changes are the owner's.
8. **Research gaps**: Alfred/Flow popularity rankings, Raycast HUD/time-zone details, hyprctl
   wiki pages, GNOME search-provider doc and rofi-power-menu/rofi-pass pages were not fetched;
   rows marked `(u)` rest on background knowledge. Vicinae's Raycast-extension compatibility was
   read from its README only; no judgment yet on whether magic should offer a compatible API
   (likely no: needs a JS runtime).

## 9. Questions for round 2

1. Base-plugin packaging: option B as recommended? One process or in-process?
2. Which modes leave core, and does `magic palette query` keep any without `magic-palette`?
3. First cut (end of 5.2) vs budget; what is explicitly deferred to the marketplace?
4. Clipboard: cliphist reader only, or a native `ext-data-control` watcher in the daemon?
5. Calculator engine: extend own `convert`, or adopt a crate (`fend-core`/`numbat`) and its size?
6. Shared system code: new shared crate vs `magic --json` shell-outs.
7. Icons: in or out of round 4 (largest single cost/size item)?
8. Prefix map for the default set; alias config format.
9. Proto: do U1/U2/U9 fit in protocol v1 as additive fields + caps, or is this v2?

## Sources

1. Raycast manual: https://manual.raycast.com/llms.txt
2. Alfred: https://www.alfredapp.com/powerpack/ , https://www.alfredapp.com/help/features/
3. Flow Launcher: https://github.com/Flow-Launcher/Flow.Launcher
4. PowerToys Run: https://learn.microsoft.com/en-us/windows/powertoys/run
5. PowerToys Command Palette: https://learn.microsoft.com/windows/powertoys/command-palette/overview
6. Spotlight in macOS 26: https://www.macrumors.com/how-to/do-more-with-spotlight-in-macos-tahoe/ ,
   https://9to5mac.com/2025/06/10/macos-26-spotlight-gets-actions-clipboard-manager-custom-shortcuts/
7. Sol: https://github.com/ospfranco/sol
8. Flow plugin manifest: https://raw.githubusercontent.com/Flow-Launcher/Flow.Launcher.PluginsManifest/plugin_api_v2/plugins.json
9. Raycast store by popularity: https://www.raycast.com/store?sort=popular
10. LaunchBar: https://geolocation.obdev.at/products/launchbar/features.html
11. Raycast action panel, aliases/hotkeys, fallback commands: https://manual.raycast.com/action-panel ,
    https://manual.raycast.com/command-aliases-and-hotkeys , https://manual.raycast.com/fallback-commands
12. (blog, weak) https://www.lilachbullock.com/best-raycast-extensions/
13. Alfred Gallery: https://alfredapp.com/workflows
14. PowerToys 0.100 notes: https://devblogs.microsoft.com/commandline/powertoys-0-100-is-here-new-shortcut-guide-command-palette-improvements-and-much-more/
15. CmdPal extensions: https://microsoft.github.io/CmdPal-Extensions/
16. Walker: https://github.com/abenz1267/walker
17. Elephant: https://github.com/abenz1267/elephant
18. Anyrun: https://github.com/anyrun-org/anyrun
19. Vicinae: https://github.com/vicinaehq/vicinae , https://docs.vicinae.com/
20. rofi (Wayland fork merged): https://github.com/lbonn/rofi
21. Arch wiki, rofi: https://wiki.archlinux.org/title/Rofi
22. fuzzel: https://codeberg.org/dnkl/fuzzel
23. tofi: https://github.com/philj56/tofi
24. pop-launcher: https://github.com/pop-os/launcher
25. Sherlock: https://github.com/Skxxtz/sherlock
26. Ulauncher: https://github.com/Ulauncher/Ulauncher
27. Albert: https://albertlauncher.github.io/
28. KRunner: https://develop.kde.org/docs/plasma/krunner/
29. cliphist: https://github.com/sentriz/cliphist
30. rofimoji: https://github.com/fdw/rofimoji
31. rofi-emoji: https://www.github.com/Mange/rofi-emoji
32. networkmanager-dmenu: https://github.com/firecat53/networkmanager-dmenu
33. Kando: https://github.com/Kando-Menu/Kando
34. Hyprland wiki (not fetched): https://wiki.hypr.land/Configuring/Using-hyprctl/
35. ext-data-control-v1: https://wayland.app/protocols/ext-data-control-v1
36. wlr-foreign-toplevel-management: https://wayland.app/protocols/wlr-foreign-toplevel-management-unstable-v1
37. Frankfurter: https://api.frankfurter.dev/v1/latest?base=EUR
