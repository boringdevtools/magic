# palette-0: kaihuman desktop-palette inventory

Source: `/home/user/kaihuman/apps/desktop-palette` (Tauri 2 + Rust, ~5.5k lines Rust in `src-tauri/src`) and `/home/user/kaihuman/packages/palette` (TS UI + logic, `@kaihuman/palette`, ~7k lines incl. tests). Facts as read; nothing run.
Legend: **G** generic launcher, **K** kaihuman/GitHub-repo specific. `R:` = `src-tauri/src/`, `P:` = `packages/palette/src/`.

## 1. Architecture
- Two Rust bins: `kaihuman-palette` (daemon, Tauri/WebKitGTK, `R:main.rs`) and `kaihuman-palette-toggle` (tiny client, `R:bin/kaihuman-palette-toggle.rs`, links only `R:lib.rs`).
- IPC: Unix socket `$XDG_RUNTIME_DIR/kaihuman-palette.sock` (fallback tmp dir), one line `<cmd> <sent_at_ms>\n`; cmds `toggle show hide quit daemon braindump`. Toggle starts the daemon (sibling binary) when no listener; daemon then shows. Startup latency measured from `sent_at`. (G)
- UI: Preact web UI in a hidden webview; all backend calls = one Tauri command `palette_request(request)` -> `R:requests.rs::handle` (serde enum `Request`, mirrors `PaletteProtocol` in `P:protocol.ts`, ~50 request types). Extras: `copy_text`, `hide_palette`, `hide_braindump`, `webview_ready`, `braindump_ready`, `save_braindump_file`, `console_login`. Events: `palette:show/hide`, `braindump:open/hidden`. (`apps/desktop-palette/src/main.ts`, `src/braindump.ts`)
- Windows: `palette` = wlr-layer-shell Overlay, namespace `kaihuman-palette`, full-output anchor, exclusive keyboard, exclusive zone -1, transparent/undecorated, panel centered, click on dim area closes (`R:layer.rs`, `main.rs`). Falls back to a plain window on GNOME/X11. `braindump` = ordinary window 760x520, title `kaihuman-braindump` (for WM float rules), not overlay.
- No tray, no global hotkey (compositor binds the toggle bin), no settings UI window. GDK_BACKEND=wayland forced when WAYLAND_DISPLAY set.
- Deps: tauri 2, tauri-plugin-dialog (save dialog), reqwest (rustls), keyring (secret-service), rpassword, gtk 0.18, gtk-layer-shell 0.8, serde, url, base64, percent-encoding. External tools: `xdg-open`, `wl-copy`, `notify-send`, `ghostty`, `nmcli`, `fd`/`find`, `rg`/`grep`, `bash`.

## 2. Main search (no prefix) - `P:command-palette.ts` (1.7k lines)
| Feature | Impl | Notes | G/K |
|---|---|---|---|
| Bookmarks, local fuzzy search as you type | `P:bookmarks.ts`, `R:bookmarks.rs` | file `.kh/browser.bookmarks.json` from GitHub, ETag cache 1 h, bg refresh; useCount ignored on desktop | K (data), G (search) |
| Web search fallback, engines list, first = default on Enter | `P:command-palette.ts`, formats `palette-settings.ts` | 15 default engines (Google, DDG, Ecosia, Amazon(.de), Reddit, Bing, Brave, Startpage, Wikipedia, YouTube, GitHub, SO, Yahoo, Qwant); `{query}` URL templates + params | G |
| Tab = repo code search | `R:github.rs` `/search/code` | opens hit in console | K |
| Actions list (see 4) | `P:actions.ts::repoActions` | multi-step prompts (masked secret supported), `children` submenus, `choices` | G engine / K content |
| Recent (last 10 actions/opens) | `R:recents.rs` -> `$XDG_STATE_HOME/kaihuman/recents.json`; per-mode ids `mode-recents.json` | | G |
| Inline offers: Capture "...", Search files "...", conversions (color/sum/0x/timestamp/quantity) | `P:knowledge.ts`, `P:local-files.ts`, `P:convert.ts` | | mixed |
| Help `?` lists prefixes/keys/actions | `P:command-palette.ts::helpMode` | | G |
| Keys | same file ~l.1545-1600 | Esc back/close, Up/Down wrap, Tab or Right-at-end = children/repo-search, Backspace on empty leaves mode, Enter run, Ctrl/Cmd+S saveAs, Ctrl/Cmd+Enter copy (editor) | G |
| Mode prefix rule | `>p` form; a prefix that a longer one starts with needs a space (`>l` vs `>le`, `>i` vs `>id`) | | G |
| Shadow-DOM styling, `placement: 'center'`, hostId `kaihuman-command-palette` | `P:command-palette.ts` | no theming option | G |

