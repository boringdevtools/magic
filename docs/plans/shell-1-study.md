# shell, round 1: study

Scope: replace the owner's zsh with an own shell: pure Rust, very small, only what is used. This round
collects facts and options; round 2 decides, round 3 plans.
Marks: **[V]** read on 2026-12-11 (web page, crates.io, repo code); **[U]** from memory, not verified.
Limits: github.com pages were mostly closed for this session (raw files, crates.io, docs sites worked). Nothing
was measured on the owner's machine: all startup numbers are from third-party posts or estimates.
Input: the owner's `.zshrc`, one sourced alias/function file, `starship.toml` (paths generalized here).

## 1. Feature inventory

Marks: **must** (daily use breaks without it), **nice**, **drop**.

### 1.1 Interactive

| Feature                                                                     | Today                | Mark                       |
| --------------------------------------------------------------------------- | -------------------- | -------------------------- |
| Line editing, emacs keys (move, word, kill/yank, Ctrl-A/E/W/U/K, Ctrl-L)    | zle                  | must                       |
| Multi-line input (open quote, trailing `\`, `&&`), paste (bracketed)        | zle                  | must                       |
| History: up/down prefix search, Ctrl-R                                      | atuin (TUI + sqlite) | must (via atuin)           |
| History side log `cmd\|cwd` (`zshaddhistory`)                               | own hook             | drop (atuin stores cwd)    |
| Autosuggestion (gray text, right arrow accepts)                             | zsh-autosuggestions  | must                       |
| Tab completion: files/dirs, commands on PATH, aliases, functions            | compsys              | must                       |
| Tab completion: git (subcommands, branches), kubectl                        | omz + compsys        | must                       |
| Tab completion: pnpm, bun, fx, asdf, nvm                                    | sourced scripts      | nice                       |
| Prompt: duration, user, dir (4 parts), node version, k8s ctx (alias, color) | starship             | must                       |
| Prompt: gcloud, git branch (hide main/master), git status counts            | starship             | must                       |
| Second prompt layer: agnoster theme + `kube_ps1`                            | omz                  | drop (duplicates starship) |
| Job control: Ctrl-C, Ctrl-Z, `fg`, `bg`, `jobs`, `cmd &`                    | zsh                  | must (Ctrl-C), nice (rest) |
| Syntax highlight, vi mode, spelling correction, globbing qualifiers         | not configured       | drop                       |
| `cd` extras from omz (`..`, `...`, auto_cd, `-`), `ll`/`la`                 | omz                  | nice (plain aliases)       |
| Terminal title, window resize                                               | omz/zle              | nice / must                |
| ee/eee wrappers + aliases from `magic init` (eval of magic stdout)          | `magic init zsh`     | must                       |

### 1.2 Scripting: what the config really runs

| Construct                                                                    | Where                               | Mark                                 |
| ---------------------------------------------------------------------------- | ----------------------------------- | ------------------------------------ |
| `export K=V`, PATH prepend/append, `${VAR:-default}`, `$HOME`                | .zshrc                              | must                                 |
| `alias a=b` (file with env vars and aliases; omz git plugin: `gst`, `gpsup`) | aliases file, omz                   | must                                 |
| Functions with args, `local`, `$1`, `"$@"`, `shift`, `return`                | `gcaa`, `_tmux_open`                | must                                 |
| `&&`, `\|\|`, `;`, pipes, subshell `( … )`, `>/dev/null 2>&1`, `>>`          | all                                 | must                                 |
| `$(…)` command substitution, `${1:-…}`                                       | `gcaa`                              | must                                 |
| `if`/`for`/`while read`, `[[ -f … ]]`, `[ -s … ]`, `==` with glob            | tmux helpers, nvm guard             | nice (see below)                     |
| Arrays, `typeset -ga`, `+=`, `"${a[@]}"`, `${a[@]:2}`                        | tmux helpers                        | drop (native)                        |
| zsh flags `${(q)x}`, `${(e)x}`, `${(@s/:/)x}`, anonymous `() { … }`          | tmux helpers                        | drop (native)                        |
| `eval "name() { … }"` (functions generated from a config file)               | tmux helpers                        | drop (native)                        |
| `source file`, `. file`, `source <(cmd)`, `eval "$(tool init zsh)"`          | atuin, starship, fx, asdf, nvm, bun | drop as syntax; replace per tool     |
| `print -P`, `autoload`, `compinit`, `_comps`, zinit bootstrap, `PROMPT=`     | zinit, omz                          | drop                                 |
| ee/eee: `eval` of `source '<f>'` / `cd '<dir>'` / `export`/`unset` lines     | `cmd/init.rs` [V]                   | must (small fixed grammar or native) |

Reading of the table:

- The config is ~95% environment setup, aliases and tool init. Real "programs" are three: `gcaa` (5 words of
  POSIX), the tmux session helpers (the only heavy zsh code), the `zshaddhistory` log.
- The tmux helpers are data-driven (`name:dir1[:dir2…]` lines → one command per name). They are better as a
  native feature (a `magic` subcommand or shell builtin reading the same file) than as a reason to implement
  arrays, `eval` and `${(q)}`.
- Tool init (`atuin`, `starship`, `asdf`, `nvm`, `fx`, `bun`, `pnpm`) is zsh code by accident. What it does is
  small: PATH entries, hooks before/after a command, a prompt, completions. All of it has a non-shell
  equivalent (section 3.4, 4.5).
- So the minimum script surface is: env + alias + simple functions + lists/pipes/redirects + `$(…)`. `if`/`for`/
  `[[ ]]` are wanted for comfort at the prompt, not by the config.

## 2. Where zsh startup time goes

No number below is from the owner's machine. Step zero of any path: `zmodload zsh/zprof` + `zprof`,
`hyperfine 'zsh -i -c exit'`, and `zsh-bench` [V].

- zsh itself: bare zsh is 3% of the 50 ms first-prompt threshold in zsh-bench, so ~1.5 ms; other posts say
  ~10 ms [V]. dash ~0.7 ms, bash ~2-5 ms, fish ~14 ms (one OpenBSD run) [V]; fish 4 15-20 ms, nushell 30-50 ms
  are unmeasured estimates [V as estimate].
- zsh-bench thresholds (below = not perceivable): first prompt 50 ms, first command 150 ms, command lag 10 ms,
  input lag 20 ms. Stock oh-my-zsh: first prompt 187%, **command lag 366%** (~37 ms on every prompt) [V].
- Per component (third-party measurements; config items in the owner's order of likely cost):

| Item                                                                        | Cost                                         | Mark    |
| --------------------------------------------------------------------------- | -------------------------------------------- | ------- |
| `nvm.sh` sourced eagerly                                                    | ~300-500 ms (430 ms in one profile)          | [V]     |
| completion subprocesses (`fx --comp`, kubectl, bun, pnpm; Node tools worst) | ~400 ms total in one profile; 50-150 ms each | [V]/[U] |
| compinit full (with compaudit); omz runs its own                            | ~240 ms; `-C` saves ~170 ms; cached 10-30 ms | [V]/[U] |
| oh-my-zsh (lib + 4 plugins + agnoster)                                      | 200-400 ms                                   | [V]     |
| omz kubectl plugin: `kubectl completion zsh` on every start                 | background fork, CPU not latency             | [V]     |
| `asdf.sh` (bash version, < 0.16) + completions                              | 10-50 ms; 0.16+ is a Go binary, PATH only    | [U]/[V] |
| `eval "$(starship init zsh)"`, `eval "$(atuin init zsh)"`                   | ~10 ms and 5-20 ms                           | [V]/[U] |
| zinit (loads nothing here)                                                  | 5-20 ms, pure waste                          | [U]     |
| Per prompt: agnoster git calls + `kube_ps1` + starship                      | 37 ms (omz) + 10-40 ms (starship)            | [V]/[U] |
| Per key: zsh-autosuggestions                                                | 1-3 ms, not a problem                        | [U]     |

- Sum for this config, nothing cached: roughly 0.6-1.5 s to the first prompt [U, estimate], and a prompt lag
  well above the 10 ms threshold because three prompt systems run (agnoster, kube-ps1, starship).
- **Honest conclusion: the slowness is the config, not zsh.** Published repairs of similar configs: 1.4 s →
  53 ms, 770 → 40 ms, 33 ms [V]. A fixed zsh config (no omz, no zinit, lazy nvm or mise, cached init output,
  `compinit -C`, one prompt) reaches 40-80 ms first prompt.
- What an own shell can add beyond a fixed zsh: first prompt in single-digit ms, and prompt lag below 10 ms
  if prompt data (git, k8s, node) is computed in-process and async instead of one `starship` spawn per prompt
  (~10-40 ms [U]). That is a real but small gain; the larger gains are simplicity and ownership.

## 3. Prior art: Rust shells and libraries

### 3.1 Shells

| Shell                         | State [V]                      | Syntax           | Fit                                                                                         |
| ----------------------------- | ------------------------------ | ---------------- | ------------------------------------------------------------------------------------------- |
| fish 4.9.3                    | active; core in Rust since 4.0 | own, not POSIX   | Has everything in 1.1 built in; starship + atuin official; not a library; GPL [U]           |
| nushell 0.117                 | active, MIT                    | own, structured  | Heavy (30-50 ms est.), no `eval`; source of reedline                                        |
| brush 0.5/0.6                 | active, MIT, 0.x               | bash 5.3 target  | Job control, bash-completion works, embeddable (`brush-core`); starship/atuin via bash init |
| yash-rs 3.8                   | active, GPL-3.0                | POSIX            | "interactive features are not yet implemented"                                              |
| ion                           | stale                          | own              | skip                                                                                        |
| cicada 1.3.1                  | maintained, small              | bash-like subset | Closest in spirit to "tiny own shell"; reference to read                                    |
| shrs, flash, oursh, nsh, dune | stale or early                 | mixed            | skip                                                                                        |

- brush details [V]: 3,600+ tests against bash, 96% of bash-completion tests pass, git/docker completion
  work; missing `select`, `wait -n`, `disown`, signal traps partly. atuin under brush is unproven (needs
  bash-preexec/DEBUG trap behaviour). No published size or startup numbers for any of these shells.
- fish is the zero-code answer if "own shell" is not a goal: it covers the whole interactive list, costs a
  rewrite of ~30 lines of functions, and is not embeddable.

### 3.2 Line editor and terminal

- reedline 0.53.0 [V]: history, `DefaultHinter` (fish-style suggestion from history/completions), menus
  (columnar, list, IDE), highlighter, validator (multi-line), emacs + vi, external printer. Deps: crossterm,
  rustix, fd-lock, nu-ansi-term, serde, strum, unicode crates; sqlite and clipboard optional.
- rustyline 19.0.0 [V]: `HistoryHinter` (gray suggestion) [U], completer, highlighter, validator; simpler
  completion UI; deps nix, libc, unicode crates. Lighter than reedline.
- linefeed, liner: dead [V]. termwiz, r3bl: too heavy.
- Terminal: crossterm 0.29 is already in the lock file via ratatui [V]. `src/tui/mod.rs` has raw mode on
  /dev/tty, `read_key`, list navigation; `env/unlock.rs` has a minimal line input. No cursor motion, kill/yank
  or history code exists in the repo [V].
- Own editor: ~600-1000 lines for emacs keys, multi-line, hint, one completion menu, on crossterm events.
  Feasible and keeps deps at zero new crates; the risk is Unicode width and terminal edge cases.

### 3.3 Process, tty, signals

- In the crate today: `nix 0.31` (signal, fs, resource, process, user), `unsafe_code = "forbid"` for the whole
  workspace [V]. signal-hook and rustix are transitive only.
- Safe building blocks [U unless marked]: `std::process::Command` + `CommandExt::process_group(pgid)` (stable
  since 1.64), nix `waitpid(…, WUNTRACED)`, `setpgid`, `tcsetpgrp`, `killpg`; rustix has safe `setpgid`,
  `waitpid`, `kill_process_group` [V]. signal-hook 0.4.6 gives a safe API for handlers [V].
- Unsafe in both nix and std: `fork`, `sigaction`/`signal`, `pre_exec`. This is the wall, see 4.1.
- Parsers [V versions]: brush-parser 0.5.0 (bash incl. `[[ ]]`, arrays, here-docs; deps peg, bon, cached, uuid,
  tracing: moderate), yash-syntax 0.25 (POSIX, async, pulls yash-env), conch-parser (dead since 2019),
  tree-sitter-bash (C runtime, not pure Rust), shlex 2.0.1 / shell-words 1.1.1 (word splitting only).
  A hand-written recursive-descent parser for the subset in 1.2 is ~500-800 lines.

### 3.4 Prompt, git, k8s, history, completion

- starship 1.28.0 has no `[lib]` target: not usable as a library [V]. Direct call, no shell code [V]:
  `STARSHIP_SHELL=<name> STARSHIP_SESSION_KEY=<16 chars> starship prompt --terminal-width=N --status=N
  --pipestatus="…" --cmd-duration=<ms> --jobs=N --shlvl=N` (+ `--right`, `--continuation`). stdout = prompt.
  Escape wrapping depends on `STARSHIP_SHELL` (`%{ %}` zsh, `\[ \]` bash); which value gives plain ANSI is open.
- Native prompt instead of starship: the used modules are few. k8s: starship reads `$KUBECONFIG` files and
  takes `current-context`, no kubectl spawn [V]; a line scan + mtime cache is enough [U]. node: version file
  or `node -v` cached per directory. gcloud: active config file [U]. duration, user, dir: trivial.
- git: starship uses gix in-process (`status`, ahead/behind, stash reflog) with a timeout; falls back to the
  git CLI for reftable [V]. gix costs several MB and compile time [U]. For a small shell: read `.git/HEAD` for
  the branch, spawn `git --no-optional-locks status --porcelain=v2 --branch` async with a timeout for counts.
- atuin without shell code [V, from atuin.zsh/atuin.bash]: `ATUIN_SESSION=$(atuin uuid)`; before a command
  `id=$(atuin history start -- "<line>")`; after it `atuin history end --exit N --duration=<ns> -- <id>` in the
  background; Ctrl-R/up: `ATUIN_QUERY=<buf> atuin search -i` with the TUI on the tty and the result on a
  swapped stream (`__atuin_accept__:` prefix = run now); suggestion: `atuin search --cmd-only --limit 1
  --search-mode prefix`. A spawn per key for suggestions is too slow: keep an in-memory recent list, ask atuin
  async.
- Completion without compsys [U]: cobra tools (kubectl, helm, gh, flyctl) answer `<tool> __complete <words>`
  with candidates + `:<directive>`; clap tools with `COMPLETE=<shell>`; git via `git --list-cmds=…`,
  `for-each-ref`, `--git-completion-helper`; carapace (Go binary, ~1000 commands, JSON) as optional external
  completer as nushell does; bash-completion through a `bash` spawn is slow (50-200 ms). Files, PATH commands,
  aliases: own code.
- Tools and the shells they support [V]: starship and atuin (bash, zsh, fish, nu, xonsh, pwsh, …), zoxide (adds
  a generic `posix` mode), mise (`activate` for 7 shells, or shims = PATH only), direnv (`export json`).
  nvm is bash/zsh only [U]; asdf ≥ 0.16 and mise shims need only a PATH entry [V]/[U].

### 3.5 Reuse or write

| Part               | Recommendation for round 2                                                   |
| ------------------ | ---------------------------------------------------------------------------- |
| Terminal I/O       | reuse crossterm (already present)                                            |
| Line editor        | spike both: own minimal editor vs reedline; decide on size, startup, feel    |
| Parser + evaluator | write (subset of 1.2); brush-core only if architecture D is chosen           |
| Job control        | write on std `process_group` + nix; unsafe question in 4.1 decides the scope |
| Prompt             | native modules; `starship prompt` as a config option, not the default path   |
| History, Ctrl-R    | reuse atuin by process calls                                                 |
| Git info           | git CLI async + `.git/HEAD`; no gix                                          |
| Completion         | write files/commands; cobra `__complete` + git helpers; carapace optional    |

## 4. Hard problems

### 4.1 Job control with `unsafe_code = "forbid"`

- A job-control shell must: put each pipeline in its own process group, hand the terminal to it
  (`tcsetpgrp`), wait with `WUNTRACED`, take the terminal back, and itself not be stopped by SIGTTOU/SIGTTIN/
  SIGTSTP.
- Problem 1, own signal disposition: ignoring SIGTTOU/SIGTSTP needs `sigaction` (unsafe in nix). Ignored
  dispositions are inherited through exec; std resets only SIGPIPE [U], so children would ignore Ctrl-Z.
  Options: (a) handlers via signal-hook (handled signals reset to default on exec; safe API) plus blocking
  SIGTTOU with nix `pthread_sigmask` (safe, already used in `slack/watch.rs` [V]) around `tcsetpgrp`: but the
  blocked mask is inherited by children; (b) a tiny sidecar crate that allows unsafe for `sigaction` +
  `pre_exec` (the forbid lint is workspace-wide by `[workspace.lints]`, a crate can opt out); (c) no job
  control: children share the shell's group, Ctrl-C works by default, no Ctrl-Z/`fg`/`bg`.
- Problem 2, race: std spawn returns after exec, so the parent calls `tcsetpgrp` late; a child that reads the
  tty at once can get SIGTTIN. Real shells call it in the child too (needs `pre_exec`, unsafe).
- (c) is a serious candidate: tmux covers most "background" needs of this user. Round 2 needs a spike that
  shows what (a) really does with vim, less, `sleep` + Ctrl-Z, a pipeline, and ssh.
- Also needed in any variant: SIGINT must not kill the shell while a child runs; SIGWINCH redraw; SIGHUP to
  jobs on exit; restore termios after a child crashes in raw mode; exit status of signalled children.

### 4.2 POSIX compatibility or own syntax

- Full POSIX sh is large (here-docs, `case`, traps, arithmetic, all expansions, field splitting); bash/zsh
  compatibility is far larger. "Reduced to the max" and "runs my old .zshrc" exclude each other.
- What must stay POSIX-shaped: what muscle memory types (`a && b | c > f`, `$VAR`, `$(…)`, quotes, `VAR=x cmd`,
  globs, `~`), and the lines `magic env`/`magic repo` print for eval.
- Pasted one-liners from docs (`for f in *; do …; done`, `export X=$(…)`) decide how much control flow is
  needed. An escape hatch makes the subset safe: lines the parser does not know go to `sh -c`/`bash -c` on
  request or by rule; env changes there do not come back.

### 4.3 Tools that emit zsh/bash init code

- No tool in this config needs its shell code if the shell has native hooks (3.4): atuin and starship by
  process calls; asdf ≥ 0.16 / mise shims and bun, fly, krew, cargo by PATH entries; fx/pnpm/bun completion
  are nice-to-have.
- nvm is the exception: it is a bash function that changes the env of the running shell. Options: mise or
  asdf-nodejs for node (recommended), or an env-diff import: run `bash -c 'source f; env -0'`, apply the
  difference (the bass/fenv method of fish [U]); functions and aliases are lost.
- ee/eee: `magic init` emits bash/zsh/fish glue [V]. A shell in the same repo calls `magic env`/`magic repo`
  natively (or links the code) and applies `cd`/`source`/`export`; needs `MAGIC_INIT_V=2`, `MAGIC_EE_WRAP=2`
  semantics kept.

### 4.4 Login shell

- Being the login shell means: entry in `/etc/shells`, argv0 with leading `-`, and callers that run
  `$SHELL -c '<POSIX text>'`: ssh remote commands, scp, rsync, display managers reading `~/.profile`, tmux
  `run-shell`, IDEs (`$SHELL -ilc env`), `su`, flatpak [U].
- Safe pattern (fish and nushell recommend it [U]): login shell stays bash or zsh; the terminal emulator and
  tmux `default-command` start the new shell. `$SHELL` stays POSIX. `#!/bin/sh` and `#!/bin/bash` scripts are
  never affected: the shebang picks the interpreter.
- So the new shell is an interactive shell only. `-c` support is still useful (tmux `new-window 'cmd'`).

### 4.5 Smaller ones

- Environment at start: without a login shell in front, PATH and exports must come from the shell's own
  config (fast, declarative), not from `.zprofile`.
- Config format: a script in the shell's own subset, or TOML (`[env]`, `[alias]`, `path = […]`) plus a small
  functions file. TOML fits the repo conventions (`$XDG_CONFIG_HOME/magic/<tool>.toml`).
- Aliases from the omz git plugin (~200): only the used ones should move; the owner's history (atuin) can
  list which.
- Unicode width, bracketed paste, terminal title, OSC 7/133 (cwd and prompt marks for tmux/terminals).
- Testing: pure parser/expander/completer units; a pty harness for the editor and job control (none exists in
  the repo yet; tests run as root here).

## 5. Candidate architectures

**A. Minimal POSIX-ish interactive shell (own everything).** Own parser/evaluator for the subset in 1.2 plus
`if`/`for`/`while`/`case`; own or reedline editor; native prompt, atuin calls, native completion; job control
per 4.1. Pro: one small binary, full control, real `source` of simple files. Con: most code (est. 4-6k lines),
POSIX corner cases never end, highest risk in job control.

**B. Tiny command language + delegation.** Only: simple commands, pipes, `&&`/`||`/`;`, redirects, `$VAR`,
`$(…)`, quotes, globs, aliases, `VAR=x cmd`. Config in TOML (env, path, aliases, prompt, tmux sessions).
Functions are either one-line templates or external scripts (`gcaa` = 1 line; tmux helpers = native builtin
or `magic` subcommand). Unknown syntax → `sh -c` with a visible marker. Pro: smallest (est. 2-3k lines), fits
"reduced to the max", nothing to be compatible with. Con: pasted multi-line snippets run in a child shell;
no control flow at the prompt; a second place (scripts) for logic.

**C. Keep zsh, fix the config.** Remove omz and zinit, one prompt (starship), lazy nvm or mise, cached init
and completions, `compinit -C`; `magic` could generate the cached glue. Pro: days not weeks, zero risk,
40-80 ms. Con: not an own shell; prompt lag stays at the starship spawn; zsh remains.

**D. brush-core embedded.** Rust host with brush as the interpreter, own prompt/atuin/completion glue.
Pro: bash compatibility and bash-completion for free, job control done. Con: large dependency tree in 0.x,
not "lightweight", startup unknown; conflicts with the house rule "no new crates unless unavoidable".

Recommendation going into round 2: do C's measurement first (it gives the baseline and is useful in any
case), then build **B with A's door open**: the parser is written so that `if`/`for` can be added later, job
control starts as variant (c) or (a) of 4.1 after a spike. D only if the spike shows the own evaluator is
not viable. fish is the honest "buy" alternative and should be named in the evaluation.

