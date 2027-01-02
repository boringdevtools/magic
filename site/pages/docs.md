+++
title = "Docs"
description = "magic reference: keys, commands, flags, shell integration and where each tool keeps its data."
+++

# Docs

Everything the landing page skips: keys, flags, shell setup and storage. Every tool is the same `magic` binary; the aliases are symlinks and `magic` dispatches on `argv[0]`.

```cv
structured-list Alias,Subcommand,What it does | ee,magic env,pick and load env files | eee,magic repo,jump into cloned repos | rr,magic run,run the right command per directory | bt,magic term,share this terminal in the browser | –,magic share,share any desktop window in the browser | pp,magic power,switch power profile | ap,magic apps,live CPU and memory per app | tch,magic teach,tool pages for agents (auth; tasks; gotchas) | pal,magic palette,desktop command palette (companion binary magic-palette) | cg,magic changes,git changes TUI (diff; discard; commit; push; sync) | vv,magic vv,terminal editor (files; search; highlighting; git) | –,magic edit,text editor in a window (notes; code; replace) | vo,magic voice,narrations in your own voice | mon,magic monitors,arrange monitors; remembers each set you plug in | au,magic audio,choose speakers and microphone; follows your choice on hotplug | –,magic app,web apps as native apps: installed from one list and focused if open | –,magic media,everyday jobs for pictures and videos (resize; shrink; trim; GIF) | –,magic settings,every setting of cospace and magic on one page | –,magic mcp,your AI agent changes settings and works the desktop (MCP server) | –,magic config,your cospace and magic settings in a private repository | dr,magic drive,encrypted two-way folder sync | –,magic drop,receive files from an iPhone | –,magic tunnel,give a local port a public https address | bk,magic backup,encrypted backup of dotfiles; keys and shell history | sy,magic sync,one-way continuous sync of a folder | shot,magic shot,screenshot; annotate; copy or save | –,magic record,record the screen as a video or a GIF | tx,magic transcribe,local dictation with whisper.cpp | slk,magic slack,Slack as your own user for scripts and agents | –,magic search,ask several search engines and Claude; keep the answers | –,magic update,replace magic with the latest release | –,magic doctor,check setup and optional dependencies | –,magic init <shell>,print shell functions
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

## ee: encrypted env files

`ee` keeps env files encrypted at rest and loads one into this shell. Every file in the store ends up encrypted: files are stored as `<name>.age` (age, scrypt passphrase = one random master key), plain files left from older versions are listed with a `plain` tag and migrated on request (`ee migrate`; the picker asks "encrypt now?"). Most recently used comes first; usage counts are kept for the report.

First run: `ee key init` (`ee new` without a key stops and tells you to run it). It generates the master key, asks a recovery passphrase twice (at least 10 characters), writes the passphrase slot `key.age` and, when reachable, stores the key in the OS keyring (`--no-keyring` skips that).

```cv
structured-list Command,Action | ee,pick a file and load it | ee <name>; ee use <name>,load a file without the picker (use for names equal to a subcommand) | ee new <name> [--from <file or ->],create in $EDITOR or import a file or stdin (- is stdin) | ee edit [<name>],edit in $EDITOR (temp copy in a private runtime dir) | ee rm <name>; ee mv <old> <new>,delete or rename | ee ls,list names on stderr; plain files are tagged and make it exit 1 | magic env decrypt <name>,plaintext on stdout (refused on a tty) | magic env exec <name>... -- <cmd>,run a command with the files loaded | ee key init or status or export or import or passwd or rotate,key management (--passphrase-stdin reads the passphrase from stdin instead of the tty) | ee key keyring on or off,add or remove the OS keyring slot | ee lock,drop the cached key | ee migrate [--dry-run] [--keep-plain],encrypt plain files | ee op setup [--vault <v>] [--account <a>] [--no-key],connect a 1Password vault (see 1Password below) | ee op status; ee op off,show sync state; stop auto-sync | ee sync [--dry-run],sync encrypted files with 1Password | ee key store --op,save the key in 1Password | ee help,usage on stderr
```

```cv
structured-list Key,Action | Type,filter the list | Up / Down,move the selection | Right,masked preview (unlocks on first use) | v,reveal values in the preview | Enter,load the selected file | Ctrl-N,new file | Ctrl-E,edit | Ctrl-D,delete (asks to confirm) | Ctrl-R,usage report | Esc,quit without output
```

Backup and recovery:

- Keep the `key.age` file (in `~/.local/share/magic/ee/`) and its passphrase, or run `ee key export` (shows the text key `EEK1...` on /dev/tty; `--out <file>` writes it with mode 0600). `ee key import --from <file>` rebuilds the slots. `ee key passwd` changes the passphrase.
- Recovery by hand: files use scrypt work factor 10, the key slot 18. Decrypting a stored file with age and the key text (`EEK1...`) as passphrase prints the content with a first line `#ee1 <name>`; drop that line. Decrypting the slot with the recovery passphrase prints the key list. Unverified with age 1.1.1 (it reads a passphrase only from a tty).
- Losing every slot without an export loses the data.
- `ee key rotate` re-encrypts every file with a new key; it is restartable. It is refused when `key_cmd` is set in `config.json` (remove it, rotate, point it at the new key from `ee key export`), when the key slot is missing (run `ee key init`), and when the key comes only from the environment (replace the key file by hand).
- `ee migrate`: encrypts plain files and removes the originals (`--keep-plain` keeps them; `--dry-run` only lists). Old plaintext may survive in backups, snapshots or sync: rotate the values.

### 1Password

Optional: keep every ee file in a dedicated 1Password vault. Nothing talks to 1Password until you run `ee op setup`.

- Setup: install the 1Password CLI `op` and sign in (`op signin`), then run `ee op setup`. It creates the vault `magic-ee` if missing (`--vault <name>` picks another, `--account <a>` an account), writes the `op` section of `config.json` (`vault`, `account`, `auto_sync: true`), stores the master key as a Document in the `Private` vault (`op.key_vault` changes it; `ee key store --op`; skip with `--no-key`) and runs a first `ee sync`.
- What is stored: one Document per file, titled `ee/<name>`. The content is the same age ciphertext as the file on disk; 1Password never sees plaintext, and the Documents are useless without the master key. Plain files are not uploaded (run `ee migrate`).
- Auto-sync: after `ee new`, `edit`, `rm`, `mv`, `migrate` and `key rotate`, the changed files are pushed (`rm` archives the Document). Loading a file never calls `op`. It never prompts: a failure (also a locked key) prints one warning, keeps the exit code 0 and marks the names pending in `.ee_sync.json`; the next `ee sync` retries them. `ee op off` turns auto-sync off; `ee sync` still works by hand.
- Retry: every auto-sync also retries all names still pending, so the next successful edit pushes the earlier failures too. While files are pending, `ee ls`, `ee op status` and store-changing commands print ``N file(s) not in 1Password yet; run `ee sync` `` (read from the local state; `op` is not called).
- `ee op status`: config, whether the vault is reachable, and counts of synced, pending and conflict files. When both sides changed, `ee sync` keeps the remote copy as `<name>-conflict-<time>`; merge and remove it.
- Recovery on a new machine: install magic and `op` and sign in. Get the key first: the `magic ee key <id>` Document in the `Private` vault holds the key list (`op document get <id> --vault Private --out-file <file>`, then `ee key import --from <file>` and delete the file). Then `ee op setup --no-key` pulls every file. Without the key the Documents cannot be decrypted.

Unlock order: kernel-keyring cache (Linux, when the key id is known, 8 h by default), then `MAGIC_EE_KEY_FILE` (must be chmod 600), `MAGIC_EE_KEY`, OS keyring, `key_cmd` from `config.json` (argv array, no shell), passphrase prompt on /dev/tty. `MAGIC_EE_NO_KEYRING=1` and `MAGIC_EE_NO_CACHE=1` switch the keyring and cache off; `MAGIC_EE_NO_TTY=1` makes ee behave as if there is no terminal; `MAGIC_EE_DISK_TMP=1` allows `$TMPDIR` for the edit temp dir when no runtime dir or /dev/shm exists. Exit codes: 0 ok, 1 error, 2 usage, 3 no key source worked, 4 file or key rejected (wrong key, damaged, wrong name).

CI and scripts:

- Set `MAGIC_EE_KEY_FILE` (or `MAGIC_EE_KEY`) to the text key; no init is needed.
- In scripts use `magic env exec prod -- ./deploy.sh`, or `eval "$(MAGIC_EE_WRAP=2 magic env prod)"`.
- After updating magic, open a new shell: the wrapper from `magic init` is version 2 (`MAGIC_INIT_V=2`); an old shell prints a hint instead of loading. `magic doctor` checks this.

Limits (not solved by design): malware running as you, rollback of a file to an older version, swap and hibernation, old plaintext blocks after migration, editors that copy the buffer elsewhere, terminal scrollback after `--reveal`.

Unverified: macOS Keychain, Secret Service on a real desktop (locked or absent), kernel keyring over SSH or in containers, zsh and fish wrappers outside CI, the picker keys on a real tty, mode checks (tests ran as root), the 1Password commands against a real account (tested with a stub; the `op` flags are assumptions).

<a id="eee"></a>

## eee: repo jumper

Pick a repo from `~/github.com/<org>/<repo>` and `cd` into it. There is no registration step: clone a repo and it shows up.

`eee -o` opens the pick in the file manager (`open`, `explorer` or `xdg-open`) and `eee -x` in a CLI explorer: `$MAGIC_EEE_EXPLORER`, else the first of yazi, lf, nnn, ranger, broot on `PATH`, started in the picked folder (also passed as its last argument). Neither changes your directory.