## 3. Prefix modes (`BUILT_IN_PALETTE_PREFIXES` in formats `palette-settings.ts`)
| Prefix | What | Impl (TS / Rust) | External API / tool | G/K |
|---|---|---|---|---|
| `b` | bookmarks only | command-palette.ts | - | K data |
| `a` | ask AI: ChatGPT, Claude, Gemini, Copilot, Perplexity (settings-driven; copies question too) | command-palette.ts | URLs `chatgpt.com/?q=`, `claude.ai/new?q=`, `gemini.google.com/app?q=`, `github.com/copilot?q=`, `perplexity.ai/search?q=` | G |
| `p` | prompts from every `*.prompts.md` | actions.ts, formats `prompts.ts` / `prompts.rs` | GitHub tree + contents; cache 5 min `prompts.json`; copy via wl-copy | K |
| `t` | DeepL translate, targets EN-US+DE, `fr:` prefix, last 20 texts | translate.ts / `translate.rs` | POST `api-free.deepl.com/v2/translate` (key ends `:fx`) else `api.deepl.com`; key: env `DEEPL_AUTH_KEY` > `$XDG_CONFIG_HOME/envvars/deepl.env` > keyring `deepl-api-key`; history `translations.json` | G |
| `r` | GitHub repos, Tab = issues/PRs/actions/releases/discussions/commits/branches/tags/wiki/projects/insights/settings | actions.ts / `repos.rs` | GET `/user/repos`; ranks by omarchy `~/.config/eee/counts` (`$EEE_COUNTS_FILE`) | G-ish (GitHub) |
| `g` | GitHub search: repo -> issues/pulls -> term, opens github.com search URL | actions.ts | `/user/repos` | G-ish |
| `gw` | GitHub work: review-requested / assigned / failing PRs | actions.ts, protocol `GITHUB_WORK_QUERIES` / `github.rs::work` | GET `/search/issues` | G-ish |
| `f` | repo files: todo, action log, events, prompts, commands; open in console or add entry | entries.ts, formats `entries.ts` / `entries.rs` | tree `GET /repos/{r}/git/trees/HEAD?recursive=1`, contents GET/PUT with sha | K |
| `x` | `.commands.md` library; fill `{{name}}` prompts; Copy / Run in ghostty / Run in background (notify-send result) | actions.ts, formats `commands.ts` / `commands.rs` | `ghostty -e bash -c` with `$1`; `bash -c` from $HOME; cache 5 min `commands.json` | K data, G runner |
| `d` | braindumps list (New first, search text, Tab -> Open/Delete (type DELETE)); old local dumps (25 kept) | actions.ts, braindump-window.ts / `braindumps.rs`, `dumps.rs` | see 5 | K |
| `c` | Claude Code: repo from `$EEE_HISTORY_FILE` / `~/.config/eee/history`, prompt -> opens `https://claude.ai/code?prompt=&repo=&branch=main` | actions.ts / `claude.rs` | xdg-open | G-ish |
| `u` | Claude usage per account (rate-limit windows, pace, resets, spend), age tone green<15m/yellow<1h/red; bg refresh at 5 min | claude-usage.ts / `claude.rs` | GET `https://api.anthropic.com/api/oauth/usage` (beta `oauth-2025-04-20`); refresh POST `https://platform.claude.com/v1/oauth/token`, client_id `9d1c250a-...`; reads/writes `<acct>/.credentials.json` (0600); accounts `$OMARCHY_CLAUDE_USAGE_CONF` / `~/.config/omarchy/claude-usage.conf` (`name = /path/.claude`), default `~/.claude`; cache `claude-usage.json` | G (personal) |
| `w` | Wi-Fi: radio toggle row, networks (connected first, by signal, bars), connect with masked password, Refresh | wifi.ts / `wifi.rs` | `nmcli -t` with `LC_ALL=C`, args not via shell, 30 s connect wait | G |
| `k` | convert: colors, bases, arithmetic, timestamps, metric<->US units, px<->cm at 80/150/300 dpi, case, lorem | convert.ts, units.ts (463 l) | none | G |
| `s` | symbols/emoji/kaomoji by name, Enter copies | symbols.ts (static table) | wl-copy | G |
| `q` | capture to KB: writes `.kh/raw/<epoch>-<slug>.md` (as `kaihuman capture`), result opens in console | knowledge.ts / `requests.rs::capture_knowledge` | contents PUT, create-only | K |
| `id` | ideas `.kh/ideas/<slug>.md`: list open by activity, search all, "New idea: ..." seed, `slug: text` = Log entry; author `human` | ideas.ts, formats `ideas.ts` / `ideas.rs` | folder listing + per-file blob sha cache `ideas.json`; PUT with sha | K |
| `o` | local files in $HOME: names; `c:` contents; `a:` whole FS (not /proc /sys /dev /run); max 25+25 hits, 10 s (30 s `a:`), hidden/node_modules/gitignored skipped; Enter xdg-open, Tab = open folder or in ghostty | local-files.ts / `files.rs` | `fd`/`find`, `rg`/`grep -r`; runs on Enter not as-you-type | G |
| tools `l e m n i` | link tools: Tsuga logs (`app.tsuga.com/explorer?query=`), LEO, Google Maps, npm, IMDb; more from settings | command-palette.ts `toolMode` | URLs only | G (list is personal) |
| business capture | `todo acme: ...`, `log acme: ...`, `timer acme/website`, `stop timer`; writes `.kh/business/...` | business.ts, formats `business/` / `business.rs` | contents GET/PUT; `.kh/business/business.yaml` | K |
- Browser-only (hidden on desktop via `BROWSER_ONLY`): `tabs`, `tabs-save`, `import-chrome-bookmarks`.

