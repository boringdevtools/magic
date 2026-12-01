+++
title = "Docs"
description = "magic reference: keys, commands, flags, shell integration and where each tool keeps its data."
+++

# Docs

Everything the landing page skips: keys, flags, shell setup and storage. Every tool is the same `magic` binary; the aliases are symlinks and `magic` dispatches on `argv[0]`.

```cv
structured-list Alias,Subcommand,What it does | ee,magic env,pick and load env files | eee,magic repo,jump into cloned repos | rr,magic run,run the right command per directory | bt,magic term,share this terminal in the browser | –,magic share,share any desktop window in the browser | pp,magic power,switch power profile | ap,magic apps,live CPU and memory per app | –,magic update,replace magic with the latest release | –,magic doctor,check setup and optional dependencies | –,magic init <shell>,print shell functions
```

<a id="install"></a>

## Install, update, check

```bash
curl -fsSL https://magic.boringdevtools.com/install.sh | sh
magic doctor     # check PATH, shell hook and optional tools
magic update     # replace the binary with the latest release
```

Linux and macOS, x86_64 and aarch64. The installer puts `magic` in `~/.local/bin`, links the aliases and adds one line to your shell rc file. Flags: `--no-shell`, `--bin-dir DIR`, `--uninstall`. Pin a version with `MAGIC_VERSION=v0.1.0`.

<a id="shell"></a>

## Shell integration

`ee` and `eee` change your current shell (they `source` a file or `cd`). A child process cannot do that to its parent, so they print the command on stdout and a small wrapper evals it. The installer adds this line for you unless you pass `--no-shell`:

```bash
# bash / zsh
eval "$(magic init bash)"    # or: magic init zsh

# fish (~/.config/fish/config.fish)
magic init fish | source
```

The other tools need no wrapper.

<a id="ee"></a>

## ee: env file picker

Pick a file from `~/.config/envvars/` and load it into this shell. Files are plain `.env` style. Most recently used comes first; usage counts are kept for the report.

```cv
structured-list Key,Action | Type,filter the list | Up / Down,move the selection | Right,preview the file | Enter,source the selected file | Ctrl-E,open the file in $EDITOR | Ctrl-R,usage report (most-sourced files) | Esc,quit without output
```

<a id="eee"></a>

## eee: repo jumper

Pick a repo from `~/github.com/<org>/<repo>` and `cd` into it. There is no registration step: clone a repo and it shows up.

```cv
structured-list Key,Action | Type,filter the list | Enter,cd into the selected repo | Ctrl-E,toggle sort: recent (last 3 days) or A–Z | Ctrl-R,usage report | Esc,quit without output
```

<a id="rr"></a>

## rr: per-directory commands

```bash
rr                       # run the default command for this directory
rr build                 # run a named command
rr test --watch          # named command with extra args
rr set pnpm dev          # set the default command
rr set build -- cargo build --release
rr rm [name]             # remove the default or a named command
rr list [--all]          # list commands
rr edit                  # open the config in $EDITOR
```

Commands run through `$SHELL -c` and pass the exit code on. Lookups walk up to the nearest parent directory with commands, so a config at a monorepo root covers every subdirectory.

<a id="bt"></a>

## bt: share a terminal

Shares your terminal in the browser through `ttyd` and `tmux`. Run `bt`, open the URL it prints. Needs `ttyd` and `tmux` on your PATH; `magic doctor` tells you if one is missing.

<a id="share"></a>

## share: share a window

`magic share` streams a desktop window to the browser as MJPEG over plain HTTP. It binds `127.0.0.1` and adds a random key to the URL on every run.

- On a terminal, `magic share` opens a picker: Windows (title · class), Monitors (name · size), All screens, System picker (portal). `--pick` forces it.
- Picker keys: Up/Down or `j`/`k` move, type or `/` filters, `c` toggles read-only and control, Enter shares, `q`/Esc quits.
- Read-only by default.
- `--control` (alias `--present`) lets the viewer use mouse and keyboard: Wayland through the RemoteDesktop portal, X11 through `xdotool`. Anyone with the URL gets control, so keep the default bind.
- Window and monitor listing on Wayland needs Hyprland or sway; other compositors use the portal's own picker.

structured-list Flag,What it does | --window <query>,share one window by title or class via grim (Hyprland or sway); "" = the active window | --output <name>,share one monitor | --windows,list windows and monitors | --backend <name>,force a backend: grim, portal or ffmpeg | --control,let the viewer click and type | --pick,force the picker | --debug,verbose capture output

Run `magic share --help` for every flag.

<a id="pp"></a>

## pp: power profiles

`pp` switches between power profiles (power-saver, balanced, performance) from the prompt. New in this release; run `pp --help` for the options.

<a id="ap"></a>

## ap: apps

`ap` is a live resource view like btop, with one row per app instead of one per process. New in this release; run `ap --help` for the keys.

<a id="storage"></a>

## Storage

```cv
structured-list Tool,Data,Location | ee,env files + recent list + usage counts,~/.config/envvars/ | eee,history + usage counts,~/.config/eee/ | eee,repos it lists,~/github.com/<org>/<repo> | rr,commands + usage counts,~/.config/rr/
```

Nothing is written outside these directories.

<a id="migrate"></a>

## Moving from the old ee and bt

1. Run the installer. It links `ee`, `eee`, `rr` and `bt` in `~/.local/bin` to `magic`.
2. Remove the old `ee()` and `eee()` functions from your rc file; `magic init` defines them now.
3. Your data stays where it is: `~/.config/envvars/`, `~/.config/eee/` and `~/.config/rr/` are read as before.
4. Delete the old binaries once the new aliases work.