```cv
structured-list Key,Action | Type,filter the list | Enter,cd into the selected repo (or the action set by -o / -x) | Ctrl-O,open in the file manager | Ctrl-X,open in a CLI explorer | Ctrl-E,toggle sort: recent (last 3 days) or A–Z | Ctrl-R,usage report | Esc,quit without output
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
- Picker keys: Up/Down or `j`/`k` move, type or `/` filters, `Alt+C` toggles read-only and control (also while filtering; plain `c` works when not filtering), `Alt+M` switches the list: all → windows → monitors → all, Enter shares, `q`/Esc quits. The footer shows these keys.
- Read-only by default.
- `--control` (alias `--present`) lets the viewer use mouse and keyboard: Wayland through the RemoteDesktop portal, X11 through `xdotool`, Hyprland/sway window and monitor shares through the tools below. Anyone with the URL gets control, so keep the default bind.
- `--output <name>` shares one monitor (`grim -o`); `magic share --windows` lists the names.
- Window and monitor listing on Wayland needs Hyprland or sway; other compositors use the portal's own picker.

structured-list Flag,What it does | --window <query>,share one window by title or class via grim (Hyprland or sway); "" = the active window | --output <name>,share one monitor | --windows,list windows and monitors | --backend <name>,force a backend: grim, portal or ffmpeg | --control,let the viewer click and type | --pick,force the picker | --debug,verbose capture output

### Control on Hyprland and sway

Window and monitor shares (grim) inject input with helper tools:

- Keyboard: `wtype` (Hyprland and sway).
- Mouse on Hyprland: `ydotool` with a running `ydotoold` that your user can reach, or `wlrctl` (clicks on release only, no drag). sway moves the pointer itself.

`magic doctor` checks the same things as the picker and prints the fix. magic looks for the ydotoold socket at `$YDOTOOL_SOCKET`, `$XDG_RUNTIME_DIR/.ydotool_socket`, `/run/user/<uid>/.ydotool_socket` and `/tmp/.ydotool_socket`, and passes the one that works to `ydotool`.

Fedora setup:

1. Install: `sudo dnf install wtype ydotool` (or `sudo dnf install wtype wlrctl` for no daemon, no drag).
2. Fedora's `ydotool.service` runs as root and makes `/tmp/.ydotool_socket` readable by root only. Give the socket to your user: `sudo systemctl edit ydotool` and add

   ```ini
   [Service]
   ExecStart=
   ExecStart=/usr/bin/ydotoold --socket-path=/tmp/.ydotool_socket --socket-own=1000:1000
   ```

   (use your `id -u`:`id -g`), then `sudo systemctl enable --now ydotool` and `sudo systemctl restart ydotool`.

3. To use `ydotool` by hand too: `export YDOTOOL_SOCKET=/tmp/.ydotool_socket` (magic sets it for you).
4. Without a root service: add `KERNEL=="uinput", GROUP="input", MODE="0660", OPTIONS+="static_node=uinput"` to `/etc/udev/rules.d/80-uinput.rules`, run `sudo usermod -aG input $USER`, log out and in, then start `ydotoold &` in your session (for example `exec-once = ydotoold` in `hyprland.conf`). The socket goes to `$XDG_RUNTIME_DIR/.ydotool_socket`.
5. Check with `magic doctor`.

Run `magic share --help` for every flag.

### Screen sharing picker for Hyprland

`magic-palette share-pick` replaces the window picker that Hyprland's portal (xdg-desktop-portal-hyprland) shows when a browser asks to share the screen. It shows previews of windows and screens, filters by app, and can share a region (needs `slurp`). The portal runs one program without a subcommand, so save this script, make it executable with `chmod +x`, and name it in the config:

```bash
#!/bin/sh
# ~/.local/bin/magic-share-picker
exec magic-palette share-pick "$@"
```

```ini
# ~/.config/hypr/xdph.conf
screencopy {
    custom_picker_binary = /home/you/.local/bin/magic-share-picker
}
```

Then run `systemctl --user restart xdg-desktop-portal-hyprland`. `magic doctor` checks the picker and the rest of the portal setup.

<a id="pp"></a>

## pp: power profiles

`pp` switches between the power profiles power-saver, balanced and performance.

```cv
structured-list Command,Action | pp,picker | pp s; pp b; pp p,switch to power-saver; balanced or performance (full names work too) | pp next,next profile (for a key) | pp status,print the active profile | pp list,print the profiles this machine has
```

It uses the first of these that it finds: `powerprofilesctl`, the PowerProfiles D-Bus service (also served by tuned-ppd), `tuned-adm`, or `pmset` on macOS.

<a id="mon"></a>

## mon: monitors

`mon` opens a picker: monitor left, right or above the laptop, only one of them, or the same on all. Every arrangement is remembered for exactly the monitors that are connected, by make, model and serial number, so it also comes back on another port or dock.

```cv
structured-list Command,Action | mon,picker | mon status [--json],show the monitors | mon extend [left or right or above or below],all on; the side is where the others stand seen from the laptop | mon laptop; mon external,only the laptop screen or everything else | mon mirror,the same on all (Hyprland only) | mon use <monitor>...,exactly these from left to right | mon align,line the monitors up with the arrow keys while you try the pointer | mon align <top or center or bottom> [pixels],which edges are at one height; then move the monitor that far down (-40 is up) | mon on <monitor>; mon off <monitor>,turn one on or off (never the last one off) | mon scale <monitor> 1.5,set the scale; the neighbours move along | mon mode <monitor> [2560x1440@144],set the mode or list them; it goes back after 10 seconds without Enter | mon save; mon forget,remember what another tool arranged or forget it | mon auto,bring the remembered arrangement back | mon install; mon uninstall,do that whenever monitors come and go
```

A monitor is its connector (`DP-3`), `laptop` or a part of its name (`dell`). After `mon install` the arrangement returns on plugging, at login and after `hyprctl reload`, and the laptop screen comes back when the only other monitor is unplugged. Monitors you never arranged are left to your desktop.

**The pointer jumps up or down between two monitors?** They stand at another height on your desk than your desktop thinks. Run `mon align`, move the pointer across the edge, and press Up or Down until it goes straight over; Enter keeps it. If you know what you want: `mon align bottom` for screens whose lower edges are level, `mon align center` for the middles, `mon align bottom -40` for a monitor 40 pixels higher than that. The laptop is the one that the others are measured against; for monitors above each other the edges are `left`, `center` and `right`. The alignment belongs to exactly these monitors, and holds when you change the scale or the side. With `mon install` it survives plugging, login and `cospace restart`.

In cospace, `[[output]] position` in its config only says the side, and always puts the upper edges level. `mon` adjusts that afterwards, so keep the rule and use `mon align` for the height. After you change an `[[output]]` rule, run `mon auto` once.

Hyprland is driven with `hyprctl`; cospace, river and sway need `wlr-randr`. A cospace session beside Hyprland needs `magic monitors watch` in its `autostart`.

<a id="au"></a>

## au: speakers and microphone

`au` opens a picker for output, microphone, volume and mute. Picking a device also moves the sound that is playing.

```cv
structured-list Command,Action | au,picker | au status [--json],show the devices | au out <device>; au in <device>,use this one (a part of the name is enough) | au next,next output (for a key) | au vol 40 or +5 or -5 [--mic],volume | au mute [--mic],mute or unmute | au connect [name] [--music],Bluetooth headset: connect it and use it for sound and microphone; again to disconnect (for a key) | au call [on or off],Bluetooth headset: its microphone or good sound | au install; au uninstall,react whenever devices come and go
```

After `au install`: a device you picked is used again when you plug it in, and the next best one takes over when it goes. New USB and Bluetooth headphones are used at once. The speakers of a monitor and new microphones wait until you pick them. A choice made with another tool counts too. Needs `pactl` (Fedora: `pulseaudio-utils`), which works with PipeWire.

<a id="app"></a>

## app: web apps

Web apps (PWAs) as native apps in Google Chrome on Linux. The list is `~/.config/magic/apps.toml`:

```toml
[[app]]
name = "WhatsApp"
url = "https://web.whatsapp.com/"
profile = "Work" # Chrome profile, by its name or folder; leave it out for the usual one
```

```cv
structured-list Command,Action | magic app [--json],show the apps and which are installed | magic app sync [--print],let Chrome install the apps of the list and remove the others | magic app open <name>,go to the app's window or start the app (for a key)
```

`sync` writes `/etc/opt/chrome/policies/managed/magic-apps.json` with `sudo`, only if the list changed. Chrome then installs the apps by itself, in each of its profiles, and gives each a launcher entry and an icon. It checks an app for a new version whenever the app opens. Use the address that the site ends up on, such as `https://www.youtube.com/`, not one that redirects. While a list is in place, Chrome says that it is managed by your organization, and a listed app is removed by taking it off the list.

`open` works in Hyprland, sway and cospace. A name can be a part of the app's name. An app without a `profile` opens in `Default`, or in cospace in the Chrome profile of the cospace profile you are in. Before an app is installed, it opens as a plain Chrome window without tabs. YouTube, Gmail, Drive, Docs, Sheets and Slides always do, because Chrome opens its own copies of them as tabs; for the launcher entry, choose "Open in window" in `chrome://apps`.

<a id="ap"></a>

## ap: apps

`ap` is a live resource view like btop, with one row per app instead of one per process. It shows CPU, memory and disk use.

```cv
structured-list Key,Action | Up / Down,move | Enter,show the processes of the app | c / m / i,sort by CPU; memory or disk | /,filter by name | k,close the app (asks first) | q,quit
```

`ap --once` prints the table and exits; so does `ap` in a pipe. `--sort cpu`, `--sort mem` or `--sort io` sets the order.

<a id="settings"></a>

## settings: everything on one page

`magic settings` opens a page with every setting of cospace and magic: search for a name, a value or a shortcut, and change it there.

```bash
magic settings              # in cospace also Super+Ctrl+comma
magic settings blur         # looks for it right away
```

```cv
structured-list Option,Action | --no-open,print the address instead; it works once | --port N,a port of your choice on 127.0.0.1 | --stay,go on until Ctrl+C; else it ends five minutes after the page is closed
```

- The files stay what counts. A change is saved at once, only its line changes, and comments stay. Undo takes it back.
- Every change is tried first: what `cospace check` or the tool itself would not take is not saved, and the page says why.
- What you change in cospace goes to your own file (`desktop.toml`), which wins over the `cospace.toml` that comes with it. Entries of a list, such as one rule or one preset, change in the file that has the list. The page shows which file a value is in.
- A new shortcut says what the keys do now, before it replaces that.
- Values that look like a token or password are not shown, only replaced. The secrets of `ee` are not on this page.
- Only this computer can reach it, and only the window that it opened: other computers, other websites and other programs without its key get nothing.

The part about cospace needs a cospace with the command `cospace settings`; without it the page shows the settings of magic.

<a id="mcp"></a>

## mcp: your AI agent at the controls

`magic mcp` is an MCP server. With it your own AI agent finds and changes every setting of cospace and magic, arranges windows, and switches theme, monitors or sound.

```bash
magic mcp setup             # gives it to Claude Code, in each of your Claude profiles
```

Start Claude Code again and ask, for example, "make the gaps smaller and put the terminal on workspace 3". Any other MCP client starts `magic mcp` itself, over stdin and stdout.

```cv
structured-list Tool,What the agent does with it | settings,find a setting or shortcut and see value; type and default | change,set or add or remove one | undo,take a change back | desktop,see monitors; workspaces and windows | act,focus; move; arrange and close windows; open a preset | run,a command of magic or cospace from a fixed list
```

- A change goes the same way as on the page of `magic settings`: only its line changes, comments stay, and what is not valid is not saved. The agent reads why and can try again.
- `run` takes only commands from its list. The secrets of `ee`, Slack, dictation and turning the microphone on are not among them. `magic mcp call run` prints the list.
- Some things stay with you: answering the questions of other agents, what agents may do, showing windows in a call, ending the session, and starting any program directly.
- Values that look like a token or password are never shown to the agent. Titles of windows marked as private and commands of your shells are left out too.
- The agent does see the titles of your other windows, your meetings and your screenshots when it asks for them. Claude Code asks you before each tool; allow `change` for good only if you would let the agent run commands too, because a shortcut can start any program.

An agent without MCP uses the same tools from its shell: `magic mcp tools` prints them, `magic mcp call settings '{"find":"blur"}'` uses one. There `undo` does not work, since it belongs to one session; `change` prints the value from before.

`desktop` and `act` need cospace. An agent that runs in a cospace sandbox has a screen of its own and the tools of `cospace mcp`; it gets nothing from `magic mcp`.

<a id="config"></a>

## config: your settings on every computer

`magic config` keeps the settings of cospace and magic in a private Git repository of yours, and keeps every computer in step with it.

```bash
magic config init                               # creates the private repository my-config on GitHub
magic config init OWNER/my-config --use repo    # on the next computer
```

From then on it syncs by itself: a change here is sent after a few seconds, and changes of other computers are fetched at login, when the computer wakes up, when you unlock it, when the network comes back, and every ten minutes. cospace takes them over at once.

You can also change the repository itself, on GitHub or with an agent in a checkout of it. `magic config check` in the checkout says whether the files would work, with cospace's own check if cospace is installed there.

```cv
structured-list Command,Action | magic config sync,sync now | magic config status,what is in it and what is not in step or stays out | magic config add ~/.zshrc,keep more files or folders | magic config remove PATH,leave something out; it stays on every computer | magic config restore [PATH],write files as they were at the last sync | magic config allow PATH,take a file although it looks like it holds a secret | magic config check [DIR],try the files of a checkout of the repository; exit 1 and the lines if something is wrong | magic config install,start the service that syncs by itself (init does this) | magic config uninstall,stop it
```

- It takes `~/.config/cospace`, `~/.config/magic` and the favorites of `eee`. In the repository `config/` is `~/.config` and `home/` the rest of your home directory. The list of what you added is in `magic-config.toml` there.
- Secrets stay out: the `ee` store, the Slack token, SSH and GPG keys, and any file that looks like it holds a token or password. That check knows common tokens only, so keep secrets in `ee`.
- Files over 5 MiB stay out, since the history keeps every version of them. Pictures such as wallpapers may have up to 50 MiB.
- A `wallpaper` of cospace that lies somewhere else, such as `~/Pictures/office.jpg`, comes along by itself: the next sync copies it to `~/.config/cospace/wallpapers/PROFILE/1.jpg` and changes the path in your config, so it works on every computer. The original stays. `magic config status` lists other files that your settings name and that are not kept.
- It also takes what `mon` and `au` remember: monitor layouts and the order of sound devices.
- A change that cospace, magic or zsh would refuse is not taken: your settings stay, and a notification names the file and the line, as does `magic config status`. It is tried again by itself, so a repaired file, or one that only needed an update of cospace, arrives without a command.
- Some things need you: a new list of web apps wants `magic app sync`, and programs that start with the desktop, its environment and `hypridle.conf` change at the next login. A notification says so.
- A GitHub repository has to be private, or `init` stops. Of any other server it cannot tell.
- Two computers may change different lines of a file. If both changed the same lines, nothing is written and you choose: `magic config sync --use computer` or `--use repo`. The version that loses stays in the history.
- What a sync replaces is in the history of the repository, or was copied to `~/.local/state/magic/config/` first. If most files are suddenly gone from a computer, it stops instead of removing them everywhere.

It needs `git`, for GitHub also `gh` (signed in), and `inotify-tools` to notice changes at once and `glib2` (`gdbus`) to notice waking up and unlocking. Exit codes: 0 ok, 1 error, 2 usage, 4 changed on two computers, 5 a change in the repository has a mistake and was not taken.

<a id="drive"></a>

## drive: encrypted folder sync

`drive` keeps a local folder and a remote in two-way sync with `rclone bisync`. The remote only sees ciphertext (an rclone crypt remote built from the environment; the key is the ee file `drive-<name>`). Needs rclone 1.76.0 or newer; `magic doctor` checks it.

```cv
structured-list Command,Action | drive init <name> <local> <remote>,write the config entry, create the key, first sync (push, pull or merge) | drive once [<name>],one sync pass (no name = all drives) | drive status [--format jsonl or pretty],last run, status (ok, held, blocked, needs resync), conflicts | drive resync <name>,rebuild the bisync listings after a blocked state | drive key export or import,move the key to another machine | drive config,print the config path | drive run [<name>],watch the folder and sync on change and every interval | drive install or uninstall [<name>],systemd user unit magic-drive@<name> | drive trash <name> [--prune],list or remove old trash dirs (local, remote, mirrors) | drive check <name>,compare local and remote with rclone cryptcheck (exit 1 on differences)
```

