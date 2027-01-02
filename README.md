<p align="center"><img src="site/public/logo.svg" width="72" height="72" alt="magic logo"></p>
<h1 align="center">magic</h1>
<p align="center"><b>Your everyday chores. One small binary.</b></p>
<p align="center"><a href="https://magic.boringdevtools.com">Website</a> · <a href="https://magic.boringdevtools.com/docs/">Docs</a> · <a href="https://github.com/boringdevtools/magic/releases/latest">Releases</a></p>

```sh
curl -fsSL https://magic.boringdevtools.com/install.sh | sh
magic doctor    # check setup and optional dependencies
magic update    # replace the binary with the latest release
```

Installs `magic` to `~/.local/bin`, symlinks the short aliases and adds `eval "$(magic init <shell>)"`
to your rc file. Flags: `--no-shell`, `--bin-dir DIR`, `--uninstall`; pin with `MAGIC_VERSION=v0.1.0`.

## Tools

| Alias  | Command            | What it does                                                                                         |
| ------ | ------------------ | ---------------------------------------------------------------------------------------------------- |
| `ee`   | `magic env`        | [Encrypted env files: pick one, load it into this shell](https://magic.boringdevtools.com/docs/#ee)  |
| `eee`  | `magic repo`       | [Pick any cloned repo and cd straight into it](https://magic.boringdevtools.com/docs/#eee)           |
| `rr`   | `magic run`        | [Set a command once per directory; type rr](https://magic.boringdevtools.com/docs/#rr)               |
| `bt`   | `magic term`       | [Open this terminal in a browser tab](https://magic.boringdevtools.com/docs/#bt)                     |
| `vv`   | `magic vv`         | [A tiny terminal IDE: vim keys, search, git](https://magic.boringdevtools.com/docs/#vv)              |
| –      | `magic edit`       | [A text editor in a window: notes and code](https://magic.boringdevtools.com/docs/#edit)             |
| `cg`   | `magic changes`    | [Git changes: diff, discard, commit, push, sync](https://magic.boringdevtools.com/docs/#cg)          |
| `tch`  | `magic teach`      | [Tool pages for agents: auth, tasks, gotchas](https://magic.boringdevtools.com/docs/#teach)          |
|        | `magic search`     | [Ask several engines and Claude; keep every search](https://magic.boringdevtools.com/docs/#search)   |
| `slk`  | `magic slack`      | [Read, watch and answer Slack from scripts and agents](https://magic.boringdevtools.com/docs/#slack) |
| `pal`  | `magic palette`    | [Launcher: apps, windows, clipboard, calculator](https://magic.boringdevtools.com/docs/#palette)     |
|        | `magic app`        | [Web apps as native apps, from one list](https://magic.boringdevtools.com/docs/#app)                 |
| `mon`  | `magic monitors`   | [Arrange monitors; remembers every set you plug in](https://magic.boringdevtools.com/docs/#mon)      |
| `au`   | `magic audio`      | [Pick speakers and microphone; remembers your choice](https://magic.boringdevtools.com/docs/#au)     |
|        | `magic share`      | [Stream a window or screen; add --control to drive it](https://magic.boringdevtools.com/docs/#share) |
| `pp`   | `magic power`      | [Switch the power profile](https://magic.boringdevtools.com/docs/#pp)                                |
| `ap`   | `magic apps`       | [Live CPU, memory and disk, one row per app](https://magic.boringdevtools.com/docs/#ap)              |
| `shot` | `magic shot`       | [Screenshot, draw arrows, copy or save](https://magic.boringdevtools.com/docs/#shot)                 |
| –      | `magic record`     | [Record the screen as a video or a GIF](https://magic.boringdevtools.com/docs/#record)               |
| `tx`   | `magic transcribe` | [Dictate into any window with local whisper.cpp](https://magic.boringdevtools.com/docs/#transcribe)  |
| `vo`   | `magic voice`      | [Narrate a script in your own voice, fully local](https://magic.boringdevtools.com/docs/#voice)      |
| –      | `magic media`      | [Resize, shrink, trim, convert pictures and videos](https://magic.boringdevtools.com/docs/#media)    |
| –      | `magic config`     | [Your settings in a private repo, on every computer](https://magic.boringdevtools.com/docs/#config)  |
| –      | `magic settings`   | [Every setting of cospace and magic on one page](https://magic.boringdevtools.com/docs/#settings)    |
| –      | `magic mcp`        | [Let your AI agent change settings and the desktop](https://magic.boringdevtools.com/docs/#mcp)      |
| `dr`   | `magic drive`      | [Encrypted two-way folder sync over rclone](https://magic.boringdevtools.com/docs/#drive)            |
| `sy`   | `magic sync`       | [Mirror a folder on every change](https://magic.boringdevtools.com/docs/#sync)                       |
| `bk`   | `magic backup`     | [Encrypted backup of dotfiles, keys and history](https://magic.boringdevtools.com/docs/#backup)      |
|        | `magic drop`       | [Send files from an iPhone over your own network](https://magic.boringdevtools.com/docs/#drop)       |
|        | `magic tunnel`     | [Give a local port a public https address](https://magic.boringdevtools.com/docs/#tunnel)            |

## More

Desktop command palette (companion binary `magic-palette`, installed with `magic` by the install script and `magic update`;
Wayland layer shell or a plain window; plugins from marketplaces, kaihuman bundled; from source:
`cargo install --locked --git https://github.com/boringdevtools/magic magic-palette`),
add the kaihuman plugin with one command, `magic palette plugin add kaihuman-hq/kaihuman` (any `owner/repo` marketplace works the same),
and bind `magic palette toggle` in your compositor (Hyprland: `bind = SUPER, SPACE, exec, magic palette toggle`).
See [Docs › palette](https://magic.boringdevtools.com/docs/#palette).
Claude usage in the palette (`>u`): `magic palette usage setup` finds your Claude sign-in and writes the config.
Writing a plugin: [docs/plugins](docs/plugins/README.md).
Built-in editor: `magic palette edit <file> [--wait]` opens a file in a palette window (autosave);
`EDITOR="magic palette edit --wait"` works for tools that run `$EDITOR`.
Try it offline with sample data (no network, keyring, GitHub or real files; everything is gone on
exit): `cargo run -p magic-palette -- --mock` from a clone, or `magic palette demo`. Add
`--theme <name>` or `--script <file>` (keys, waits, `shot out.png`) for screenshots.
Themes: `theme = "<name>"` or `"auto"` in `palette.toml` (default `kaihuman`, `cospace` for the theme of the cospace desktop, plus the cascivo themes: `magic palette theme list`,
`magic palette theme set <name>`), `[theme.overrides]` for colors, radius, font, density, opacity, `look` (`flat`/`card`).
Text editor in a window: `magic edit [file]` (save, find and replace, line numbers and colours for code; `Ctrl+K` lists the
commands). `magic edit --default` opens text files from other programs in it ([Docs › edit](https://magic.boringdevtools.com/docs/#edit)).
Terminal editor `vv [path]` (a tiny IDE: vim keys, tree, fuzzy find, project search and replace, go to definition,
tasks, git; long lines wrap, `Space w` toggles; Shift+arrows or a mouse drag select, `Ctrl-c` copies) and git changes TUI `cg` are part of `magic`; `F1` in `vv` lists the keys.

![vv](docs/screenshots/vv/editor.png)

Companion CLI `kh` (agent-first access to a kaihuman repo: todos, ideas, files, knowledge, business invoices):
`cargo install --locked --git https://github.com/boringdevtools/magic kh`, then `kh help --agent`.
All settings of cospace and magic on one page, with search: `magic settings`. A change keeps the comments in your files, and
a value that would not work is not saved ([Docs › settings](https://magic.boringdevtools.com/docs/#settings)).
Search the web: `magic search "your question"` asks several engines at once, Claude answers with a checked quote per source,
and each search stays as a small file in a private repository. `magic search open` shows it as a page with Claude beside it
([Docs › search](https://magic.boringdevtools.com/docs/#search)).
Your AI agent can do the same and work the desktop too: `magic mcp setup` gives Claude Code the tools
([Docs › mcp](https://magic.boringdevtools.com/docs/#mcp)).
Your cospace and magic settings on every computer: `magic config init` keeps them in a private GitHub repository and in step
([Docs › config](https://magic.boringdevtools.com/docs/#config)).
Files from an iPhone: `magic drop` receives what a Share Sheet Shortcut sends over HTTPS on your network ([Docs › drop](https://magic.boringdevtools.com/docs/#drop)).

A public address for a local port, like ngrok but encrypted up to your computer, over a small relay in your own Fly.io account that cannot read it: `magic tunnel 3000` ([Docs › tunnel](https://magic.boringdevtools.com/docs/#tunnel)).
Monitors and sound: `mon` arranges monitors (`mon align` stops the pointer from jumping between them) and `au` picks speakers and microphone; both remember your choice, and
`mon install` / `au install` apply it on hotplug ([Docs › mon](https://magic.boringdevtools.com/docs/#mon)).
Pictures and videos: `magic media` chooses from lists, `magic media small demo.mp4 10mb` fits an upload limit; the original is never
changed and the ffmpeg or ImageMagick command is shown ([Docs › media](https://magic.boringdevtools.com/docs/#media)).
Web apps as native apps: list them in `~/.config/magic/apps.toml`, `magic app sync` lets Chrome install them, and
`magic app open <name>` goes to the open window or starts the app ([Docs › app](https://magic.boringdevtools.com/docs/#app)).
Narrations in your own voice: `magic voice say -f script.md -o talk.wav`, English and German, fully local ([Docs › voice](https://magic.boringdevtools.com/docs/#voice)).
Record about 30 s in a quiet room without clipping, best one sample per language: `magic voice setup`, then `magic voice add me --lang en`.
Site source in `site/` (built with `cascivo-web`; `node site/og/render.mjs` redraws `og.png`).

## Palette screenshots

Mock data (`--mock`), headless sway at scale 2; regenerate with `bash scripts/palette-screenshots.sh`.

|                                                                           |                                                                           |
| ------------------------------------------------------------------------- | ------------------------------------------------------------------------- |
| ![Root list](docs/screenshots/root.png) Root list                         | ![Ideas](docs/screenshots/ideas.png) Ideas (`>id`)                        |
| ![Prompts](docs/screenshots/prompts.png) Prompts (`>p`)                   | ![Bookmarks](docs/screenshots/bookmarks.png) Bookmarks (`>b`)             |
| ![Repo files](docs/screenshots/files.png) Repo files (`>f`)               | ![Add a todo](docs/screenshots/todos.png) Add a todo                      |
| ![Business capture](docs/screenshots/business.png) Business capture       | ![Claude usage](docs/screenshots/preview.png) Claude usage (`>u`)         |
| ![Loading](docs/screenshots/loading.png) Loading state                    | ![Built-in editor](docs/screenshots/editor.png) Built-in editor, markdown |
| ![Theme list](docs/screenshots/theme-list.png) `magic palette theme list` | ![light](docs/screenshots/theme-light.png) Theme `light`                  |
| ![midnight](docs/screenshots/theme-midnight.png) Theme `midnight`         | ![warm](docs/screenshots/theme-warm.png) Theme `warm`                     |
| ![pastel](docs/screenshots/theme-pastel.png) Theme `pastel`               | ![cyberpunk](docs/screenshots/theme-cyberpunk.png) Theme `cyberpunk`      |
| ![Empty](docs/screenshots/empty.png) Empty state                          | ![Prompt](docs/screenshots/prompt.png) Prompt step                        |
| ![Compact](docs/screenshots/density-compact.png) `density = "compact"`    | ![Font 20](docs/screenshots/font-20.png) `font_size = 20`                 |
| ![Split preview](docs/screenshots/split.png) Split preview (`>o`)         | ![Actions](docs/screenshots/actions.png) Actions panel (`Ctrl K`)         |
| ![Apps](docs/screenshots/apps.png) Applications (main search)             | ![Clipboard](docs/screenshots/clipboard.png) Clipboard history (`>v`)     |
| ![Calc](docs/screenshots/calc.png) Calculator (`>k`)                      | ![Emoji](docs/screenshots/emoji.png) Emoji and symbols (`>s`)             |
| ![Windows](docs/screenshots/windows.png) Windows (`>h`)                   | ![dark](docs/screenshots/theme-dark.png) Theme `dark` (card look)         |
| ![GitHub PRs](docs/screenshots/github.png) Pull requests (`>pr`)          |                                                                           |

## Repo template notes

Generated from hull 0.25.0.

## Measure CI time

Budget for job `ci`: 45 s on a typical PR, 15 s docs-only. Measure the last 20 runs:

```bash
gh run list -w ci.yml -L 20 --json databaseId
gh run view <id> --json jobs   # completedAt - startedAt of job "ci"
```

Ignore cancelled and skipped runs. The job summary of each run also shows its duration.

## PR previews

`preview.yml` builds apps on every PR with no secrets; `preview-deploy.yml` (environment `preview`)
uploads the result as version `pr-<n>` of `<app>-preview`. Store `CLOUDFLARE_API_TOKEN` and
`CLOUDFLARE_ACCOUNT_ID` only as secrets of the `preview` environment (and of the prod deploy
environment), with Deployment branches set to Selected, `main`; never as repository secrets, which
every PR workflow could read.

## Update bot

`splice.yml` runs the weekly `splice update` in every CI mode. Create the environment `splice-bot`
first (Deployment branches = Selected, `main`) and keep its credentials only there, never as
repository secrets. It also refreshes `pnpm-lock.yaml`; after resolving a conflict PR run
`pnpm install --lockfile-only` and push.

A PR opened with `github.token` gets no CI and cannot change workflows. Pick a token, in order:

1. GitHub App with Contents, Pull requests and Workflows write: variable `SPLICE_APP_CLIENT_ID`,
   secret `SPLICE_APP_KEY` (in `splice-bot`).
2. PAT (same permissions): environment secret `SPLICE_BOT_TOKEN`.
3. Session mode: repository variable `SPLICE_BOT=off` skips the job; an agent runs
   `splice update --all` on a branch and opens the PR (workflow files need the workflow scope).
