# shell, round 2: evaluation and decisions

Base: `shell-1-study.md`. This round challenges it, decides every open question, and fixes the architecture
and the v1 cut. Round 3 writes the implementation plan.
Marks: **[M]** measured in this session (cloud container, Rust 1.97, Linux 6.18, tests as root); **[S]** shown
by the spike; **[U]** not verified. Still nothing is measured on the owner's machine.

## 1. Critical view of round 1

### 1.1 Is an own shell worth it?

No, not for speed. The honest numbers:

- Round 1 already says it: the slowness is the config. A fixed zsh config (architecture C) reaches 40-80 ms
  first prompt in 1-2 days. An own shell reaches ~3-5 ms. Both are under the 50 ms "not perceivable" line (or
  at it), so the startup gain cannot be felt.
- The only gain that can be felt is prompt lag: one `starship` spawn per prompt (10-40 ms [U]) against an
  in-process prompt (< 2 ms). Even that is available in zsh with a small native prompt binary.
- The cost is 3-5 weeks of work, then maintenance forever, and daily friction: pasted snippets, missing
  completions, tools that assume bash/zsh/fish.
- fish gives the full interactive list today for zero code. It is the rational "buy".

What an own shell really gives: one TOML file instead of a plugin stack, a binary the owner understands
completely, no init scripts of other tools, and the fun of it. Those are valid reasons, and the owner decided
to build. So the task of this round is to keep the cost bounded:

1. Hard budgets (1.3) that are tested in CI, so the shell cannot slowly become what it replaces.
2. A strict cut list (section 5) and a visible `sh -c` fallback, so a missing feature never blocks work.
3. zsh stays the login shell and gets the one-day repair of C anyway: it is the baseline for the comparison
   and the place to return to on a bad day.
4. A kill rule: after two weeks of daily use, if the fallback rate (counted by the shell, 1.3) is above 10% of
   lines, or the owner starts zsh by hand more than once a day, the language cut of section 2 is wrong and is
   reopened before any v2 work.

### 1.2 What round 1 got wrong or left weak

- **Job control was over-rated as a risk.** Round 1 treated "no job control" (4.1 c) and an unsafe sidecar
  (4.1 b) as serious candidates. The spike (section 3) shows full job control in ~120 lines with zero unsafe.
  Both are dropped.
- **The size estimate for B was too low.** 2-3k lines covers parser + evaluator only. With editor, completion,
  prompt, history and job control the honest v1 estimate is ~3,500 lines plus ~1,500 lines of tests.
- **"Spike both editors on startup" was the wrong question.** Startup is equal [M] (1.1 ms for std, crossterm,
  rustyline and reedline binaries; the process floor is 0.9 ms). The editors differ in size, dependency count
  and in who owns the event loop (2.3).
- **Three open questions cannot be answered here** (baseline timing, history counts of `for`/`if`, starship
  spawn time): they need the owner's machine. They are made non-blocking: the fallback covers the language
  question, the native prompt removes the starship question, and round 3 ships a measurement script.
- **The atuin plan was too optimistic.** A process call before every command adds 5-20 ms [U] to each Enter
  if it is synchronous. It must be asynchronous, and the shell needs its own history for suggestions anyway.
- **The tmux helpers are not a shell feature.** Round 1 left it open. They are data-driven tmux commands and
  belong in `magic`, usable from any shell.

### 1.3 Budgets (acceptance criteria)

| Budget                                              | Target      | How it is checked                               |
| --------------------------------------------------- | ----------- | ----------------------------------------------- |
| First prompt (exec → first prompt byte on the pty)  | ≤ 5 ms      | pty test, median of 50; CI limit 15 ms          |
| Key → repaint (insert, move, suggestion)            | ≤ 1 ms      | unit bench on the editor core, no I/O           |
| Prompt lag (command exit → next prompt, sync part)  | ≤ 2 ms      | pty test; no process spawn on this path         |
| Enter → child `exec` (shell overhead)               | ≤ 2 ms      | pty test with `/bin/true`                       |
| Async prompt parts (git counts)                     | ≤ 200 ms    | timeout, then the part is dropped for this line |
| Tab completion: local sources / external completers | 20 / 500 ms | timeout, then partial result                    |
| Binary, stripped, release                           | ≤ 1 MB      | CI size check                                   |
| New crates in `Cargo.lock`                          | 0           | review                                          |
| `unsafe` in own code                                | 0           | workspace lint `unsafe_code = "forbid"`         |
| Own code without tests                              | ≤ 3,500 loc | review; more needs a reason in the plan         |