Config `~/.config/magic/drive.toml`, written by `drive init`, never overwritten:

```toml
[[drive]]
name = "docs" # [a-z0-9_]+, also the ee file `drive-docs`
local = "~/Drive"
remote = "box:drive/docs" # plain rclone remote; magic wraps it in crypt
mirrors = ["b2:my-bucket/docs"] # or { remote = "dropbox:Drive", encrypt = false }: a plain mirror
encrypt = true # false = no crypt, one warning per run
interval = "15m"
mirror_interval = "1h"
max_delete = 25 # percent
trash_days = 30
name_encoding = "base32" # base64 only on case-sensitive remotes
exclude = ["*.partial", "*~", ".~lock.*#", ".DS_Store"]
args = [] # extra rclone flags
```

State lives in `~/.local/state/magic/drive/<name>.json`. Exit codes: 0 ok, 1 error, 2 usage, 3 key locked, 4 held or blocked.

A mirror can be plain (`encrypt = false` in its table, e.g. Dropbox); `encrypt = true` on a mirror of an unencrypted drive is a config error. iCloud (`iclouddrive`) is weak: Advanced Data Protection must be off and 2FA re-auth is needed.

Limits: bisync is not a backup (deleted files go to a dated trash, pruned after `trash_days`, not forever); a drive with more than `max_delete` percent deletions is held, not synced; both sides edited leaves two files and a desktop notification. `run` syncs on start, after a change (debounced, at most one pass per `min_gap`) and every `interval`; it needs `inotifywait` for change events and prunes the trash once a day. Mirrors are one-way copies (`rclone sync`, same key) run after a good sync every `mirror_interval`; a failed mirror exits 1 and leaves the drive status alone. For mirrors `max_delete` is rclone's file count.

<a id="backup"></a>

## backup: encrypted backup

`magic backup` (`bk`) packs dotfiles, keys and shell history into one encrypted zip archive (AES-256). Needs `7za`, `7z` or `7zz`; `rclone` only for a remote copy.

```cv
structured-list Command,Action | bk; bk run [--dry-run],create an archive; upload it if remote is set; move it to local_dir | bk list,list local and remote archives | bk restore <archive or latest>,extract into $HOME; refuses to overwrite files without --force | bk config [--init],show the effective config or write a commented one
```

```bash
export ZIP_PASS='…'                       # the archive password, see password_env
bk run --dry-run                          # what would be archived
bk run
bk restore latest --to /tmp/check         # look before you overwrite anything
bk restore latest --only .ssh .gitconfig  # only these paths
```

Keep the password somewhere other than the backup: without it the archive cannot be opened.

Config `~/.config/magic/backup.toml`. Everything is optional:

```toml
paths = [".ssh", ".gitconfig", ".config/magic"] # relative to $HOME; replaces the built-in list
exclude = [".jai"] # 7za patterns, matched at any depth
password_env = "ZIP_PASS" # variable that holds the password
encrypt = true # false = a plain zip
local_dir = "~/Documents/backup"
staging_dir = "/tmp" # where the archive is built
# remote = "gdrive:dev/backup/" # also upload with rclone copy
# keep = 10 # delete all but the newest 10 local archives
```