## 4. Actions (`repoActions` + desktop)
Add a note... (dump / quick-note file / `.actionlog.md` with `#tags`, `RepoRequest FETCH_QUICK_NOTES`, `DUMP_NOTE`); Switch repository... (`GET_REPOS`/`SET_REPO`); Sync with GitHub now (`SYNC_NOW`: re-fetch bookmarks, ignores hourly budget); Set the DeepL API key... (keyring); Open the kaihuman console (`https://app.kaihuman.com`); Log in with the kaihuman console (desktop only, `R:console_login.rs`).
CLI (`R:main.rs::parse_args`): `kaihuman-palette [toggle|show|hide|quit|daemon|braindump]`, `login [--paste] [--repo o/n]`, `logout`, `native-host install <ext-id>`, `chrome-extension://<id>/` = native host mode.

## 5. Braindump window (`P:braindump-window.ts` 494 l, `R:braindumps.rs` 879 l)
- Plain text area, cursor focused; autosave 400 ms after last key to `$XDG_DATA_HOME/kaihuman/braindumps/<owner>/<name>/<id>.md` (+ `<id>.json` = last-synced snapshot); empty text deletes; untouched new = never created. Id = creation ms (`BraindumpId`, digits only).
- Sync to repo `.kh/braindumps/<id>.md` via GitHub contents API: on hide/switch, 30 s idle, <=2 min while typing, retry 60 s after failure, at daemon start. Reconciliation table (md/json presence -> create/update/delete/synced); remote-changed + local-changed = keep both (other becomes new braindump); delete only the version last seen. Status line `saved here` / `synced HH:MM` / error.
- Keys: Esc hide+sync, Ctrl+N new, Ctrl+O list/filter, Ctrl+Enter copy all + hide, Ctrl+F find (mark overlay, Enter/Shift+Enter), Ctrl+I promote to idea (`.kh/ideas/<slug>.md`, title = first line, `#`/`##` -> `###`, braindump deleted; existing slug untouched). Save-as dialog via `tauri-plugin-dialog`, `R:dumps.rs::export` writes under `~/`, never overwrites.
- `suggested_filename` from first line.

