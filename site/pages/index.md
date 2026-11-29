+++
title = "Terminal magic"
+++

# magic

One tiny Rust binary for the terminal chores you repeat all day: load env files, jump into repos, run the right command per directory, and share a terminal or a desktop window in the browser.

<a id="install"></a>

## Install

```bash
curl -fsSL https://magic.urbanisierung.workers.dev/install.sh | sh
```

Linux and macOS, x86_64 and aarch64. Installs `magic` to `~/.local/bin`, symlinks `ee`, `eee`, `rr` and `bt`, and adds one line to your shell rc file. Flags: `--no-shell`, `--bin-dir DIR`, `--uninstall`. Pin a version with `MAGIC_VERSION=v0.1.0`.

<a id="tools"></a>

## Tools

| Subcommand | Alias | What it does |
|---|---|---|
| `magic env` | `ee` | fuzzy-pick and load env files |
| `magic repo` | `eee` | jump into cloned repos |
| `magic run` | `rr` | run the right command per directory |
| `magic term` | `bt` | share your terminal in the browser |
| `magic share` | - | share any desktop window in the browser |
| `magic init <shell>` | - | print shell functions and aliases |

The aliases are symlinks to the same binary: `magic` dispatches on `argv[0]`.

### env (ee): env file picker

Fuzzy-pick a file from `~/.config/envvars/` and load it into your shell. Stop hand-sourcing env files.

![ee demo](/ee.png)

| Key | Action |
|---|---|
| Type | Filter list |
| Up / Down | Move selection |
| Right | Preview file contents |
| Enter | Source selected file |
| Ctrl-E | Open selected file in `$EDITOR` |
| Ctrl-R | Usage report (most-sourced files) |
| Esc | Quit without output |

Plain `.env`-style files; most-recently-used order and usage counts are tracked automatically.

### repo (eee): repo picker

Fuzzy-pick a repo from `~/github.com/<org>/<repo>` and `cd` straight into it. No registration step: clone and it shows up.

![eee demo](/eee.png)

| Key | Action |
|---|---|
| Type | Filter list |
| Enter | `cd` into selected repo |
| Ctrl-R | Usage report |
| Ctrl-E | Toggle sort: recency (last 3 days) vs alphabetical |
| Esc | Quit without output |

### run (rr): per-directory commands

Configure a command once in a project, then run it from that directory by typing `rr`.

![rr demo](/rr.png)

```bash
rr                       # run the default command for this directory
rr build                 # run a named command
rr test --watch          # named command with extra args
rr set pnpm dev          # set the default command
rr set build -- cargo build --release
rr rm [name]             # remove default or named
rr list [--all]          # list commands
rr edit                  # open config in $EDITOR
```

Commands run through `$SHELL -c`, propagate the exit code, and lookups walk up to the nearest ancestor with commands, so a monorepo root config covers every subdirectory.

### term (bt): share a terminal

Share your terminal in the browser via `ttyd` and `tmux`. Run `bt`, open the URL it prints, done. Requires `ttyd` and `tmux` on your PATH.

### share: share a desktop window

`magic share` shares any desktop window in the browser, the same way `term` shares a terminal. It is read-only by default; `magic share --control` (alias `--present`) lets the browser use the window with mouse and keyboard (Wayland via the RemoteDesktop portal, X11 via `xdotool`). Anyone with the URL gets control, so keep the default `127.0.0.1` bind.

<a id="shell"></a>

## Shell integration

`env` and `repo` need your current shell to `source` a file or `cd`. A child process cannot do that to its parent, so they print the command to stdout and a tiny wrapper evals it. One line sets it all up:

```bash
# bash / zsh
eval "$(magic init bash)"    # or: magic init zsh

# fish (~/.config/fish/config.fish)
magic init fish | source
```

The installer adds this for you unless you pass `--no-shell`. `rr` and `bt` need no wrapper.

<a id="migrate"></a>

## Migrating from ee and bt

1. Run the installer. It creates `ee`, `eee`, `rr` and `bt` in `~/.local/bin`, pointing at `magic`.
2. Remove the old `ee()` / `eee()` functions from your rc file; `magic init` defines them now.
3. Your data stays put: `~/.config/envvars/`, `~/.config/eee/` and `~/.config/rr/` are read as before.
4. Delete the old binaries once the new aliases work.

## Storage

| Tool | Data | Location |
|---|---|---|
| env | env files, MRU history, usage counts | `~/.config/envvars/` |
| repo | history, usage counts; repos picked from | `~/.config/eee/`, `~/github.com/<org>/<repo>` |
| run | commands, usage counts | `~/.config/rr/` |

Nothing is written outside these directories.

[GitHub](https://github.com/boringdevtools/magic) · [Releases](https://github.com/boringdevtools/magic/releases/latest) · MIT