Where it lives:

- New crate `crates/<name>` with its own small binary (recommended): startup must not pay for `magic`'s size
  and init (tokio, ashpd, age, ureq are linked there); a shell crash or panic must not involve other tools;
  an unsafe sidecar (4.1 b), if chosen, stays isolated. Shared code (theme, tty helpers, ee/eee logic) by a
  path dependency or by spawning `magic`.
- `magic` subcommand (`magic sh` + argv0 alias): one binary to install and update, direct calls into
  `cmd/env` and `cmd/repo`. Cost: every shell start loads the big binary; needs a measurement (`magic --version`
  wall time) before it is excluded.

## 6. Open questions for round 2

1. Baseline: `zprof`, `hyperfine`, `zsh-bench` of the current config and of a fixed config. Is < 80 ms with
   zsh already "fast enough", or is the own shell wanted in any case?
2. Job control: spike 4.1 (a) with zero unsafe. Does Ctrl-Z/`fg` work with vim, less, pipelines? If not:
   sidecar crate with unsafe, or no job control?
3. Editor: own (crossterm) or reedline? Measure binary size, cold start, and the suggestion/menu quality.
4. Language: is B enough? Count in atuin history how often `for`/`if`/`while`/`[[` were typed at the prompt.
5. Prompt: native modules or `starship prompt` spawn? Measure the spawn (`starship timings`); which
   `STARSHIP_SHELL` value gives plain ANSI output?
6. Completion: is cobra `__complete` + git helpers + files enough, or is carapace needed? Timeouts for slow
   completers (kubectl against a remote cluster).
7. Node: move nvm to mise/asdf (PATH only), or implement the env-diff import from bash?
8. Config format: TOML or a script in the shell's own language; how aliases of the omz git plugin are
   selected and moved; where the tmux session helper lives (shell builtin or `magic` subcommand).
9. Home and name: own crate/binary or `magic` subcommand (measure `magic` startup); binary name and how
   `magic update` and the release archives carry a second binary.
10. Budget: targets to accept the result, proposed: first prompt < 10 ms, prompt lag < 10 ms, binary < 3 MB
    stripped, zero unsafe in own code (or one audited sidecar).
11. Start mode: confirmed interactive-only (terminal/tmux command), login shell unchanged?