## 6. Auth, sync, network
| What | Detail | Where |
|---|---|---|
| Login | open `https://app.kaihuman.com/auth/cli?port=<p>&state=<128-bit hex>`; console (`apps/console/src/lib/cli-callback.ts`, route `/auth/cli`) POSTs form `token,state,repo` to `http://localhost:<p>/callback`; palette listens 127.0.0.1 random port 5 min, state-checked; legacy query-string redirect still read; token checked with `can_read_repo` (GET `/repos/{r}`) before storing | `R:console_login.rs`, `main.rs::store_login` |
| Token store | Secret Service keyring service `kaihuman-palette`, user `github-token`; dev override env `KAIHUMAN_GITHUB_TOKEN`; `--paste` reads stdin/tty (rpassword) | `R:config.rs` |
| Upstream of token | console's auth uses `apps/auth-worker` (GitHub OAuth authorize/access_token; not called by palette directly) | not imported |
| GitHub API | `https://api.github.com` (override `KAIHUMAN_GITHUB_API`), `Accept: application/vnd.github+json`, `If-None-Match` ETag; endpoints: `/repos/{r}/contents/{path}` GET/PUT/DELETE, `/repos/{r}/git/trees/HEAD?recursive=1`, `/repos/{r}`, `/search/code`, `/search/issues`, `/user/repos` | `R:github.rs` (608 l) |
| Console deep link | `https://app.kaihuman.com/files/<url-encoded path>?repo=<owner%2Fname>` (`console_file_url`) | `R:github.rs`, `P:actions.ts::CONSOLE_URL` |
| Repo choice | `$XDG_CONFIG_HOME/kaihuman/palette.json` (current repo, changed_at, used list); no built-in default | `R:config.rs` |
| Chrome native host | `com.kaihuman.palette`; 4-byte native-endian length + JSON; only `SYNC_REPO` (newer changed_at wins); manifest `NativeMessagingHosts/` of chrome/chromium/brave/edge/vivaldi under `$XDG_CONFIG_HOME`; migrates old `com.lifosy.palette` | `R:native_host.rs` |
| Legacy migration | `lifosy` dirs/keyring -> `kaihuman` lazily | `R:config.rs` |
| Not used | `packages/core`, `auth-worker`/`share-worker` (no runtime link), `kb-mcp` (only reads the same `.kh/ideas/` files; no palette code). Shared contract = `packages/formats` (see 7) | |

## 7. Files / formats the palette reads or writes (repo = GitHub repo, all via contents API)
| Path | Format | Owner |
|---|---|---|
| `.kh/browser.bookmarks.json` | JSON `{id,title,url,tags,createdAt,updatedAt,useCount,pinned}` | console Bookmarks widget (`packages/ui/.../BookmarksLogic.ts`) |
| `.kh/command-palette.settings.json` | JSON `{searchEngines[],assistants[],tools[]}` entries `{name|prefix,url,params[{key,value,empty?}],description?}`; `{query}` placeholder; cache 5 min | formats `palette-settings.ts` |
| `*.prompts.md` / `*.commands.md` | markdown `## Title #tags` + body/```sh``` with `{{param}}`; spec `doc/commands-format.md` | formats `prompts.ts`, `commands.ts` |
| `.kh/ideas/<slug>.md` | idea file (seed/log, frontmatter+sections; `doc/ideas.md`) | formats `ideas.ts`; kb-mcp reads |
| `.kh/braindumps/<ms>.md` | markdown | formats `braindumps.ts` |
| `.kh/raw/<epoch>-<slug>.md` | KB inbox (for `/kb-ingest`); only path allowed for CAPTURE | `P:knowledge.ts` |
| `.kh/business/**` (`business.yaml`, timers, todos, logs) | YAML/MD | formats `business/` |
| todo/action-log/event/prompt/command files | `addTodoEntry`, `addActionLogEntry`, `addEventEntry`, ... | formats `entries.ts` |
| local: `recents.json`, `mode-recents.json`, `translations.json`, `bookmarks.json`, `commands.json`, `prompts.json`, `palette-settings.json`, `ideas.json`, `claude-usage.json`, `dumps/*.txt`, `braindumps/<o>/<n>/` | JSON/text under `$XDG_{CONFIG,CACHE,STATE,DATA}_HOME/kaihuman/` | `R:config.rs` |
Writes are path-allowlisted in Rust (`is_note_path`, `is_knowledge_path`, `is_idea_path`, `is_entry_path`, `is_capture_write_path`).
No `.kh` binary format: `.kh` is a directory in the repo.