Reference [M]: `/bin/true` 0.87 ms, `sh -c exit` 1.0 ms, `bash -c exit` 1.5 ms, `bash -ic exit` (no rc) 8.9 ms.
The shell counts lines sent to the fallback (`$XDG_STATE_HOME/magic/msh/stats`) for the kill rule.

## 2. Decisions on the open questions

### 2.1 Language and config

| Question         | Decision                                                                                        | Why                                                                           |
| ---------------- | ----------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------- |
| Syntax           | B: tiny language + automatic `sh -c` fallback                                                   | Config needs no control flow; a POSIX subset never ends (round 1, 4.2)        |
| Native grammar   | commands, `\|`, `&&`, `\|\|`, `;`, `&`, `> >> < 2> 2>&1`, quotes, `$VAR`, `${VAR}`, `${VAR:-x}` | Exactly the "must" rows of round 1, 1.2                                       |
|                  | `$(…)`, `$?`, `$1 $@ $#` in functions, `~`, globs `* ? […]`, `VAR=x cmd`, `#` comments          |                                                                               |
| Fallback         | Line with a reserved word (`if for while case function {`), here-doc, `$((`, `${x#…}`, `(…)`    | Paste of a doc snippet must work; a dim `sh:` marker shows it ran in a child  |
|                  | goes whole to `fallback` (default `sh`, config `bash`); env changes do not come back            |                                                                               |
| Parser shape     | Hand-written recursive descent, AST with a `Fallback(String)` node                              | `if`/`for` can become native later without a rewrite (A's door)               |
| Config format    | TOML, `$XDG_CONFIG_HOME/magic/msh.toml`; no rc script in v1                                     | Repo convention; `toml` 1.2.3 + serde already in the workspace; no eval order |
| Aliases          | `[alias]` table, first word only, recursive once                                                | Covers the alias file and the used omz git aliases                            |
| Functions        | `[fn]` table: name → one line in the native grammar with `$1`, `"$@"`, `${1:-x}`                | `gcaa` is one line; more logic = a script on PATH                             |
| omz git aliases  | Move only the used ones: list from `atuin history list --cmd-only`, counted; owner picks        | ~200 aliases, a handful in use                                                |
| tmux helpers     | Not in the shell: `magic` subcommand reading the same `name:dir1[:dir2…]` file (own change, v2) | Works in zsh too; no arrays/`eval` needed in the shell                        |
| `source`         | Builtin for the env subset only: `export K=V`, `unset K`, `cd`, `alias`, comments               | Enough for ee/eee output and env files; anything else is an error             |
| ee / eee         | Builtins: run `MAGIC_EE_WRAP=2 magic env …` / `magic repo …`, apply stdout with the env subset  | Same contract as wrapper v2; the shell exports `MAGIC_INIT_V=2`               |
| Builtins v1      | `cd` (`-`, `..`), `exit`, `export`, `unset`, `alias`, `source`, `jobs`, `fg`, `bg`, `ee`, `eee` | Smallest set; `echo`, `test`, `pwd` stay external (coreutils)                 |
| Builtins + pipes | A builtin or function cannot be a pipeline stage in v1 (clear error)                            | No `fork`; functions expand to commands first, so `gcaa \| cat` still works   |

### 2.2 Environment and tools

| Question          | Decision                                                                                       | Why                                                              |
| ----------------- | ---------------------------------------------------------------------------------------------- | ---------------------------------------------------------------- |
| PATH              | `path = ["~/.local/bin", …]` in TOML, prepended in order, missing dirs skipped, duplicates cut | A `stat` per entry is microseconds; no script is sourced         |
| Env               | `[env]` table with `$VAR`/`~` expansion, applied before `path`                                 | Replaces every `export` line of `.zshrc`                         |
| Node              | mise or asdf ≥ 0.16: only the shims dir in `path`. nvm is dropped                              | nvm is a bash function (300-500 ms); shims need no shell support |
| bun, fly, krew, … | `path` entries                                                                                 | Their init code only sets PATH                                   |
| Env-diff import   | Not in v1. v2: `import-env <file>` (`bash -c 'source f; env -0'`, apply the difference)        | Only needed for tools that insist on a bash script               |
| Start mode        | Interactive only: terminal command and tmux `default-command`. Login shell and `$SHELL` stay   | Round 1, 4.4; `msh -c '<line>'` exists for tmux `new-window`     |

### 2.3 Interactive parts

| Question        | Decision                                                                                           | Why                                                                 |
| --------------- | -------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------- |
| Prompt          | Native, sync parts: status, duration, user, dir (4 parts), git branch (`.git/HEAD`, hide main)     | No spawn on the prompt path; all are file reads or already known    |
|                 | k8s context (`current-context` line scan, cached by mtime), gcloud config, node from version files |                                                                     |
| Git counts      | Async: thread runs `git --no-optional-locks status --porcelain=v2 --branch`, repaint on result     | The prompt is never late; 200 ms timeout                            |
| starship        | Not in v1. v2 option `prompt.command`                                                              | Spawn cost and the plain-ANSI `STARSHIP_SHELL` value are unverified |
| History         | Own file `$XDG_STATE_HOME/magic/msh/history` (append, last 10,000, loaded at start)                | Up/down prefix search and suggestions must not spawn                |
| atuin           | Optional when on PATH: `history start`/`end` in a background thread, Ctrl-R = `atuin search -i`    | Keeps the owner's sync and search; never blocks Enter               |
| Ctrl-R fallback | Own incremental search over the history file                                                       | Shell works without atuin                                           |
| Autosuggest     | Newest history line with the buffer as prefix; Right/End/Ctrl-E accept, Alt-F one word             | Linear scan of 10k lines is far below 1 ms; no atuin call per key   |
| Completion v1   | Paths; first word: PATH commands (scanned in a thread at start), aliases, functions, builtins      | The cheap 90%                                                       |
|                 | git: static subcommand list + `git for-each-ref` for branches/tags                                 | Round 1 "must"                                                      |
|                 | cobra tools from `complete.cobra = ["kubectl", …]`: `<tool> __complete <words>`, 500 ms timeout    | One generic protocol covers kubectl, helm, gh, flyctl               |
| carapace        | Not in v1. v2: `complete.external` command with a JSON contract                                    | A Go binary as a hard dependency is not "reduced to the max"        |
| Line editor     | Own, on crossterm 0.29 (see below)                                                                 | Owns the event loop; 0 new crates                                   |
| Job control     | Full (`&`, Ctrl-Z, `fg`, `bg`, `jobs`), approach of section 3                                      | Spike passed; costs ~120 lines in the spike                         |
| Terminal extras | Bracketed paste, title, OSC 7 in v1; OSC 133 marks in v2                                           | tmux and terminals use OSC 7 for "new pane in the same dir"         |

Editor decision in detail [M: release build, `opt-level = "z"`, LTO, strip; one loop "read line, print it"]:

| Variant                        | Stripped size | Crates in tree | Startup | Notes                                                |
| ------------------------------ | ------------- | -------------- | ------- | ---------------------------------------------------- |
| std only                       | 289 KiB       | 1              | 1.09 ms | baseline                                             |
| crossterm 0.29.0               | 372 KiB       | 32             | 1.10 ms | already in `Cargo.lock` (ratatui)                    |
| rustyline 19.0.0 (no defaults) | 466 KiB       | 11             | 1.10 ms | own nix version; simple completion UI; blocking loop |
| reedline 0.53.0 (no defaults)  | 680 KiB       | 49             | 1.11 ms | menus, hinter, validator; blocking loop              |

Only compile, size and no-tty startup were measured; the hinters and menus were not run on a tty.

- The deciding point is not size. The async git repaint and async suggestions need an event loop that waits
  on keys **and** on a channel. With an own editor that is one `poll` with a timeout. reedline and rustyline
  block in `read_line`; nushell has no async prompt for this reason [U].
- Scope of the own editor (budget 900 lines): one logical line with soft wrap, emacs keys (move, word,
  Ctrl-A/E/W/U/K/Y/L, one kill slot), history prefix search, hint, one list menu for completion, bracketed
  paste, SIGWINCH, continuation prompt for open quotes and trailing `\`/`&&`/`|` (line by line, no multi-line
  buffer editing). Width from `unicode-width` 0.2.3 (in the lock file).
- Exit rule: the editor sits behind one small trait (`read_line(prompt) -> Event`). If the pty tests still
  show wrap or width faults after the editor milestone, v1 switches to reedline and gives up the async
  repaint. Round 3 fixes the date of that check.

## 3. Job control spike

Scratch crate (not committed), `unsafe_code = "forbid"`, deps `nix 0.31` + `signal-hook`, ~120 lines,
377 KiB stripped. Driven through a pty by a script (35 steps).

Method [S]:

1. Shell signal handlers through `signal_hook::flag::register` for SIGINT, SIGTSTP, SIGTTIN, SIGTTOU, SIGQUIT.
   They are handlers, not `SIG_IGN`, so `exec` resets them: children start with default dispositions.
2. Each pipeline: `Command::process_group(0)` for the first stage, `process_group(<first pid>)` for the rest;
   pipes by `Stdio::from(ChildStdout)`. No `fork`, no `pre_exec`.
3. Terminal hand-over: `tcsetpgrp(stdin, pgid)` with SIGTTOU blocked by `pthread_sigmask` **only around the
   call** (and around `tcsetattr`). Children are spawned outside that window, so they inherit an empty mask.
4. Race of round 1 (child touches the tty before the parent's `tcsetpgrp`): after the hand-over the shell
   sends `killpg(pgid, SIGCONT)`. A child stopped by SIGTTIN/SIGTTOU continues and its read restarts.
5. Wait: `waitpid(-pgid, WUNTRACED)` until every pid is gone or one stops; then take the terminal back, save
   the job's termios, restore the shell's. `fg`: restore the job's termios, hand over, `SIGCONT`, wait again.

Results [S]:

| Case                                                            | Result                                 |
| --------------------------------------------------------------- | -------------------------------------- |
| Child signal state (`grep Sig /proc/self/status`)               | `SigBlk` 0; INT/TSTP/TTIN/TTOU default |
| `sleep 100`, Ctrl-Z → stopped; `jobs`; `fg`; Ctrl-C → SIGINT    | pass, shell alive                      |
| `cat` (reads the tty at once), echo, Ctrl-Z, `fg`, echo, Ctrl-D | pass                                   |
| `cat \| cat`: Ctrl-Z stops the group, `fg`, Ctrl-C kills both   | pass                                   |
| `true \| cat` (leader exits first), `yes \| head -1` (SIGPIPE)  | pass                                   |
| vim: Ctrl-Z, shell usable in cooked mode, `fg`, `:q`            | pass                                   |
| less: Ctrl-Z, `fg`, `q`                                         | pass                                   |
| `sleep 2`, Ctrl-Z, `bg`                                         | pass                                   |
| Ctrl-C at the prompt                                            | shell survives (exit status 0)         |
| All of the above with a forced 200 ms delay before `tcsetpgrp`  | pass (step 4 works)                    |

Findings for the plan:

- A failed spawn in the middle of a pipeline left the terminal with the dead group; the shell then got EIO on
  read. Every error path after the first spawn must take the terminal back (found and fixed in the spike).
- Ctrl-C between `spawn` and `tcsetpgrp` reaches the shell, not the child (window of microseconds). Accepted.
- The child showed SIGXFSZ ignored: inherited from the test driver. The shell passes on what it inherits.
- Not tested: ssh, a child that changes its own process group, nested shells with job control, `&` jobs that
  read the tty, SIGHUP to jobs on terminal close, macOS. The run without step 4 was not made, so "needed" is
  by reasoning; "sufficient" is shown.
- rustix 1.1.6 has the same calls as safe functions (`setpgid`, `tcsetpgrp`, `waitpid` with `UNTRACED`,
  `kill_process_group`): compile check only [M]. nix stays, because it is the direct dependency today.

Decision: approach (a) of round 1 in the refined form above. No sidecar crate, no unsafe.

## 4. Crates, size, home, name

| Need               | Crate (version in `Cargo.lock`)                                | Note                                                           |
| ------------------ | -------------------------------------------------------------- | -------------------------------------------------------------- |
| Terminal, keys     | crossterm 0.29.0                                               | `events` + `bracketed-paste`; no ratatui in the shell          |
| Process, tty, wait | nix 0.31.4 (`signal process term fs`)                          | 0.32.0 is out; move with the workspace, not alone              |
| Signal handlers    | signal-hook 0.3.18                                             | In the lock through crossterm; spike used 0.4, same `flag` API |
| Config             | toml 1.2.3, serde 1.0.x                                        | As in `magic`                                                  |
| Width              | unicode-width 0.2.3                                            | In the lock                                                    |
| Globs              | own (~80 lines: `* ? […]`, no `**`)                            | `glob` 0.3.4 would be a new crate for little                   |
| Not used           | reedline, rustyline, rustix (direct), gix, clap, anyhow, tokio | argv is 3 flags; no runtime, no git library                    |

- Size: crossterm loop 372 KiB [M] + toml/serde + nix/signal-hook + own code → estimate 600-800 KiB; budget
  1 MB. Crate profile: `opt-level = "z"`, `panic = "abort"`, `codegen-units = 1`, strip, per-package override
  where Cargo allows it (round 3 checks what a workspace member can set).
- Home: own crate `crates/msh`, own binary `msh`. Not a `magic` subcommand: a shell start must not load
  tokio/ashpd/age, and a shell panic must stay away from the other tools. No shared library code in v1; the
  shell spawns `magic` for ee/eee. Notes in `crates/msh/AGENTS.md`.
- `magic` integration: `magic init msh` prints a starter `msh.toml` section (aliases `ee`/`eee`/`rr`/`bt` are
  builtins or plain commands, so no glue is needed); `magic doctor` gets a line for `msh` (on PATH, config
  parses). The shell sets `MAGIC_INIT_V=2`, so the stale-wrapper hint stays silent.
- Release: `magic-release.yml` must put `msh` into the same archives and `magic update` must install both.
  That is a workflow change; round 3 checks if the file is template-owned.
- Name: **`msh`** ("magic shell"). Three letters, free on the usual PATH (the old Minix/BusyBox `msh` is
  gone), fits `magic` + short aliases. Config and state use the name: `magic/msh.toml`, `magic/msh/`.

## 5. Architectures scored

Scale 1-5 (5 = best). Weights: the owner's goal first, then daily use, then cost.

| Criterion (weight)           | A own POSIX-ish | B tiny + fallback | **B+ (chosen)** | C fix zsh | D brush-core | fish |
| ---------------------------- | --------------- | ----------------- | --------------- | --------- | ------------ | ---- |
| Own, small, understood (×3)  | 4               | 5                 | 5               | 1         | 2            | 1    |
| Prompt lag + startup (×2)    | 5               | 5                 | 5               | 3         | 3            | 4    |
| Daily compatibility (×2)     | 4               | 3                 | 4               | 5         | 5            | 4    |
| Effort to v1 (×2)            | 1               | 4                 | 3               | 5         | 3            | 5    |
| Risk, maintenance (×2)       | 2               | 4                 | 4               | 5         | 2            | 5    |
| Size, deps, house rules (×1) | 4               | 5                 | 5               | 5         | 1            | 3    |
| **Sum (max 60)**             | 40              | 52                | **52**          | 44        | 33           | 42   |

- B+ = B plus full job control, native async prompt, cobra completion and the own editor. It ties with plain
  B on the sum and wins on daily use, which is what decides if the shell survives week two.
- C and fish lose only on the first row. With a weight of 1 instead of 3 on "own", C ties with B+ (42 each)
  and has far less risk. That is the honest picture: the choice follows the owner's goal, not the numbers.
- A stays reachable from B+ (parser shape, 2.1). D is out: 0.x dependency tree, no size data, breaks "no new
  crates".

### Recommended architecture (B+)

```text
msh (crates/msh, one binary, no async runtime, 2-3 threads)
  config   msh.toml -> env, path, alias, fn, prompt, complete        (toml + serde)
  parse    line -> AST | Fallback(line)                              (pure)
  expand   alias/fn, $VAR, $(…), ~, globs                            (pure except $(…))
  exec     builtins | pipelines in process groups | `sh -c` fallback (nix, std::process)
  jobs     table, fg/bg, terminal hand-over                          (section 3)
  editor   key loop on crossterm + channel for async results         (own)
  prompt   sync parts + async git counts                             (pure render)
  history  own file; atuin recorder + Ctrl-R when present
  complete paths, commands, git refs, cobra `__complete`
```

### v1 (MVP)

In: everything marked v1 in section 2; `msh -c '<line>'`; pty test harness; budgets of 1.3 in CI.

Cut from v1 (and what covers it):

- Native `if`/`for`/`while`/`case`, arithmetic, here-docs, subshells, parameter operators other than `:-` →
  fallback.
- Builtins/functions inside pipelines, `trap`, `wait`, `disown`, `read`, `echo`/`test` builtins → external
  commands or fallback.
- rc script, `source` of general files, env-diff import → TOML; mise/asdf shims.
- starship, carapace, completions for pnpm/bun/fx/asdf, per-flag completion for non-cobra tools.
- Syntax highlight, vi mode, multi-line buffer editing, kill ring beyond one slot, undo, `**` globs, `{a,b}`.
- Login shell use, macOS support beyond "it compiles" (CI builds it; nothing is verified there).
- tmux helpers (own `magic` change).

### v2 (in order of expected value, each only after two weeks of v1 use)

1. Native `for` and `if` when the fallback counter says they are typed often.
2. `magic` tmux subcommand + completion of session names.
3. `prompt.command` (starship), OSC 133, right prompt.
4. `complete.external` (carapace), clap `COMPLETE=` protocol.
5. `import-env`, builtins in pipelines (run the builtin in a thread writing to the pipe), brace expansion.

## 6. Risks

| Risk                                                         | Mitigation                                                          |
| ------------------------------------------------------------ | ------------------------------------------------------------------- |
| Own editor: wrap, wide characters, resize, odd terminals     | pty tests with fixed sizes; exit rule to reedline (2.3)             |
| Fallback confuses: `cd`/`export` inside a fallback line lost | dim `sh:` marker; warning when a fallback line starts with them     |
| Job control cases not in the spike (ssh, macOS, nested)      | pty tests on Linux; macOS marked unverified; `&` jobs get no tty    |
| Async repaint corrupts the line while typing                 | repaint only replaces the prompt cells; generation counter per line |
| atuin CLI flags change                                       | optional path, one module, errors disable it for the session        |
| Scope creep toward a zsh clone                               | loc and size budgets in CI; v2 items need fallback-counter evidence |
| Second binary in release and `magic update`                  | plan it in round 3 before code; ship `msh` first by `cargo install` |
| Tests run as root in CI/cloud; pty behaviour differs         | pty harness sets its own session; note what is root-only            |
| Owner's real numbers unknown                                 | measurement script first (below)                                    |

## 7. What round 3 must specify

1. Measurement script for the owner's machine: `zsh -i -c exit` (now and after the C repair), `starship
   prompt` time, counts of `for`/`if`/`while`/`[[` and of the omz aliases in the atuin history. Result goes
   into the plan before milestone 1.
2. The grammar as EBNF, the exact fallback rules, and the env subset of `source` with test tables.
3. `msh.toml` schema with a full example translated from the current config (generalized paths).
4. Module list with loc budgets, the `Editor` trait, the channel protocol between threads.
5. pty test harness design (no new crate: nix `openpty` or `script`), the job control test list of section 3
   as CI tests, and the budget tests of 1.3.
6. Milestones with a daily-usable state early: (1) exec + cooked line input + job control, (2) editor +
   history + suggestions, (3) prompt, (4) completion, (5) ee/eee + `magic init msh` + doctor, (6) release.
   The editor exit-rule check is the end of milestone 2.
7. Release and update path for the second binary; if `magic-release.yml` is template-owned, the seed-file
   route.
8. The C repair of the zsh config as a separate one-day task (baseline + fallback shell).
9. Open checks to do on a real machine: Ctrl-Z in ssh, tmux `default-command`, OSC 7 in the owner's terminal,
   kubeconfig with several files, macOS.