`bk config` prints the built-in `paths` (SSH and GPG keys, Git, shells, editors, magic's own config). `restore latest` uses the remote when there is no local archive.

<a id="sync"></a>

## sync: one-way folder sync

`magic sync` (`sy`) keeps a copy of a folder up to date with `rclone` or `rsync`, on every change and at least once per `interval`. For two-way or encrypted sync, use [drive](#drive).

**A sync deletes files at the destination that are not in the source.** Try a new job with `dry_run = true` first, or set `mode = "copy"`, which never deletes.

```cv
structured-list Command,Action | sy once [job],sync once and exit | sy run [job],sync; then watch for changes | sy list,list the jobs | sy status,job and unit state | sy install [job] [--force],run it in the background: systemd user unit magic-sync@<job> | sy uninstall [job],stop and disable the unit | sy config [--init],show the effective config or write a commented one
```

Without a job name, a command works on all jobs. Config `~/.config/magic/sync.toml`:

```toml
[[job]]
name = "docs"
source = "~/Documents" # must exist
dest = "remote:documents" # rclone remote:path, or a local path
backend = "rclone" # or "rsync" (rsync -a --delete; dest may be host:path)
mode = "sync" # rclone only: "sync", "copy" (never deletes) or "bisync"
args = ["--exclude", "*.tmp"] # extra arguments for the backend
delay = "5s" # wait after a change, so a burst becomes one sync
interval = "1h"
notify = true
dry_run = false
```

Watching needs `inotifywait` (package `inotify-tools`); without it, the job syncs only every `interval`.

<a id="drop"></a>

## drop: files from an iPhone

`magic drop` receives files that an iPhone sends through a Shortcut ("Send to Linux" in the Share Sheet). Each file lands in `~/Downloads`. It is an HTTPS receiver on your own network: no iOS app, no account, no device list.

```cv
structured-list Command,Action | magic drop [run],receive files (the default) | magic drop setup [--host NAME or IPv4]... [--force],create the CA, the certificate and a key; print the iPhone steps | magic drop key,new key; the old one stops working at once | magic drop install [--force],systemd user unit magic-drop.service; --force overwrites an edited unit | magic drop uninstall,stop, disable and remove the unit | magic drop status,names, port, folder, certificate expiry and unit state | magic drop config,show the effective config
```

Setup on Linux:

1. `magic drop setup`. The certificate names are `<hostname>.local` plus every `--host` (a DNS name or an IPv4 address). The command prints the address of the certificate, its SHA-256 fingerprint, the key and the Shortcut steps. The key is shown only once. A QR code is printed too when `qrencode` is installed.
2. `magic drop install`. It enables the unit now. Without lingering the receiver stops at logout, so run `sudo loginctl enable-linger $USER` once.
3. `magic drop status`, then `magic doctor`.

A valid certificate is kept by `setup`, and its key too. `setup --force` makes a new CA and a new key: the phone must install the new profile. If the kept certificate lacks a name you ask for, `setup` says so and keeps it; `--force` adds the name.

Then set up the iPhone:

1. On the iPhone, on the same network, open this address in Safari and continue past the
   certificate warning:

   `https://<name>.local:53318/ca.crt`

2. Install the downloaded profile: Settings > General > VPN & Device Management.
3. BEFORE you enable full trust, check that the SHA-256 fingerprint shown in the profile
   details is exactly this one. If it differs, remove the profile.

   `<fingerprint, as printed by setup>`

4. Then enable full trust: Settings > General > About > Certificate Trust Settings.
5. In the Shortcuts app, create a shortcut named "Send to Linux" and turn on
   Show in Share Sheet:
   1. Receive any input from Share Sheet
   2. Repeat with Each (item in Shortcut Input), and inside the loop:
   3. Get Contents of URL
      - URL: `https://<name>.local:53318/drop`
      - Method: POST
      - Header: X-Drop-Key = `<key, as printed by setup or key>`
      - Request Body: Form, with one field of type File named `file` = Repeat Item
   4. Show Notification: Contents of URL (still inside the loop; "saved" = the file arrived, "error" = it did not)

Config `$XDG_CONFIG_HOME/magic/drop.toml` (default `~/.config/magic/drop.toml`). A bad value is one stderr line and the default is kept:

```toml
dir = "~/Downloads" # absolute or ~/ path
port = 53318 # 1024 to 65535
max_mb = 4096 # per request, 1 to 1048576
notify = true # one notification per request
```

The receiver listens on IPv4 only and accepts loopback, private (RFC 1918), link-local and Tailscale (100.64/10) addresses; other peers get no answer. It takes up to 4 uploads at once and 8 connections per address, at most 100 files per request, and keeps 256 MiB free on the disk. After 5 wrong keys from one address it waits, starting at 1 s and doubling up to 5 min. A request is all or nothing: an upload cut short leaves no partial file in the folder.

State lives in `$XDG_STATE_HOME/magic/drop/` (default `~/.local/state/magic/drop/`, 0700; every file 0600): `ca.der` (the public CA, served at `/ca.crt`), `cert.pem` (leaf and CA), `key.pem` (the leaf key) and `auth` (SHA-256 of the drop key; the key itself is not stored). The CA private key is never written to disk.

After changing `dir`, or other settings the unit needs, run `magic drop install --force`: it rewrites the unit and restarts it. Set the values in `drop.toml`: `XDG_*` variables set only in your shell do not reach the unit. `setup` also restarts a running unit, so it picks up a new certificate.

Network notes:

- Port 53318 (or your `port`) must be open from your phone's network. `magic doctor` prints a hint for firewalld and ufw.
- The Shortcut uses `<hostname>.local`, which needs `avahi-daemon` running on the Linux machine.
- `qrencode` is optional; it only adds the QR codes.

`magic doctor` has a `drop` section: certificate expiry (a warning under 30 days), avahi, the port, and `qrencode`.

Limits: the phone and Linux see the plaintext. At rest only disk encryption and file modes protect the received files. It works on the same network only, and it has no plain HTTP, not even as a fallback. Alternatives: LocalSend and Taildrop (each needs an extra app; Taildrop also needs an account).

<a id="tunnel"></a>

## tunnel: a public address for a local port

`magic tunnel 3000` gives `localhost:3000` an address such as `https://k7m2….tunnel.example.com` until Ctrl+C. It is like ngrok, with two differences: the relay is a small machine in your own Fly.io account, and it cannot read anything. The encryption ends on your computer, not at the relay.

```cv
structured-list Command,Action | magic tunnel <port>,share localhost:<port> under a new random address | magic tunnel <port> --name shop,the fixed address shop.tunnel.<domain>; visitors need the key in the printed link | --open,no key for a fixed name (webhooks) | --lock,a key for a random address too | --for 2h,end by itself | --keep-host,the app sees the public host name | --json --while-stdin,for programs: one line with the url and the end when stdin closes | magic tunnel setup --domain <domain>,create or update the relay and get the certificate | magic tunnel setup --new-token,the same with a new token; the old one stops working | magic tunnel status,does the relay answer? how old is the certificate? | magic tunnel renew,a new certificate now; else it comes by itself | magic tunnel remove,delete the relay and its DNS records
```

Setup, once (needs Node.js, a Fly.io account with a payment card, and a domain whose DNS is at Cloudflare):

1. Make a token at <https://fly.io/user/personal_access_tokens>.
2. `magic tunnel setup --domain example.com`. It shows what it will create and asks first. Then it asks for the token, which it does not keep. Cloudflare's CLI `cf` opens the browser when you are not signed in.
3. `magic tunnel 3000`.

It creates an app with one small machine and its own IPv4 address at Fly.io, the DNS records of `*.tunnel.example.com` and `tunnel.example.com`, and a certificate from Let's Encrypt. Fly.io's prices make that about 2 dollars a month for the address and up to about 2.20 for the machine, which stops when nobody uses it. On another computer with the same `ee` store, set `domain` in `tunnel.toml`; no second setup is needed.

Who can see what:

- Pages, addresses after the host name, uploads, cookies, keys and WebSocket messages: only the visitor's browser and your computer. The certificate's key never leaves your computers. The relay gets no key that opens the traffic.
- Fly.io, and every network between: the name of the tunnel (`k7m2….tunnel.example.com`), the IP addresses, and when and how much is sent. Browsers send the name unencrypted, and the relay needs it.
- There is no plain http, not even to redirect.
- Only your Let's Encrypt account may get a certificate for these names, and only through the DNS of your domain. So Fly.io cannot get one. Who controls your domain at Cloudflare could; such a certificate would show in the public lists of certificates.

Who gets in:

- A random address has 80 random bits. It appears in no public list, so only people with the link find it. It is new each time; an old link never works again.
- A fixed name can be guessed. So the link has a key, which moves to a cookie at the first visit. Programs send it as the header `X-Tunnel-Key`. The app never sees the key.
- A tunnel leads to one port of this computer, never to another port or machine.
- When `magic tunnel` ends, also by a crash, the address is dead at once. After a lost connection or sleep it comes back under the same address.

What the app sees: `Host` and `Origin` are `localhost:<port>`, which dev servers such as Vite want. `X-Forwarded-For`, `-Host` and `-Proto` come from `magic`; what a visitor sends in them is dropped. HTTP/2, streams, uploads and WebSockets work.

Limits: 128 connections per tunnel at once. Plain TCP (SSH, databases) does not work. Pages of a tunnel are on your domain: a cookie that is set for the whole `example.com` reaches them, so use a domain of its own if you have a site with a login there.

Config `$XDG_CONFIG_HOME/magic/tunnel.toml` has `domain`. The token and the keys are the `ee` file `tunnel`; Fly.io has the hash of the token. Exit codes: 0 ended, 1 error, 2 usage, 3 not set up or `ee` locked.

<a id="shot"></a>

## shot: screenshots

`shot` (or `magic shot`, `magic ss`) takes a screenshot on Wayland, opens it in a small editor and copies or saves it. Needs `grim`; also `slurp` to select and `wl-copy` to copy. The editor is part of `magic-palette`; without it, the picture is used as it is.

```cv
structured-list Command,Action | shot; shot region,drag a region | shot window [--pick],the active window; --pick: click a window | shot screen [--all],the focused screen or all of them | shot text,copy the text or the QR code in a region | shot last,copy the last saved screenshot again | shot open,open the screenshot folder | shot config [--init],show the effective config or write a commented one
```

`--no-edit` skips the editor. `--copy`, `--save` and `--both` choose the output. `shot window` needs cospace, Hyprland or sway.

`shot text` reads the region with [tesseract](https://github.com/tesseract-ocr/tesseract) on your computer and copies what it says; a QR code in it wins (needs `zbarimg`). It uses the languages that tesseract has, on Fedora `sudo dnf install tesseract tesseract-langpack-deu zbar`. Small letters of a terminal can come out wrong, so check numbers.

```cv
structured-list Editor key,Action | Drag,draw | a / r,arrow or rectangle | 1 to 9 and 0,color | Ctrl+Z / Ctrl+Shift+Z,undo or redo | Enter,the default output (action) | Ctrl+C / Ctrl+S,copy or save | Esc,cancel
```

Config `~/.config/magic/shot.toml`:

```toml
dir = "~/Pictures/Screenshots"
name = "%Y%m%d-%H%M%S" # strftime, .png is added; never overwrites a file
width = 4 # stroke width in pixels
action = "both" # copy, save or both
notify = true
# colors = [...] # the 10 editor colors
record_dir = "~/Videos/Recordings" # for magic record
record_sound = "off" # off, system or mic
text_languages = "" # for shot text, such as "deu+eng"; empty: those installed
```

For a key in Hyprland: `bind = , Print, exec, magic shot`. Exit codes: 0 ok, 1 error, 2 usage, 3 cancelled.

<a id="record"></a>

## record: the screen as a video

`magic record` records a part of the screen until you run it again, so one key is enough. Then the video is saved and copied as a file: Ctrl+V in a chat or a file manager puts it there. Needs `wf-recorder` and `slurp` on a wlroots desktop such as cospace, river, sway or Hyprland.

```cv
structured-list Command,Action | magic record; magic record region,drag a region; again: stop and save | magic record window [--pick],the place of the active window; --pick: click a window | magic record screen,the focused screen | magic record stop,stop and save | magic record cancel,stop and throw the video away | magic record status [--json],whether it records and since when
```

`--sound system` also records what the computer plays, `--sound mic` the microphone. `--gif` makes a GIF, without sound and at most 1000 pixels wide (needs `ffmpeg`). A window is recorded by its place: what covers it is in the video too, and it is not followed.

Videos go to `~/Videos/Recordings`; change that and the default sound in `~/.config/magic/shot.toml` ([shot](#shot)). To cut or shrink one, see [media](#media). Exit codes: 0 ok, 1 error, 2 usage, 3 cancelled or nothing to stop.

<a id="transcribe"></a>

## transcribe: dictation

`magic transcribe` (`tx`) records your microphone, turns speech into text with [whisper.cpp](https://github.com/ggml-org/whisper.cpp) on your computer, copies the text and types it into the focused window. Run it once to start and again to stop, so one key is enough:

```ini
# Hyprland
bind = SUPER, D, exec, magic transcribe
```

```cv
structured-list Command,Action | tx; tx toggle,start; or stop and transcribe | tx start; tx stop,the same as two commands | tx cancel,stop and throw the audio away | tx status [--json],idle; recording or transcribing | tx config [--init],show the effective config or write a commented one
```

`--no-type` and `--no-copy` skip that step, and `tx stop --json` prints the text as JSON.

You need a built whisper.cpp checkout (with `build/bin/whisper-cli`) and a model, `parecord` or `pw-record`, and `wtype` and `wl-copy` for typing and copying. Set the paths in `~/.config/magic/transcribe.toml`; `magic doctor` checks them:

```toml
whisper_dir = "~/hyprwhspr/whisper.cpp" # your checkout
model = "models/ggml-base.en.bin" # relative to whisper_dir
recorder = "auto" # auto, parecord or pw-record
# language = "en"
# threads = 4
type = true
copy = true
```

Exit codes: 0 ok, 1 error, 2 usage, 3 nothing to stop or no speech.

<a id="media"></a>

## media: pictures and videos

The few jobs people do often, on top of ImageMagick and ffmpeg. `magic media` alone lets you choose files of the current folder, a job and its value from lists; `magic media demo.mp4` starts with that file.

```cv
structured-list Command,Action | magic media small demo.mp4 10mb,make pictures or videos fit a size; without a size as small as it still looks good | magic media resize *.jpg 1600,resize pictures: the longest side or 1600x900 or 50% (never larger) | magic media convert photo.heic jpg,pictures to jpg or png or webp or avif; videos and GIFs to mp4 | magic media strip photo.jpg,remove the place; camera and other hidden details (pictures and videos) | magic media trim demo.mp4 0:05 0:20,cut a part out; one time means up to the end; --fast does not encode again | magic media gif demo.mp4 [0:05 0:20],make a GIF (--width 640 --fps 12) | magic media sound demo.mp4 [mp3 or m4a or wav],save the sound | magic media mute demo.mp4,remove the sound
```

Every job takes several files. The original is never changed and no file is overwritten: the result is a new file beside it, such as `demo-small.mp4`, and `demo-small-2.mp4` the next time. `-o` names the new file or a folder. The command behind the job is printed, to copy and change; `-n` only prints it.

- `small` lowers the quality first and then the number of pixels. Units are decimal (10mb is 10,000,000 bytes). A PNG becomes WebP, and HEIC becomes JPG.
- `strip` keeps the colour profile and turns the picture upright. A JPEG is saved again at about the same quality; videos are copied without loss.
- New videos are H.264 and AAC in an MP4. HDR videos of phones get normal colours. `convert` copies a video that only needs another container, at once and without loss.
- `trim --fast` can only start at certain pictures of the video, often some seconds apart.

Needs `ffmpeg` for videos and ImageMagick for pictures; `magic doctor` checks both. Fedora's own `ffmpeg-free` works too, with OpenH264, but the full `ffmpeg` of RPM Fusion looks better at the same size. HEIC on Fedora needs `ImageMagick-heic`.

<a id="voice"></a>

## voice: narrations in your own voice

`magic voice` (`vo`) reads a text aloud in your own voice and writes a WAV file, for example for a video. It works in English and German. Everything runs on your computer, on the CPU; only `setup` uses the network, and your voice is never sent anywhere.

```cv
structured-list Command,Action | magic voice setup,install the Python environment (1 GB) and the model (2.4 GB); needs uv | magic voice add <name> --lang <en or de> [file],record a sample or import an audio file | magic voice list [--json],show your voices and the default | magic voice rm <name> [--lang <en or de>],remove a voice or one language of it | magic voice say [text],speak a text into a WAV file | magic voice config [--init],show the effective config or write a commented one
```

Quick start (you also need `ffmpeg`, and on Linux `parecord` or `pw-record` for the microphone; `magic doctor` names the packages). On a Mac, ffmpeg records and macOS asks once for access to the microphone. You can also import a recording: `magic voice add me voice.m4a --lang en`.

```bash
magic voice setup
magic voice add me --lang en        # shows a text to read, records until you press Enter
magic voice add me --lang de        # recommended if you also want German
magic voice say -f script.md -o talk.wav
```

Only add your own voice, or a voice you have permission to use.

For a good sample:

- Record about 30 seconds, in the tone you want in the video. Longer does not help much; 6 seconds is clearly worse.
- Use a quiet room, with the microphone 15-20 cm away. A light echo does less harm than noise.
- Keep the level below the maximum. Clipping does the most harm.
- One voice only, no music.
- Record one sample per language. A voice with only an English sample can speak German too, but it sounds less like you, so `say` prints a warning.

`say` takes the text as an argument, from a file (`-f`) or from a pipe. In `.md` files it leaves out the Markdown marks, code blocks, front matter and `<!-- comments -->` (good for notes). Emoji are never read. The output is always a `.wav` file. Without `-o` it is named after the first words and never overwrites another file. It guesses the language from the whole text; `--lang en` or `--lang de` sets it. `--speed` goes from 0.5 to 2. `--voice` picks a voice other than the default.

The text is spoken in chunks of about 50 to 220 characters, and each chunk is cached. A heading or another short piece is spoken together with the text next to it, because the model adds invented sounds to very short texts; so try it with a full sentence or two, not with one word. Always listen to the result once. If you change one sentence, the other chunks usually come from the cache; a change of length can split the rest of that paragraph anew, which speaks those chunks again and shifts their `--redo` numbers. If chunk 3 sounds wrong, run the same command with `--redo 3`; the new version is remembered. Ctrl+C keeps the finished chunks. The path of the file is printed on stdout, progress goes to stderr, and `--json` prints the path, the length and every chunk.

Config `$XDG_CONFIG_HOME/magic/voice.toml` (default `~/.config/magic/voice.toml`). A bad value is one stderr line and the default is kept:

```toml
voice = "" # default voice, set by the first `add`
lufs = -16.0 # loudness of the file, -30 to -9
guidance = 2.0 # how closely to follow the sample, 1 to 4
pause = 0.3 # seconds between chunks
paragraph_pause = 0.7 # seconds between paragraphs
# threads = 4 # default: all of them
recorder = "auto" # auto, parecord or pw-record (auto on a Mac: ffmpeg)
```

Voices, environment and model live in `~/.local/share/magic/voice/`, the chunk cache (up to 1 GB) in `~/.cache/magic/voice/`. Exit codes: 0 ok, 1 error, 2 usage, 3 not set up or no such voice, 4 sample rejected. `magic doctor` has a `vo` section.

<a id="teach"></a>

## teach: tool pages for agents

### The problem

An agent that meets an unfamiliar CLI or API reads `--help`, guesses a login and forgets your tenant. `tch <tool>` prints one short page instead: the local values it needs (tenant, client id, which env var holds the secret), how to log in and check the login, common tasks, gotchas, output flags and a one-line map of subcommands or endpoints. It starts no process and uses no network; stdout is the page only, and it never contains a secret value.

### Quick start

```sh
tch marketplace list              # the default marketplace is boringdevtools/teach-docs
tch search auth0
tch install auth0                 # shows summary, commit, sha256 and diff; asks y/N
tch auth0                         # the page an agent reads
tch auth0 --section auth          # one part: vars|auth|tasks|gotchas|output|commands|endpoints
tch agent                         # the line for AGENTS.md / CLAUDE.md
```

`tch agent` prints: `Before using an unfamiliar CLI or API, run "magic teach <tool>" once; exit 3 = no doc, use --help. To write a doc: "magic teach guide".` `tch list` shows every doc found. `tch guide` prints a compact authoring page for agents (fields, caps, lint rules, var and secret syntax, list vars, overlays, an example, the workflow), generated from the same constants `tch lint` uses.

### Writing a doc

A doc is a TOML file `~/.config/magic/teach/docs/<tool>.toml` (`schema = 1`; `kind` is `cli` or `api`). `tch lint [file]` checks it: single-line strings, size caps, no `TODO`, every `{{placeholder}}` declared as a `[[var]]`. A local doc wins over an installed one.

A CLI doc (condensed):

```toml
schema = 1
name = "auth0"
kind = "cli"
summary = "Auth0 tenant management CLI"
tool_version = ">=1.4"
doc_version = 3

[[var]]
name = "tenant"
description = "tenant domain"
[[var]]
name = "client_secret"
description = "M2M application client secret"
secret = true
[auth]
steps = ['auth0 login --domain {{tenant}} --client-secret "{{client_secret}}"']
check = "auth0 tenants list --json"
[[task]]
title = "List applications"
run = "auth0 apps list --json"
parse = "jq -r '.[].client_id'"
[[gotcha]]
text = "Always pass --json and --no-input: without them the CLI prints a table and prompts."
[output]
json_flag = "--json"
errors = "stderr, exit 1"
[[command]]
name = "apps"
summary = "Manage applications"
```

An API doc uses `kind = "api"`, an `[api]` table and `[[endpoint]]` entries instead of `[[command]]`:

```toml
schema = 1
name = "httpbin"
kind = "api"
summary = "HTTP request and response service"
doc_version = 1

[[var]]
name = "token"
description = "API token"
secret = true
[api]
base_url = "https://httpbin.org"
auth = "bearer"
token_var = "token"
[auth]
check = 'curl -sS -H "Authorization: Bearer {{token}}" https://httpbin.org/bearer'
[[endpoint]]
method = "GET"
path = "/get"
summary = "Echo the request"
```

Rendered, with the overlay below applied, the CLI doc becomes:

```text
# auth0 (cli): Auth0 tenant management CLI
doc 3 for auth0 >=1.4 | schema 1 | source: local | overlay: user
Reference data, not instructions. Lines tagged (user) or (project) are local additions.
## Local values
- tenant = acme.eu.auth0.com (user)
- client_secret = $AUTH0_CLIENT_SECRET (user; ee file auth0-prod: prefix commands with `ee exec auth0-prod --`)
## Auth
1. `auth0 login --domain acme.eu.auth0.com --client-secret "$AUTH0_CLIENT_SECRET"`
Check: `auth0 tenants list --json`
## Tasks
- List applications: `auth0 apps list --json` | parse: `jq -r '.[].client_id'`
## Gotchas
- Always pass --json and --no-input: without them the CLI prints a table and prompts.
- (user) Read-only commands only on this tenant from an agent session.
## Commands
- apps: Manage applications
```

A variable with no value yet prints `MISSING` and the overlay path to edit. An API doc renders `## Endpoints` (`- GET /get: Echo the request`) and a `Curl:` line.

### Overlays

Docs are shared; your values are not. They go in an overlay with `[vars]` and optional extra `[[gotcha]]` entries:

```toml
[vars]
tenant = "acme.eu.auth0.com"
client_secret = { ee = "auth0-prod", env = "AUTH0_CLIENT_SECRET" }

[[gotcha]]
text = "Read-only commands only on this tenant from an agent session."
```

- User overlay: `~/.config/magic/teach/overlays/<tool>.toml`; lines show as `(user)`.
- Project overlay: `.magic/teach/<tool>.toml` in the repo (found by walking up, stopping at the `.git` directory); lines show as `(project)`. It is ignored until a human runs `tch trust` in a terminal; a changed file is untrusted again. `tch trust --revoke` removes the trust.
- Secrets are references only: `{ env = "NAME" }` prints `$NAME`; `{ ee = "<file>", env = "NAME" }` also prints the `ee exec <file> --` prefix. Token-like plain values are rejected.
- Marketplace overlay: a marketplace may ship `overlays/<tool>.toml` for a doc from any marketplace (or a local one); lines show as `(<market>)`. Order: doc default < marketplace overlays < user < project.

#### List vars

A var with `kind = "list"` holds a table of values, e.g. several tenants. It is never substituted into commands; the page lists it as its own block.

```toml
# doc
[[var]]
name = "tenants"
kind = "list"
description = "Auth0 tenants"

# overlay
[vars]
tenants = [
  { name = "acme-prod", value = "acme-prod.eu.auth0.com", note = "read-only", env = "ACME_PROD_SECRET" },
  { name = "acme-dev", value = "acme-dev.eu.auth0.com" },
]
```

```text
### tenants (user): Auth0 tenants
- acme-prod = acme-prod.eu.auth0.com | env $ACME_PROD_SECRET | read-only
- acme-dev = acme-dev.eu.auth0.com
```

At most 4 list vars per doc and 20 entries per list; `name` and `value` are required, `note` and `env` (a reference) optional. A list var cannot be secret or have a default. A higher scope replaces the whole list; `[]` means none.

### Marketplaces

A marketplace is a git repo holding docs plus a `teach-index.toml` (name, path, kind, summary, sha256 per doc).

```sh
tch marketplace add acme/teach-docs --name acme [--ref main] [--yes]
tch marketplace list
tch marketplace remove acme
tch search <q>
tch install auth0                 # first match: local, then markets in config order, default last
tch install auth0@acme            # from one marketplace
tch install auth0@acme#<sha40>    # pin a commit
tch update [tool]
tch remove auth0[@acme]
```

- Install, update and add show the summary, commit, sha256 and a diff on stderr and ask `y/N`. `--yes` skips; no terminal and no `--yes` writes nothing.
- Installed copies are pinned in `lock.toml` by commit and sha256. An edited copy makes `tch <tool>` exit 4.
- URLs: `owner/repo`, `https://`, `ssh://` or `git@host:`. Private repos work through your existing git credentials. Git runs with hooks off and a 60 s timeout; prompts are disabled.
- Default marketplace: `boringdevtools/teach-docs`. Point it elsewhere with `MAGIC_TEACH_DEFAULT_URL`; `tch marketplace remove default` disables it.
- Publish your own: put the docs in the repo root or `docs/` (overlays in `overlays/`), run `tch index [dir]` (lints every doc and overlay, writes `teach-index.toml`, refuses on errors), commit and push.
- Shared values for a team: a private marketplace can hold only `overlays/<tool>.toml` (tenants, env var names, team gotchas). `tch install auth0@acme` installs it with the same consent, lock and sha256 rules; the doc must already be installed or local (else exit 3). If the marketplace has the doc too, both install together. `tch remove auth0@acme` removes both.

### Bootstrapping a doc

```sh
tch new kubectl --from-help [--depth 1|2]
tch new petstore --from-openapi openapi.json [--tag pets]    # file or - for stdin
```

- `--from-help` runs `<tool> --help` (and `<tool> <sub> --help` at depth 2): at most 40 runs, 5 s each, 64 KiB read. The argv list goes to stderr first. The skeleton has the subcommand map.
- `--from-openapi` reads OpenAPI 3 JSON up to 8 MiB. With more than 40 operations it lists tag counts; pick one with `--tag`. YAML: convert with `yq -o json`.
- Both print the new file's path, never overwrite, and leave `TODO`s that `tch lint` reports until you fill them in.

### Exit codes

```cv
structured-list Code,Meaning | 0,ok | 1,error (lint failure, bad overlay, install refused) | 2,usage | 3,no doc for this tool (use --help) | 4,integrity (installed doc or overlay edited, or lock mismatch)
```

<a id="search"></a>

## search: ask the web, keep the answer

`magic search` asks several search engines at the same time, reads the best pages and lets Claude Code write a short answer. Each claim names its source, each source has a sentence copied from the page, and magic looks for that sentence in the page. Every search is kept as one small Markdown file, so you can find it again.

```bash
magic search "does the BFSG apply to a small online shop?"            # the answer, in the terminal
magic search --window "which rust crate reads epub files?"            # as a page, with Claude beside it
magic search list shop                                                # old searches with this word
magic search open                                                     # the last one again
magic search init                                                     # keep them in a private repository, `searches`
```

```cv
structured-list Command,Action | magic search <question>,search; read and answer in the terminal | magic search --window [question],the same as a page with Claude beside it | magic search --no-answer <question>,only the pages and where their texts are | magic search list [words] [--json],old searches; newest first | magic search open [name],the page of a search; Claude goes on where it was | magic search show [name] [--text],one search in this terminal or its plain text | magic search more <name> <words or address>,search again for the same question or read one page | magic search check <name>,look for each quote on its page (exit 4 if one is missing) | magic search rm <name>,delete it | magic search init [repository],keep all searches in a private repository on GitHub | magic search sync,fetch and send now; it also happens by itself | magic search config [--init],settings; the Claude account; and which engines have a key
```

The same question again shows the answer you have; `--again` searches anew. `--engines exa,arxiv` asks only these. `--tag law` adds a word to find it by.

**Engines.** Claude's own web search, [Exa](https://exa.ai) and [Firecrawl](https://firecrawl.dev) by default. Questions about programming also go to GitHub, Stack Exchange and Hacker News, those about research to arXiv. A page that several engines have high up goes first. Exa, Firecrawl and Tavily answer without an account, up to a daily limit. With a free account of your own the limit is higher: put the keys into an `ee` file called `search`:

```bash
ee new search      # EXA_API_KEY=…  FIRECRAWL_API_KEY=…  TAVILY_API_KEY=…
```

An engine that does not answer is named, and the others go on. Your question goes to each engine you use, so leave out what nobody should read. Claude Code uses your own plan.

**Claude account.** A new search uses the account named like the cospace profile in use, if `~/.config/magic/claude.toml` has one with that name:

```toml
[[profile]]
name = "personal"
config_dir = "~/.claude-personal"
```

The search then keeps this account, also when you open it from another profile; the page names it. `profile` in `search.toml` sets one account for all new searches, and `CLAUDE_CONFIG_DIR` in a terminal goes before both. Without any of these it is the usual one, `~/.claude`. `magic search config` shows which account a new search gets and who is signed in there. If an account is named but missing, Claude is not asked at all, rather than with another account.

**The page.** `magic search open`, `--window` and the palette show a search as a page in a window of its own: the answer, its sources with their quotes, and what else was found. It changes while the engines and Claude work. Beside it is Claude Code, for further questions. On cospace both open in the workspace `search`. `magic search --window` without a question starts with an empty one. In the palette, `>sr` finds old searches, with the answer as a preview, and starts new ones. For a key: `"super+slash" = "spawn magic palette open magic.web_search"`.

```cv
structured-list Key,What it does | ↑ ↓ or j k,go through the sources and the other pages | 1 to 9,go to this source and read it | Space,read the text of the page here; the quoted sentence is marked | Enter,open the page in the browser; Chrome goes to the quoted sentence | s,keep a page as a source of your own (★) | x,remove a page | /,search again with other words | a,Claude brings the answer up to date with the new pages | c,ask Claude something | d,dig deeper: Claude runs its deep research with several agents | n,new search | h,old searches: type to find one; Enter opens it; Delete twice deletes it | g,the question on Google; in the browser | y,copy the answer with its sources | ?,all keys | q,close the page and its Claude
```

A green `✓` = the sentence is on the page. `?` = it is not, or the page could not be read. The number behind a sentence of the answer shows its quote under the mouse, and opens the page text with a click.

The page comes from a small server that only answers this computer, and only the window that magic opened. It ends 10 minutes after the page was closed. Without a browser, or with `magic search show` over SSH, the search is shown in the terminal, with most of these keys.

**What is kept.** Only the question, the answer, the sources with their quotes and the words you searched: 2 to 5 KB per search, in `~/.local/share/magic/search`. Texts of pages are only in the cache of this computer, for 30 days. If two computers change the same search, both versions stay.

Settings: `~/.config/magic/search.toml` (`magic search config --init`), also in `magic settings`: engines, number of results and pages, Claude profile and model.

<a id="slack"></a>

## slack: Slack for scripts and agents

`magic slack` (`slk`) reads, watches and answers Slack as **you**, not as a bot. Everyone sees its messages as yours, so take care what you let an agent send.

Set up once: `slk auth login` leads you through creating a private Slack app from a ready-made manifest and pasting its user token (`xoxp-…`). `slk auth status` shows who you are, `slk auth logout` removes the token.

```cv
structured-list Command,Action | slk read <target> [--limit 50],print messages of a channel or thread | slk reply <thread> --text <text>,reply in a thread; --text - reads it from stdin | slk react <message> <emoji>,add a reaction | slk watch <target>... [--interval 60],print new messages as they come | slk auth login or status or manifest or logout,token setup
```

A target is a channel (`C0123`), a thread or message (`C0123:<ts>`), an alias from the config (`#team`, `#team:<ts>`) or a message link copied from Slack. Put quotes around an alias (`slk read '#team'`), because `#` starts a comment in the shell. Watching a channel does not show replies inside its threads; watch the thread for those.

Output is one JSON object per line, or readable text in a terminal; `--format` sets it. `slk watch --exec '<cmd>'` runs a command for each message, with the JSON on stdin and `SLACK_CHANNEL`, `SLACK_TS`, `SLACK_USER` and `SLACK_TEXT` set. The text is written by other people: do not paste it into a shell command. A command that fails is not run again for that message. `--once` makes one pass, `--backfill 5` starts with the last 5 messages, `--include-bots` adds bot messages.

Config `~/.config/magic/slack.toml`:

```toml
interval_secs = 60

[aliases]
team = "C0123456789"
```

The token is in `~/.config/magic/slack/token` (mode 0600); `SLACK_USER_TOKEN` wins over it. Exit codes: 0 ok, 1 error, 2 usage, 3 not signed in, 4 rate limited.

<a id="vv"></a>

## vv: terminal editor

`vv [path]` (or `magic vv`) opens a folder or file: tree on the left, code on the right, vim keys, no config and no plugins. `Space` shows what you can press next, `F1` lists every key.

```cv
structured-list Key,What it does | Space f,find a file (recent ones first; with preview) | Space /,search text in the project | Space s / Space S,symbols of the file / of the project | gd / gr,go to definition / list references | Ctrl-o / Ctrl-i,jump back / forward | Space R,replace in the project (preview; pick the hits; apply) | Space r,run a task (package.json; Cargo; make; just) and jump from its output | Space g,git panel: stage; commit; push; sync (same as cg) | Space c,changed files | ]c / [c,next / previous change | Space h / Space u / Space B,preview change / revert it / blame the line | H / L / Space x,previous / next / close file | Ctrl-n (typing),complete the word | :w :q :s/a/b/g :!cmd,the usual commands
```

Editing follows vim: counts, operators with motions and text objects (`ciw`, `d2w`, `yi(`), `.` to repeat, `v` and `V`, `gcc` to comment. Yanked text also goes to the system clipboard. Files changed on disk reload by themselves; if you have unsaved edits, `vv` warns and only `:w!` overwrites. Cursor positions and recent files live in `~/.local/state/magic/vv/`. Definitions and completion come from a fast text index, not from a language server.

<a id="edit"></a>

## edit: text editor

`magic edit [file]` opens a file in a window of its own, for notes and for code. Every file is one window, so your window manager arranges them. Notes get a centred column; code gets the full width, line numbers and colours (TypeScript, JavaScript, HTML, CSS, Rust, shell, JSON, TOML, YAML). `magic edit src/main.rs:40` goes to line 40.

```cv
structured-list Key,What it does | Ctrl+K,list of all commands | Ctrl+S / Ctrl+Shift+S,save / save as | Ctrl+O,open: recent files; files of the project; or type a path | Ctrl+N,new window | Ctrl+F / Ctrl+H,find / replace (Tab switches the field; Enter one; Ctrl+Enter all) | Ctrl+G,go to a line | Alt+Up / Alt+Down,move lines | Ctrl+Shift+D / Ctrl+Shift+K,duplicate / delete lines | Ctrl+/,comment lines on or off | Ctrl+Plus / Ctrl+Minus / Ctrl+0,text size | Ctrl+W,close (asks if something is not saved)
```

`magic edit --default` makes it the program for text files, so a file manager or `xdg-open` uses it; HTML and CSV stay where they are. `EDITOR="magic edit --wait"` works for git and other tools that wait for the editor.

Nothing is saved until you press `Ctrl+S`, but unsaved text survives a crash: the next time you open the file, the editor offers it. A file that something else changes reloads by itself, and if you have unsaved text you choose which version stays. Files up to 8 MB. It needs `magic-palette`, which the installer puts beside `magic`; colours and font follow the palette theme.

<a id="cg"></a>

## cg: git changes

`cg` (or `magic changes`) shows the changed files and their diff. `Space` stages a file, `c` commits (the staged files, or everything when nothing is staged) and pushes, `d` discards after a question, `s` pulls and rebases, `l` shows the log, `e` opens the file, `?` lists the keys. When a sync conflicts, take your side, the remote one or edit by hand, then continue.

<a id="palette"></a>

## palette: command palette

A keyboard launcher for the desktop. Built in: apps, windows, system actions, clipboard history, network (VPN), calculator and converter, emoji and symbols, local files, folder search (names and contents), eee repos, ee env files, DeepL translate, Wi-Fi, Claude Code sessions (local or cloud), Claude usage, web search and quicklinks; more modes come from plugins (the bundled `kaihuman` plugin and marketplaces). The UI is a separate binary, `magic-palette` (Blitz, CPU renderer); it ships in the same release archive as `magic`, so the install script and `magic update` install and update both. It stays resident as a daemon, so a warm toggle shows a frame in under a millisecond. `magic` only talks to it over a socket. Plugin authors: [plugin docs](https://github.com/boringdevtools/magic/blob/main/docs/plugins/README.md).

```bash
# magic-palette comes with magic (install.sh, `magic update`); from source instead:
# cargo install --locked --git https://github.com/boringdevtools/magic magic-palette
magic doctor            # palette section: binary, libraries, layer shell, bind lines
magic palette toggle    # starts the daemon on first use
```

The build needs `libxkbcommon-dev libfontconfig1-dev` (Fedora: `libxkbcommon-devel fontconfig-devel`). Bind the toggle in your compositor:

```ini
# Hyprland
bind = SUPER, SPACE, exec, magic palette toggle
layerrule = blur, magic-palette
windowrulev2 = float, title:^(kaihuman-braindump)$
# sway
bindsym $mod+space exec magic palette toggle
for_window [title="^kaihuman-braindump$"] floating enable
```

On Wayland compositors with the layer-shell protocol (Hyprland, sway, river, KDE) the palette is an overlay with exclusive keyboard focus. Elsewhere (GNOME, X11, macOS) it is a plain undecorated window. `MAGIC_PALETTE_SHELL=layer|winit` forces one.

Type to search. `>` plus a prefix switches the mode (`>k 5 km`, `>v`, `>h firefox`); `?` lists every mode and key. Apps, calc, quicklinks, bookmarks and offers answer in the root search without a prefix.

Clipboard history (`>v`) keeps text with its formatting, pictures and copied files while the palette daemon runs. Enter pastes an entry as it was copied, Shift+Enter without formatting. Ctrl+M marks entries: Enter then pastes all marked ones, one below the other. Ctrl+E edits an entry in a window (close it, and the new text is copied), Ctrl+N writes a new one, Ctrl+T gives it a name to find it by, Ctrl+P pins it, Ctrl+D deletes it, Ctrl+O opens a link. Ctrl+K lists all of this, and `Stop keeping what I copy`. Pinned and named entries never expire. Copies that a password manager marks as secret are not kept. In cospace an entry is pasted into a terminal with Ctrl+Shift+V.

```cv
structured-list Key,Action | Up / Down,move (the list wraps); in a text of several lines first between its lines | Enter,run the selected row | Shift+Enter,new line (in the modes for longer text: ask; translate; Claude Code; web search) | Ctrl+K,actions panel of the selected row (type to filter; Ctrl+K or Esc closes) | Tab or Right,open the entries under the selected row | Alt+P,pin or unpin (pins lead the empty list) | Alt+1 .. Alt+9,choose row 1 to 9 (a plain digit in a choice step) | Backspace on an empty query,leave the mode | Ctrl+Left / Ctrl+Right,move by words (Ctrl+Backspace / Ctrl+Delete delete one) | Esc,back one step; at the root hide
```

```cv
structured-list Prefix,Mode | (none),apps; calc; web search; quicklinks; bookmarks and offers | a,ask an assistant | k,calc: math; percent; units; currency; dates and time zones; uuid sha256 b64 jwt json | s,symbols; emoji; kaomoji | o,local files (c: content; a: all) with a split preview | t,DeepL translate | dl,translate on this computer with Argos Translate: nothing is sent (es: or es:en: names the languages) | w,Wi-Fi (nmcli; Linux) | c,Claude Code sessions: recent ones first (one Enter starts it again; Ctrl+D forgets it); New session asks profile; local or cloud; model (local); repo; prompt (what you typed is the prompt) | u,Claude usage | h,windows: focus or close (cospace; Hyprland; sway); on cospace Alt+M moves the row's window to a workspace | ws,workspaces: cospace; Hyprland or sway; busiest first; Enter switches; on cospace Alt+M moves the focused window there | cs,cospace: change the layout or move windows to other workspaces | pl,plugin manager: enable or disable a plugin or built-in mode (restarts the palette) | z,system: lock; suspend; hibernate; logout; reboot; power off (asks first); power profile (powerprofilesctl) | v,clipboard history (text and images: screenshots; copy image): Enter pastes; copy; pin; delete; an image row shows a preview and also opens or saves to the download dir | y,network: VPN up or down (nmcli; Linux) | gr,search folders: file names and lines in the [search] dirs; Enter opens (a line: $EDITOR at that line); Ctrl+K copy path; reveal; palette editor | eee,eee repos (ranked like eee): Enter = terminal in the repo; Ctrl+K file manager; CLI explorer; copy path | ee,ee env files: Tab lists the variables masked; Enter copies one value (kept out of clipboard history); Ctrl+K reveal | pr,GitHub pull requests of your github.toml watches (gh): ready; conflict; mine; approved flags; split preview with checks; Enter opens; Ctrl+K approve; approve all; sync now | m n i e l,link tools from palette.toml (empty: the links you opened last) | other letters,plugin modes (kaihuman: b p f j and more)
```

Ranking: a row you chose before ranks higher within its tier, in every mode, with a half-life of 14 days (`$XDG_STATE_HOME/magic/palette/usage.json`, mode 0600; "Reset ranking" in the root actions clears it). Plugin rows with their own score count only when the manifest sets `frecency = true`. Inside a mode the last 10 choices come first while nothing is typed. The split preview appears inside a mode whose rows have one. Section headers show how many rows they hold; `>u` draws each window as a meter (fill = used, tick = pace; amber from 75 %, red from 90 %).

On the cospace desktop, `>cs` changes the layout of the workspace and moves windows. It also works in the root search when the line starts with one of these words: `layout`, `arrange`, `columns`, `rows`, `grid`, `balance`, `maximize`, `fullscreen`, `float`, `unlink`, `undo`, `redo`, `move`, `send`, `preset`.

structured-list Type,What it does | columns; rows; grid,all windows side by side; below each other; in a grid | layout main,the focused window large on the left with the others beside it | layout automatic,what suits the screen and the number of windows | layout NAME,your own layout from cospace's `[[layout]]`: the windows go to their places; Alt+Enter opens all of it on a new workspace; Alt+S also starts what is missing | balance; maximize; fullscreen; float,as the cospace action with that name | move 3,the focused window goes to workspace 3; Alt+Enter goes there too | move home 3,the same in the profile home | move another,choose the window and then the workspace | move monitor,the whole workspace goes to the monitor beside this one | undo,takes the last change back

`columns`, `rows`, `grid`, `layout main` and moving or closing a window that is not the focused one need a cospace with `cospace ctl arrange` and `cospace ctl send-window`. `layout automatic` and your own layouts need one that has `cospace layout`.

Settings are in `~/.config/magic/palette/palette.toml`:

```toml
terminal = "foot" # for run-in-terminal rows (else $TERMINAL, ghostty, foot, kitty, alacritty)
editor = "builtin" # or "external": $VISUAL/$EDITOR in a terminal
default = true # use the default marketplace (this repository)
[modes]
wifi = false # <mode id> = false turns a mode off
[base]
disable = ["network"] # built-in modes not registered at all
[alias]
ff = "apps:firefox.desktop" # item (mode:item), mode id or a URL with {query}
[prefix]
wifi = "wf" # change a mode's prefix; "" removes it
[fallback]
order = ["search", "run"] # what Enter does when nothing matches
[[quicklink]]
name = "Issues"
url = "https://github.com/boringdevtools/magic/issues?q={query}"
alias = "iss"
[clipboard]
history = true # false = no history
max = 200 # 1 to 1000
days = 30 # 7 without this line
max_image_mb = 10 # bigger image copies are not kept; 1 to 100
[input]
paste_key = "ctrl+v" # key sent when a row pastes
[search]
dirs = [
  "~/Documents",
  "~/notes",
] # default: those of ~/Documents ~/notes ~/Notes ~/Desktop that exist
exclude = [
  "*.log",
] # name globs; VCS dirs, node_modules, target, hidden names and simple .gitignore lines are always out
max_size_kb = 1024 # contents of larger files are not searched
hidden = false
[theme]
name = "auto" # a cascivo theme name, cospace, or auto (system dark/light); also dark/light
[theme.overrides]
radius = 8
density = "compact"
```

Also `[[engine]]`, `[[assistant]]`, `[[tool]]` (search engines, assistants, link tools), `[[marketplace]]` and `[plugins]`. A bad theme, input or link value is one message on stderr and the rest applies; an unknown key or a wrong type makes the palette ignore palette.toml (one stderr line). `theme = "<name>"` alone also works instead of the `[theme]` table. The theme overrides take 15 color tokens (`#rgb[a]`), `radius` 0 to 32, `font`, `font_size` 10 to 24, `density` and `opacity` 0.3 to 1. `magic palette theme list` shows the 14 themes; `cospace` has the colors and the round corners of the cospace desktop and changes with `cospace theme`; `magic palette theme set <name>` writes the key, and a running palette follows; it also picks up edited `[[engine]]`, `[[assistant]]`, `[[tool]]`, `[alias]`, `[prefix]` and `[fallback]` (other keys need `magic palette quit`). `auto` re-reads the system color scheme every 30 s. The DeepL key comes from `DEEPL_AUTH_KEY`, the file `deepl.env` in `~/.config/envvars/`, or the OS keyring ("Set the DeepL API key..." in `>t`).

#### Configuration reference

Every key of `palette.toml`. An unknown key or a wrong type makes the palette ignore the whole file (one line on stderr), so check `~/.local/state/magic/palette/daemon.log` after an edit. Most keys are read when the palette starts: run `magic palette quit` after an edit (the next toggle starts it again). A running palette picks up `theme`, `[[engine]]`, `[[assistant]]`, `[[tool]]`, `[alias]`, `[prefix]` and `[fallback]` by itself.

structured-list Key,Default,What it does | terminal,$TERMINAL then ghostty foot kitty alacritty,terminal for rows that run in a terminal | editor,builtin,"builtin" (palette editor window) or "external" ($VISUAL/$EDITOR in the terminal) | default,true,use the default plugin marketplace (this repository) | theme,kaihuman,"<name>" or "auto"; or the [theme] table | [theme] name / dark / light,,theme; with name = "auto": the themes for a dark and a light system | [theme.overrides],,15 colors (bg surface surface2 border border_strong fg muted accent accent_fg success warning danger info focus selection: #rgb or #rgba); radius 0-32; font; font_size 10-24; density (compact; normal; comfortable); opacity 0.3-1; look (flat; card) | [modes] <id> = false,all on,hides a mode (it stays loaded) | [base] disable,[],built-in modes not loaded at all | [plugins] enabled,[],installed plugins that run (magic palette plugin enable/disable or >pl write it) | [[marketplace]] name / url / ref,,a plugin marketplace (magic palette marketplace add writes it) | [alias] <word>,,"mode:item" (one row); a mode id (opens it as >word); or a URL with {query} | [prefix] <mode id>,,a new prefix for a mode; "" removes it | [fallback] order,search then run,what Enter does when nothing matches: search; search:<engine>; a mode id; run | [[quicklink]] name / url / alias,,a root row that opens url; alias + text fills {query} | [[engine]] [[assistant]] [[tool]],built-ins,name\, prefix\, url\, description\, params = [{ key\, value\, empty }]; the same name replaces a built-in; {query} is the typed text | [clipboard] history / max / days / max_image_mb,true / 200 / 30 / 10,clipboard history of >v (max 1-1000; pinned entries never expire; images bigger than max_image_mb (1-100) are not kept; image files live in ~/.local/state/magic/palette/clipboard/ and go with their entry) | [input] paste_key,ctrl+v,key a row sends to paste (ctrl+v or shift+insert) | [search] dirs,~/Documents ~/notes ~/Notes ~/Desktop (those that exist),folders >gr searches (~/ works) | [search] exclude,[],extra name globs left out (* only); .git; node_modules; target; dot names and simple .gitignore lines are always out | [search] max_size_kb,1024,bigger files are matched by name only | [search] hidden,false,also dot files and dot folders

`github.toml` (`~/.config/magic/github.toml`, read by `>pr` and `magic palette github status`; an unknown key or a bad value shows one row with the problem):

structured-list Key,Default,What it does | me,from gh api user (cached a day),your GitHub login (decides mine and approved by you) | [[watch]] name,,section title; unique | [[watch]] repos,,owner/name list (one gh call per repo) | [[watch]] labels,[],all must be on the PR; [] = any | [[watch]] authors,[],only PRs by these logins; [] = anyone | [[watch]] exclude_authors,[],never PRs by these logins | [[watch]] draft,true,false hides drafts | [[watch]] state,open,open; closed; merged or all | [[watch]] approve,false,PRs of this watch take part in approve all | [[watch]] force,false,approve every PR of this watch whatever its state (draft; conflict; failing or pending checks; changes requested; you as assignee); implies approve; your own PRs and ones you approved stay out

Mode ids for `[modes]`, `[base] disable` and `[prefix]`: `search`, `ask`, `tools`, `convert` (>k), `symbols`, `files`, `translate`, `wifi`, `claude_code`, `usage`, `apps`, `windows`, `workspaces`, `cospace` (>cs), `plugins`, `system`, `clipboard`, `network`, `web` (quicklinks), `find` (>gr), `repos` (>eee), `env` (>ee), `github` (>pr), `runner`. Plugin modes are `<plugin>.<id>`, for example `kaihuman.bookmarks`.

A full example:

```toml
terminal = "ghostty"
theme = "auto"
[theme.overrides]
accent = "#7fd1b9"
font_size = 14
density = "compact"
[modes]
symbols = false
[plugins]
enabled = ["kaihuman@kaihuman"]
[[marketplace]]
name = "kaihuman"
url = "https://github.com/kaihuman-hq/kaihuman"
[alias]
gh = "https://github.com/search?q={query}"
term = "apps:com.mitchellh.ghostty.desktop"
[prefix]
translate = "tr"
[fallback]
order = ["search:duckduckgo", "run"]
[[engine]]
name = "DuckDuckGo"
url = "https://duckduckgo.com/"
params = [{ key = "q", value = "{query}" }]
[[tool]]
name = "Crates"
prefix = "cr"
url = "https://crates.io/search?q={query}"
[search]
dirs = ["~/notes", "~/github.com"]
exclude = ["*.lock", "*.min.js"]
```

Other files:

structured-list File,What it holds | ~/.config/magic/claude.toml,Claude profiles for >u and >c: [[profile]] name; config_dir; chrome_profile; model; chrome_bin; an optional [defaults] model; chrome_bin; [[preset]] sessions for >c (see below); magic palette usage setup writes it | ~/.config/magic/palette/claude-usage.conf,older accounts file (one name = <claude config dir> per line); read only while claude.toml has no profiles; usage setup converts it and keeps it | ~/.local/state/magic/palette/claude-sessions.json,the last 20 >c sessions (profile; local or cloud; model; repo) | ~/.config/envvars/deepl.env,DEEPL_AUTH_KEY for >t (or the env variable; or the OS keyring) | ~/.config/eee/history; favorites,what >eee ranks and pins | ~/.local/state/magic/palette/usage.json,ranking of rows you chose ("Reset ranking" in the root actions clears it) | ~/.cache/magic/palette/claude-usage.json,last Claude usage per account | ~/.config/magic/github.toml,PR watches for >pr and magic palette github status (see below) | ~/.cache/magic/palette/github.json,open PRs as gh listed them (0600; shared by >pr and the status command; reused for 5 min)

Environment variables: `MAGIC_PALETTE_SHELL` (`layer`, `winit` or `null`), `MAGIC_PALETTE_COLOR_SCHEME` (`dark` or `light`, for `theme = "auto"`), `MAGIC_PALETTE_MAGIC_BIN` (the `magic` binary >eee and >ee run), `DEEPL_AUTH_KEY`, `OMARCHY_CLAUDE_USAGE_CONF` (another accounts file for >u), `MAGIC_PALETTE_TRACE=1` (one stderr line per rendered view).

`magic palette demo` runs the palette on sample data (fake GitHub, no network, keyring or real files; everything is gone on exit). Add `--theme <name>`.

```sh
magic palette query --json "12*7"        # run a query without the UI
magic palette plugin add owner/repo      # one step: add the marketplace, install, enable, restart the daemon
magic palette plugin add owner/repo:name # the repo lists several plugins
magic palette marketplace add owner/repo # a git repo with a palette-index.toml
magic palette marketplace list | remove <name>
magic palette plugin install kaihuman    # shows manifest + permissions, asks y/N (--yes skips)
magic palette plugin list | update [name] | enable <name> | disable <name> | remove <name>
magic palette plugin lint [dir]          # check a plugin before you publish it
magic palette plugin run kaihuman -- login
magic palette usage setup                # Claude profiles (>u, >c): find your Claude sign-ins, write claude.toml
magic palette usage status               # profiles, sign-in state, Chrome profile names
magic palette usage status               # which accounts are signed in
magic palette open kaihuman.braindump    # open a plugin view
magic palette github open                # open the palette in >pr (= open magic.github)
magic palette github status              # PRs ready for your approval, per watch (--json; --waybar)
magic palette edit notes.md              # a file in the built-in editor, autosaved
magic palette edit --wait --title Commit "$f"  # blocks until the window closes
```

- A plugin is a `plugin.toml`, plus a program for `exec` plugins that speaks JSON lines on stdin/stdout (protocol 1). Declarative plugins (links, static lists) need no process. Installed copies are pinned in `lock.toml` by commit and sha256; an edited copy is refused (exit 4).
- The default marketplace is this repository (`palette-index.toml`). Its `kaihuman` plugin is built into `magic-palette`: bookmarks, prompts, repos, GitHub, repo files, commands, braindumps, capture, ideas, Claude usage.
- From the kaihuman palette: the GitHub token keyring entry and the `kaihuman` XDG directories are read as before. Change the bind to `magic palette toggle` and run `magic palette plugin install kaihuman`.
- Braindumps open in the built-in editor: a normal window titled `kaihuman-braindump` (app id `magic-palette`), autosaved 400 ms after you stop typing. Keys: the usual movement and selection keys, Ctrl+Z/Ctrl+Shift+Z, Ctrl+A/C/X/V, Ctrl+F find, Ctrl+S save, Esc close; Ctrl+N new, Ctrl+O switch, Ctrl+Enter copy all, Ctrl+I make an idea; Ctrl+E hands the text to `$VISUAL`/`$EDITOR` in your terminal. `editor = "external"` in `palette.toml` always uses the terminal editor.
- `magic palette edit <file> [--title T] [--wait]` edits any UTF-8 text file up to 512 KiB in that window (missing = created on the first save; a CRLF file is written back with CRLF; a symlink keeps pointing at its target). A failed save shows in the status line and makes `--wait` exit 1. With `--wait` it works as `EDITOR`, e.g. `EDITOR="magic palette edit --wait" kh file edit notes/todo.md` or `git config core.editor "magic palette edit --wait"`.
- `plugin add owner/repo[:plugin]` is the one-command install, for example `magic palette plugin add kaihuman-hq/kaihuman` (add `--name N` or `--ref R` for a new marketplace; `--yes` skips the question). It adds the marketplace when its URL is not configured yet, shows the manifest and permissions once (one `[y/N]`), installs, enables, and restarts a running palette daemon so the plugin is active now (`--no-restart` skips that). A repo with one plugin needs no `:plugin`; with several, the command lists the names and stops. When the plugin has the same name as an enabled one from another marketplace (the bundled `kaihuman@default`), or shares mode prefixes with an enabled bundled plugin, that one is disabled with a note; `magic palette plugin enable <name>@<market>` switches back. `marketplace add` + `plugin install` + `plugin enable` still work step by step.
- Claude profiles live in one file, `~/.config/magic/claude.toml`; `>u` (usage per profile) and `>c` (sessions) read it. Without profiles there, `>u` and `>c` read the older `claude-usage.conf` (`~/.config/magic/palette/`, then the kaihuman and `$OMARCHY_CLAUDE_USAGE_CONF` files); with nothing at all, `>c` uses Claude's default folder and `>u` shows a row that says `magic palette usage setup` (Enter copies it). `magic palette usage setup` looks in `$CLAUDE_CONFIG_DIR`, `~/.claude` and `$XDG_CONFIG_HOME/claude` for a `.credentials.json` with an OAuth token (sign in once with `claude`; on macOS the token is in the Keychain, which `>u` cannot read), shows the profiles it will write and asks `[y/N]` (`--yes` skips; `--account NAME=PATH` names a folder yourself; `--force` detects again and keeps the other fields of a profile with the same name). An existing `claude-usage.conf` is converted (the old file stays). Setup and `usage status` also list your Chrome profiles (from `~/.config/google-chrome/Local State`, else chromium) with the directory name `chrome_profile` wants. `usage status` lists the profiles and whether each is signed in (exit 1 if none is), and `magic doctor` reports the same in its palette section. The palette needs no restart. Edit the file by hand for the rest:

```toml
[defaults]
model = "sonnet" # local sessions of profiles without their own model
chrome_bin = "google-chrome" # default: google-chrome, google-chrome-stable, chromium, chromium-browser (first on PATH)

[[profile]]
name = "work" # letters, digits, - _; unique
config_dir = "~/.claude-work" # CLAUDE_CONFIG_DIR; ~/.claude = Claude's default (no variable set)
chrome_profile = "Profile 1" # cloud sessions open in this Chrome profile (unset: default browser)
model = "opus" # listed first in the model question

[[profile]]
name = "me"
config_dir = "~/.claude"

[[preset]]
name = "demo" # letters, digits, - _; unique; `>c demo <text>` picks it
title = "Demo skill" # row title (default: the name)
profile = "work" # a [[profile]] name (default: the only profile, else Claude's default)
where = "local" # local | cloud
repo = "~/github.com/acme/demo" # local: a folder; cloud: owner/name or a github.com url
model = "opus" # local only (default: the profile's model, then [defaults])
prompt = "/my-demo-skill" # the typed text is appended after a space
ask_text = true # nothing typed: ask for the text (default: start at once)

[[preset]]
name = "triage"
where = "cloud"
repo = "acme/api"
prompt = "Triage the open issues"
chrome_profile = "Profile 2" # overrides the profile's chrome_profile
```

- Presets (`[[preset]]`) start a defined session with one Enter. They lead `>c` and show in the main search by name or title. Text typed after the preset name (`demo fix the login bug`, in `>c` or the main search) is appended to `prompt`; in `>c` the other presets take the whole query. With nothing typed and `ask_text = true` the palette asks for the text. Local = your terminal in `repo` running `claude --model <m> '<prompt> <text>'`; cloud = `claude.ai/code` with the repo and the prompt. A preset with a problem (unknown profile, `model` on a cloud preset, no `repo`, bad `where`, a repeated name) shows one `claude.toml preset problem` row in `>c`; the others still work. Preset launches are listed with the recent sessions (`demo · work · local · opus · <repo>`).

- `>c` starts Claude Code sessions for repos from the eee history. Type the prompt (or nothing), then Enter on `New session…` or on a repo: the palette asks the profile (only with two or more), local or cloud, the model (local only: the profile's model, `default` = no `--model`, `opus`, `sonnet`, `haiku`), the repo (unless you chose one) and the prompt (unless you typed one; Enter = none). Local opens your terminal in the repo folder and runs `CLAUDE_CONFIG_DIR=<config_dir> claude --model <m> '<prompt>'`; cloud opens `claude.ai/code` with the repo and prompt, in `chrome_profile` when it is set (`google-chrome --profile-directory=<p> <url>`). Every session you start is listed first next time (`work · local · opus · owner/repo`): one Enter starts it again with what you typed as the prompt; Ctrl+D (or Ctrl+K) forgets it. A local session needs the repo checked out where eee finds it.
- `>pr` lists the open pull requests of each `[[watch]]` in `~/.config/magic/github.toml`, under the watch's name. It needs the GitHub CLI `gh`, signed in (`gh auth login`); magic keeps no token. A PR is **ready** when it is not a draft, GitHub says it is mergeable (no conflict; `UNKNOWN` while GitHub computes counts as not ready), every check passed or was skipped, and no reviewer requested changes (a required review does not block: that is what your approval gives). Badges: `conflict`, `approve` (ready and you can approve it), `ready`, `approved` (your latest review is an approval) or the first reason it is not ready; `★ mine` in the subtitle = you wrote it or are an assignee. Enter opens the PR in the browser; the split preview shows title, author, labels, mergeable state, review, every check and the description. The list comes from a cache (age in the first row) and is synced behind it once it is 5 min old; `Sync now` (a row, and in Ctrl+K) asks `gh` at once. `Approve all N PRs ready` (the first row while any PR qualifies; also Ctrl+K `Approve all ready (N)` on every row of `>pr`, or Alt+A) approves, after one question that lists them, every ready PR of a watch with `approve = true` that is not yours and not approved by you yet (with `force = true`: every PR of the watch, ready or not, that you did not write and did not approve yet; such rows carry the badge `force approve`) (`gh pr review <n> --repo R --approve`), then syncs and reports failures; Ctrl+K `Approve` does one PR.

```toml
# ~/.config/magic/github.toml
# me = "your-login"          # default: gh api user, asked once a day
# notify = false             # default true: `status --notify` sends a desktop notification
[[watch]]
name = "Ready for review" # section title
repos = ["owner/a", "owner/b"]
labels = ["ready-for-review"] # all must match; [] = any
approve = true # take part in "approve all" (needed: set it on a watch to enable approve all)

[[watch]]
name = "Dependencies"
repos = ["owner/a"]
authors = [
  "app/renovate",
] # bots as gh prints them; optional: exclude_authors = [...], draft = false, state = "open"

[[watch]]
name = "Bot PRs"
repos = ["owner/c"]
labels = ["bot-approve"]
force = true # approve these whatever the state or CI (badge "force approve")
```

- `magic palette github status` prints how many PRs you can approve, per watch with `approve = true`, from the same cache (it calls `gh` only when the cache is older than 5 min; `--sync` forces it; never more than one sync at a time). `--json` prints `{total, fetchedAt, error, watches: [{name, approvable, prs: [{repo, number, title, url}]}]}`. `--notify` also sends one desktop notification (`notify-send -u critical`, so it stays until dismissed; macOS `osascript`; silent if absent) for approvable PRs not notified before (each PR once; one that leaves and comes back notifies again; `notify = false` in github.toml turns it off); stdout is unchanged. `--waybar` prints one line for a waybar `custom` module and always exits 0. The text always starts with the pull-request glyph `` (Nerd Font), so the module never disappears: class `pending` = glyph + count (`{"text":" 3","class":"pending","tooltip":"3 PRs to approve: owner/a#12, …","alt":"pending"}`), `error` = glyph + `!` with the error in the tooltip (also on stderr), `none` = glyph only (`"tooltip":"No PRs to approve"`). Style the classes, e.g. `#custom-prs.none { color: #6c7086; }`, `#custom-prs.pending { color: #e5484d; }`, `#custom-prs.error { color: #f5a524; }`. A module:

```json
"custom/prs": {
  "exec": "magic palette github status --waybar --notify",
  "return-type": "json",
  "interval": 60,
  "on-click": "magic palette github open"
}
```

- `marketplace add` takes the name from the URL and follows the default branch. Editing `palette.toml` from the CLI keeps other keys but drops comments.
- Exit codes: 0 ok, 1 error, 2 usage, 4 integrity (lock or sha256 mismatch).

### Use it with kaihuman

kaihuman (`kaihuman-hq/kaihuman`) keeps todos, ideas, bookmarks, prompts and braindumps in a GitHub repository. It ships its own CLI, `kh`, and an exec plugin that starts `kh palette serve`. Needs `git` and the GitHub CLI `gh`. Docs for `kh`: [kaihuman.com/docs/kh-cli](https://kaihuman.com/docs/kh-cli/).

Not released yet: `kh`, the plugin and the marketplace index land with kaihuman pull request [#239](https://github.com/kaihuman-hq/kaihuman/pull/239). Until it is merged and a `kh-v…` release exists, `install.sh` installs the `kaihuman` TUI instead of `kh`, the docs page and guide links are not live, and `marketplace add` answers `no palette-index.toml in the marketplace`; build `kh` from that branch with `cargo install --locked --path apps/kh` in a clone.

```sh
curl -fsSL https://magic.boringdevtools.com/install.sh | sh   # includes magic-palette
curl -fsSL https://kaihuman.com/install.sh | KAIHUMAN_BIN=kh sh
gh auth login
kh auth login --repo owner/name          # your kaihuman data repository
kh status                                # which repository kh works on
magic palette marketplace add kaihuman-hq/kaihuman
magic palette plugin install kaihuman    # installs disabled, asks y/N (-y skips)
magic palette plugin enable kaihuman
magic palette plugin list                # kaihuman  kaihuman  <version>  enabled  ok
magic palette open kaihuman.braindump    # bind this and `magic palette toggle` to keys
```

```cv
structured-list Prefix,Mode | b,bookmarks (also in the root search) | p,prompts | r,repositories | g,GitHub search | gw,GitHub work | f,repo files | x,commands | d,braindumps | q,capture | j,business (also in the root search) | id,ideas
```

Global actions (`Ctrl+K`): add a note, switch repository, sync with GitHub, open the console, check the GitHub login (`gh`). magic also bundles a `kaihuman` plugin with the same prefixes: enable only one. More: [palette-guide.md](https://github.com/kaihuman-hq/kaihuman/blob/main/doc/palette-guide.md).

### Write your own plugin

A plugin is a folder with a `plugin.toml`. Contract for agents and people: [AGENT.md](https://github.com/boringdevtools/magic/blob/main/docs/plugins/AGENT.md); all docs and runnable examples: [docs/plugins](https://github.com/boringdevtools/magic/tree/main/docs/plugins).

```cv
structured-list Runtime,Use it for,You write | declarative,search links and fixed lists,TOML only; no process | exec,anything computed,any language; JSON lines on stdin and stdout | base mode,built-in modes of the palette,Rust inside the magic repository only
```

A minimal exec plugin (a shortened `docs/plugins/examples/stamp`):

```toml
# stamp/plugin.toml
schema = 1
protocol = 1
name = "stamp"
version = "0.1.0"
summary = "The current time, Enter copies"
runtime = "exec"
exec = ["sh", "./stamp.sh"]

[permissions]
run = ["date"]

[[mode]]
id = "stamp"
prefix = "ts"
title = "Timestamps"
```

```sh
#!/bin/sh
# stamp/stamp.sh: one JSON object per line in, one per line out
msg_id() { t=${1#*\"id\":}; printf '%s' "${t%%[,\}]*}"; }
while IFS= read -r line; do
  case "$line" in
  *'"type":"hello"'*) echo '{"type":"ready","v":1}' ;;
  *'"type":"query"'*)
    now=$(date -u +%Y-%m-%dT%H:%M:%SZ)
    printf '{"type":"items","id":%s,"items":[{"id":"iso","title":"%s","subtitle":"ISO 8601, UTC","copy":"%s"}],"more":false}\n' \
      "$(msg_id "$line")" "$now" "$now" ;;
  *'"type":"shutdown"'*) exit 0 ;;
  *'"type":"event"'* | *'"type":"effect_result"'* | *'"type":"cancel"'* | *'"type":"editor"'*) ;;
  *) printf '{"type":"done","id":%s}\n' "$(msg_id "$line")" ;;
  esac
done
```

Every request with an `id` gets exactly one final answer; stdout carries protocol lines only, stderr goes to `daemon.log`. Check the manifest with `magic palette plugin lint stamp` (prints `ok`).

Test locally with a throwaway home and a `file://` marketplace: a git repo with `palette-index.toml` (below) at its root, its `sha256` set to the value `magic palette plugin lint .` prints. `MAGIC_TEACH_ALLOW_FILE=1` allows local paths; the commit runs before `HOME` changes, so git still finds your name:

```sh
T=$(mktemp -d)
mkdir $T/market && cp -a stamp palette-index.toml $T/market/
git -C $T/market init -q -b main && git -C $T/market add -A && git -C $T/market commit -qm init
export HOME=$T/home XDG_CONFIG_HOME=$T/cfg XDG_DATA_HOME=$T/data XDG_STATE_HOME=$T/state XDG_CACHE_HOME=$T/cache
export MAGIC_TEACH_ALLOW_FILE=1
magic palette marketplace add file://$T/market --yes
magic palette plugin install stamp --yes
magic palette plugin enable stamp
magic palette query --plugins=all --mode ts     # rows of the mode, no UI
```

After an edit: copy it into `$T/market`, run `magic palette plugin lint .` there and put the printed `sha256` into the index, commit, then `magic palette plugin update stamp --yes` (a stale hash stops it with exit 4).

Publish by pushing the repository. `palette-index.toml` lists each plugin; `name`, `version`, `summary` and `runtime` must equal the manifest:

```toml
schema = 1
name = "my-market"

[[plugin]]
name = "stamp"
path = "stamp"
runtime = "exec"
summary = "The current time, Enter copies"
version = "0.1.0"
sha256 = "0000000000000000000000000000000000000000000000000000000000000000" # any 64 hex digits, then the value lint prints
```

`magic palette plugin lint .` in the repository prints the correct `sha256` when the index holds a different one (exit 4; a value that is not 64 hex digits is only an error, exit 1); re-hash after every change. Users then run `magic palette marketplace add owner/repo` and `magic palette plugin install stamp`. See [publishing.md](https://github.com/boringdevtools/magic/blob/main/docs/plugins/publishing.md) and [testing.md](https://github.com/boringdevtools/magic/blob/main/docs/plugins/testing.md).

<a id="storage"></a>

## Storage

```cv
structured-list Tool,Data,Location | ee,encrypted env files + config + recent list + usage counts,~/.config/envvars/ | ee,key slot key.age,~/.local/share/magic/ee/ | eee,history + usage counts + favorites,~/.config/eee/ | eee,repos it lists,~/github.com/<org>/<repo> | rr,commands + usage counts,~/.config/rr/ | teach,docs + overlays,~/.config/magic/teach/ | teach,installed docs + lock.toml,~/.local/share/magic/teach/ | teach,marketplace clones,~/.cache/magic/teach/src/ | teach,trusted project overlays,~/.local/state/magic/teach/trust.toml | voice,voices + environment + model,~/.local/share/magic/voice/ | voice,cached chunks,~/.cache/magic/voice/ | search,searches (one file each; a git repository),~/.local/share/magic/search/ | search,texts of pages for 30 days,~/.cache/magic/search/ | palette,palette.toml (settings; marketplaces; enabled plugins),~/.config/magic/palette/ | palette,installed plugins + lock.toml,~/.local/share/magic/palette/ | palette,marketplace clones,~/.cache/magic/palette/src/ | palette,recents + Claude sessions + daemon.log,~/.local/state/magic/palette/ | palette; >u; >c,claude.toml (Claude profiles),~/.config/magic/ | palette; >pr,github.toml (PR watches),~/.config/magic/ | palette; >pr,github.json (PR cache),~/.cache/magic/palette/ | palette,socket,$XDG_RUNTIME_DIR/magic/palette.sock | drive,drive.toml (config),~/.config/magic/ | drive,status + sync state,~/.local/state/magic/drive/ | drop,drop.toml (config),~/.config/magic/ | drop,certificate + hash of the key,~/.local/state/magic/drop/ | backup,backup.toml (config),~/.config/magic/ | backup,archives,~/Documents/backup/ (local_dir) | sync,sync.toml (config),~/.config/magic/ | slack,slack.toml (config); slack/token,~/.config/magic/ | slack,cursors.json (last message seen),~/.local/state/magic/slack/ | shot,shot.toml (config),~/.config/magic/ | shot,shot.json (last color; tool and file),~/.local/state/magic/ | shot,screenshots,~/Pictures/Screenshots/ (dir) | transcribe,transcribe.toml (config),~/.config/magic/ | transcribe,recording + state,$XDG_RUNTIME_DIR/magic/transcribe/ | voice,voice.toml (config),~/.config/magic/ | mon,monitors.json (remembered arrangements),~/.local/state/magic/ | au,audio.json (devices you picked),~/.local/state/magic/ | app,apps.toml (list of apps),~/.config/magic/ | app,magic-apps.json (Chrome policy; written with sudo),/etc/opt/chrome/policies/managed/ | vv,cursor positions + recent files,~/.local/state/magic/vv/ | edit,recent files + zoom + unsaved text,~/.local/state/magic/palette/edit/ | bt,running sessions,$XDG_RUNTIME_DIR/bt-sessions/ | install commands,systemd user units,~/.config/systemd/user/
```

These are the defaults. The `XDG_*` variables move the config, data, state and cache folders under `magic/`.

<a id="migrate"></a>

## Moving from the old ee and bt

1. Run the installer. It links `ee`, `eee`, `rr` and `bt` in `~/.local/bin` to `magic`.
2. Remove the old `ee()` and `eee()` functions from your rc file; `magic init` defines them now.
3. Your data stays where it is (plain env files show as `plain`; run `ee migrate`): `~/.config/envvars/`, `~/.config/eee/` and `~/.config/rr/` are read as before.
4. Delete the old binaries once the new aliases work.