## 8. Split proposal (magic core vs kaihuman plugin)
**magic core (generic launcher):** daemon + toggle socket protocol; layer-shell overlay window + fallback; input/list/mode/prefix engine (`>x`, `?` help, shadow styling, keys, recents per mode, children via Tab/Right, prompt steps incl. masked, choices); search engines + `{query}` link tools from a user config file; modes: convert (`k`), symbols (`s`), files (`o`), wifi (`w`), translate (`t`, DeepL key chain), Claude usage/code (`u`,`c`) as optional modules, command runner (`x` runner side: copy/ghostty/background+notify); clipboard (wl-copy), xdg-open, notify-send, keyring; plain braindump/scratch window with local autosave; recents/state under magic's XDG dirs; CLI `login --paste`-style secret store.
**kaihuman plugin:** GitHub repo-as-datastore client (`github.rs`, tree/contents/ETag/search), current-repo settings + Chrome native host, console login handshake + deep links, bookmarks (`.kh/browser...`), prompts/commands/entries/files/ideas/capture/business modes, braindump GitHub sync + promote-to-idea, `.kh/command-palette.settings.json` as an extra settings source, `>r/g/gw` GitHub modes (could be core-optional "github" plugin).
Seam: a plugin = set of modes + request handlers (today `PaletteProtocol` request/response over one channel); keep that typed request enum as the plugin API.

## 9. A Rust/Blitz port must replicate
1. Socket protocol (`toggle|show|hide|quit|daemon|braindump`, `cmd ts\n`), tiny client, auto-start daemon, show latency from sent_at.
2. wlr-layer-shell overlay (namespace, exclusive keyboard, full-output anchor, zone -1, centered panel, click-outside close); normal-window fallback; second normal window titled `kaihuman-braindump`.
3. Prefix grammar incl. the "longer-prefix needs space" rule, `?` help, Esc/Backspace/Tab/Right/Enter semantics, mode recents (10), global recents, per-item children, multi-step prompts with masked input, async load + background refresh with tone/age badges, submit-on-Enter modes (`t`,`q`,`o`), history on empty query (`t`).
4. Ranking: bookmark search, mode filtering (`filterModeItems`), eee counts ranking for repos, ideas by activity, wifi by connected then signal.
5. Link building: `buildLinkUrl` (`{query}` in URL and params, `empty` fallback, form-style encoding `+`), default engines/assistants/tools lists, assistants also copy the question.
6. Exact external behaviours: nmcli terse parsing + connect flow; fd/find + rg/grep command lines, limits (25/25, 10 s/30 s), exclusions; ghostty script with `$1` and `[exit N]` pause; bash background + notification text (`✓`/`✗ ... — exit N: last stderr line`); wl-copy that outlives the overlay; notify-send best effort.
7. Persistence: XDG paths above, atomic JSON writes, per-repo braindump dirs + `<id>.json` sync snapshots, reconciliation table, 400 ms/30 s/120 s/60 s timers, keep-both conflicts.
8. GitHub contract (endpoints in 6), ETag caching, 1 h bookmark / 5 min prompts, commands, settings TTL, blob-sha idea cache, write allowlists, create-only for capture/idea seeds.
9. Auth: loopback POST callback with state, `/auth/cli` URL, keyring entries, env overrides (`KAIHUMAN_GITHUB_TOKEN`, `KAIHUMAN_GITHUB_API`, `DEEPL_AUTH_KEY`, `EEE_*`, `OMARCHY_CLAUDE_USAGE_CONF`), Claude OAuth refresh + credentials write-back (0600).
10. Chrome native-messaging host (length-prefixed JSON, `SYNC_REPO` newest wins, manifest install per browser).
11. Not needed: webview/JS bridge, Tauri dialog (use a native save prompt), `GDK_BACKEND` workaround. Blitz must supply: text input with IME, masked input, scrolling list, textarea with find highlight, clipboard fallback, focus on show.
12. Unverified in kaihuman too: GNOME/X11 fallback, Flatpak browsers, macOS/Windows (Linux-only, Wayland-first).
