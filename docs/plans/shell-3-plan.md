# shell, round 3: implementation plan

Input: `shell-2-eval.md` (decisions; section numbers below refer to it) and `shell-1-study.md`. Own crate
`crates/msh`, own binary `msh`, interactive only; login shell and `$SHELL` stay zsh. No new crates in
`Cargo.lock`: crossterm 0.29.0, nix 0.31.4, signal-hook 0.3.18, unicode-width 0.2.3, toml 1.2.3, serde 1.0
are all there. Work runs in four waves of at most three parallel sessions on branches `claude/shell-<task>`
(e.g. `claude/shell-t3-parse`), merged into the integration branch; one `feat:` PR to `main` at the end.
No changelog/progress fragment (release-plz writes `CHANGELOG.md`).

## Changes vs round 2

- C1 `[fn]` values may also be `{ sh = "<script>" }`, run as `<fallback> -c '<script>' <name> "$@"`: covers
  the tmux session helper and multi-statement functions without a script on PATH (2.1 said "a script on PATH").
- C2 `panic`, `lto` cannot be set per package (Cargo profile overrides refuse them); msh gets `opt-level = "z"`,
  `codegen-units = 1`, `strip = true` through `[profile.release.package.msh]` in `.cargo/config.toml` (repo
  file; the root `Cargo.toml` is template-owned). `panic = "unwind"`, `lto = "thin"` stay workspace-wide.
- C3 msh also runs non-interactively when stdin is not a tty (reads lines, no editor, no job control): the
  integration tests and `msh < file` use it. No rc script follows from this; config is still TOML only.

## Decisions added here (round 2 was silent)

- D1 One variable space: every variable is in the environment. `X=1` alone sets and exports (no unexported
  shell variables in v1). `VAR=x cmd` applies to `cmd` only; on a builtin it applies for that call and is restored.
- D2 Unquoted `$VAR`, `${…}` are not field-split (zsh behaviour); unquoted `$(…)` output is split on
  space/tab/newline; `"$@"` and `$@` give one field per argument. Empty unquoted expansion = no field.
- D3 A glob with no match is passed literally (bash default, not zsh's error); results sorted bytewise; a
  leading `.` must be matched literally; no `**`, no `{a,b}`.
- D4 Aliases expand at every command position (after start, `;`, `&`, `&&`, `||`, `|`), never in arguments;
  the expanded text's first word may be one more alias (once), then stop. Expansion is textual before parsing,
  so an alias body may use any native syntax; fallback syntax in it makes the line a fallback line.
- D5 A `[fn]` whose body is one simple command or one pipeline can be a pipeline stage (spliced in); any
  other fn or builtin as a stage = error `msh: <name>: not allowed in a pipeline (v1)`, status 2.
- D6 Startup never fails on config: a bad `msh.toml` prints `msh: config: <file>:<line>: <msg>` on stderr and
  the shell starts with defaults (PATH from the inherited environment). `msh --check` exits 1 on the same input.
- D7 Multi-line buffer: Enter on an incomplete buffer (open quote, trailing `\`, `|`, `&&`, `||`, open
  reserved word depth, pending here-doc) inserts a newline and continues with `> ` on the next row; a
  bracketed paste keeps its newlines. The buffer is edited as one text (cursor moves across rows); up/down stay
  history keys. This is the "continuation prompt" of 2.3 without separate reads.
- D8 Editor event loop: blocking `crossterm::event::read` when nothing is pending; while an async result is
  pending (git counts), `event::poll(10 ms)` + `try_recv` on the channel, up to the 200 ms timeout. No input
  thread (it would steal tty input from foreground jobs).
- D9 Pipes are `std::io::pipe()` pairs (stable since Rust 1.87); `2>&1` clones the stdout writer. msh owns
  exactly one copy of each end and drops it after spawning, so EOF/SIGPIPE behave.
- D10 Exit with stopped jobs: first `exit`/Ctrl-D prints `msh: there are stopped jobs`, the second exits. On
  exit and on SIGHUP: `killpg(pgid, SIGHUP)` then `SIGCONT` for every job.

## Layout

`crates/msh/` (workspace member through the `crates/*` glob):

```text
Cargo.toml     name msh, version 0.1.0, edition 2024, publish false, [lints] workspace = true
package.json   @boringdevtools/msh, scripts as crates/magic with -p msh (below)
turbo.json     copy of crates/magic/turbo.json with outputs $TURBO_ROOT$/target/release/msh
AGENTS.md      crate notes (this plan's layout, test commands, budgets, unverified list)
msh.example.toml  the config example below; unit-tested to parse
src/  tests/it/main.rs (mod script, pty, jobs, editor, budget)
```

`package.json` scripts: `build` = `cargo build --release -p msh`, `lint` = `cargo clippy -p msh --all-targets
-- -D warnings`, `format:check` = `cargo fmt -p msh --check`, `typecheck` = `cargo check -p msh
--all-targets`, `test` = `cargo nextest run -p msh`. Never `--workspace`.

Dependencies: `crossterm = "0.29"` (default features: `events`, `bracketed-paste`), `nix = { version = "0.31",
features = ["signal", "process", "term", "fs", "hostname"] }`, `signal-hook = "0.3"`, `unicode-width = "0.2"`,
`toml = "1.2.3"`, `serde = { version = "1.0.229", features = ["derive"] }`. Dev: `tempfile = "3"`. No clap
(argv is four flags), no anyhow (own `Error` enum with `Display`).

Modules, loc budget (code without tests, sum 3,500 = the 1.3 budget), pure/IO:

| File                  | Loc | Kind | Content                                                                                            |
| --------------------- | --- | ---- | -------------------------------------------------------------------------------------------------- |
| `main.rs`             | 80  | IO   | argv (`-c`, `--check`, `--stats`, `--version`, `-h`), mode select, startup order                   |
| `config.rs`           | 170 | both | serde `Config`; pure `apply_env(&Config, env) -> Vec<(K, V)>`, `path_list(...)`; IO load           |
| `ast.rs`              | 60  | pure | `List`, `AndOr`, `Pipeline`, `Command`, `Word`, `Part`, `Redirect`, `Line { Native, Fallback }`    |
| `lex.rs`              | 180 | pure | bytes → tokens with spans; quote state; used by parser, completion and `incomplete`                |
| `parse.rs`            | 220 | pure | recursive descent over tokens → `Line`; `incomplete(text) -> bool`                                 |
| `fallback.rs`         | 110 | pure | `reason(tokens) -> Option<Reason>`; reserved-word depth and here-doc tracking                      |
| `expand.rs`           | 220 | both | alias text expansion, params, `~`, fields, globs; `$(…)` through a callback (`&mut dyn Subst`)     |
| `glob.rs`             | 70  | pure | `matches(pat, name)`, `expand(pat, read_dir)` with an injectable dir reader                        |
| `exec.rs`             | 280 | IO   | redirects, pipelines in process groups, fn calls, fallback child, `$(…)` capture                   |
| `jobs.rs`             | 220 | IO   | job table, foreground wait, `fg`/`bg`, terminal hand-over, termios save/restore, tty grab at start |
| `builtins.rs`         | 160 | IO   | `cd exit export unset alias source jobs fg bg ee eee`                                              |
| `envsrc.rs`           | 90  | pure | `parse(text) -> Result<Vec<EnvOp>, (line, msg)>` for `source` and ee/eee output                    |
| `editor/mod.rs`       | 200 | IO   | `LineReader` impl: raw mode guard, event loop (D8), paste, resize                                  |
| `editor/buffer.rs`    | 220 | pure | text + cursor (byte index on char boundary), key → `Action`, kill slot                             |
| `editor/render.rs`    | 210 | pure | `layout(prompt, text, hint, menu, width) -> Frame`; `paint(&Frame, &Frame) -> String` (diff)       |
| `editor/menu.rs`      | 100 | pure | completion list state: rows ≤ 10, select, scroll, common prefix                                    |
| `editor/search.rs`    | 100 | pure | own Ctrl-R incremental search over history                                                         |
| `history.rs`          | 100 | both | pure `prefix_iter`, `suggest`, escape/unescape; IO load (thread), append, trim                     |
| `prompt/mod.rs`       | 110 | pure | `render(&PromptState, &PromptCfg, width) -> PromptText { lines, width_last }`                      |
| `prompt/git.rs`       | 110 | both | pure `head(text)`, `parse_porcelain_v2(out) -> GitCounts`; IO find `.git`, async worker            |
| `prompt/ctx.rs`       | 80  | both | pure k8s/gcloud/node file parsers; IO mtime cache                                                  |
| `complete/mod.rs`     | 120 | pure | `context(text, cursor) -> Ctx`, merge, quote candidates                                            |
| `complete/sources.rs` | 90  | IO   | paths, PATH scan (thread), git refs/subcommands                                                    |
| `complete/cobra.rs`   | 60  | both | pure `argv`, `parse(out) -> (Vec<Cand>, Directive)`; IO run with 500 ms timeout                    |
| `atuin.rs`            | 70  | IO   | recorder thread (`history start`/`end`), Ctrl-R `search -i`                                        |
| `stats.rs`, `term.rs` | 70  | both | fallback counters file; OSC 7, title, raw-mode guard                                               |

`loc` = lines of `src/**/*.rs` before the first `#[cfg(test)]` of each file, without blank and `//` lines
(`scripts/msh-budget.sh`). CI fails above 3,800: the margin exists because the table has no slack for error
paths; crossing 3,500 needs one line of reason in `crates/msh/AGENTS.md`.

### Types and signatures (fixed in T0, stubbed `unimplemented!()` until their task)

```rust
// ast.rs
pub enum Line { Native(List), Fallback { text: String, reason: Reason }, Empty }
pub struct List(pub Vec<(AndOr, Sep)>);            // Sep::{Seq, Bg}
pub struct AndOr { pub first: Pipeline, pub rest: Vec<(Op, Pipeline)> } // Op::{And, Or}
pub struct Pipeline(pub Vec<Command>);
pub struct Command { pub assigns: Vec<(String, Word)>, pub words: Vec<Word>, pub redirs: Vec<Redirect> }
pub struct Word(pub Vec<Part>);
pub enum Part { Lit(String), Quoted(String) /* single */, Dq(Vec<Part>), Var(String),
                VarDefault(String, Word), Special(char) /* ? # @ $ 0-9 */, Subst(List), Tilde, Glob(String) }
pub enum Redirect { Out(Word), Append(Word), In(Word), Err(Word), ErrAppend(Word), ErrToOut }
// parse.rs
pub fn parse_line(text: &str) -> Result<Line, ParseError>;   // ParseError { pos, msg }
pub fn incomplete(text: &str) -> bool;
// expand.rs
pub trait Subst { fn run(&mut self, list: &List) -> Result<String, Error>; }
pub fn alias_text(line: &str, aliases: &BTreeMap<String, String>) -> Cow<'_, str>;
pub fn words(ws: &[Word], sh: &Vars, sub: &mut dyn Subst) -> Result<Vec<String>, Error>;
// editor/mod.rs
pub trait LineReader { fn read_line(&mut self, cx: &mut ReadCx<'_>) -> io::Result<Read>; }
pub enum Read { Line(String), Eof, Interrupted }
pub struct ReadCx<'a> { pub prompt: &'a dyn Fn(u16) -> PromptText, pub history: &'a History,
                        pub complete: &'a mut dyn Complete, pub rx: &'a Receiver<Msg>, pub gen: u64 }
pub trait Complete { fn complete(&mut self, text: &str, cursor: usize) -> Candidates; }
pub enum Msg { Git { gen: u64, counts: GitCounts }, Commands(Arc<Vec<String>>) }
```

Threads: main (editor + exec), git worker (one request per prompt, newest wins, answers with the prompt's
`gen`), PATH scanner (once at start, again after `export PATH=`), history loader (once), atuin recorder
(when enabled). All talk to main through one `mpsc::Receiver<Msg>`; history load joins on first use.

## Grammar (native)

```text
line      = ws* [ list ] ws* [ "#" any* ] ;
list      = and_or { ( ";" | "&" ) and_or } [ ";" | "&" ] ;
and_or    = pipeline { ( "&&" | "||" ) nl* pipeline } ;
pipeline  = command { "|" nl* command } ;
command   = { assign } ( word { word | redirect } | redirect* ) ;   (at least one assign or word)
assign    = NAME "=" [ word ] ;                 only before the first word; NAME = [A-Za-z_][A-Za-z0-9_]*
redirect  = ( ">" | ">>" | "<" | "2>" | "2>>" ) word | "2>&1" ;
word      = part { part } ;                     ends at unquoted space, tab, newline, ; & | < > #(at start)
part      = bare | "'" any* "'" | '"' { dq_char | param | cmdsub | "\" any } '"' | "\" any
          | param | cmdsub | "~" (word start, or after "=" in assign) | "*" | "?" | "[" class "]" ;
param     = "$" NAME | "${" NAME "}" | "${" NAME ":-" word_in_brace "}" | "$" ( "?" | "#" | "@" | "$" | DIGIT ) ;
cmdsub    = "$(" list ")" ;
nl        = newline ;  "\" newline = nothing (line join)
```

### Fallback rules (whole line goes to `fallback -c '<line>'`, `fallback` default `sh`)

Checked on tokens outside quotes, after alias expansion. Reason names go to the stats file.

| Trigger                                                                                             | Reason       | Example input                      |
| --------------------------------------------------------------------------------------------------- | ------------ | ---------------------------------- |
| First word of a command is `if then elif else fi case esac for select while until do done function` | `keyword`    | `for f in *.md; do wc -l $f; done` |
| `{` or `}` or `[[` or `!` as a command word; `name()` (word ending in `()`)                         | `group`      | `[[ -f x ]] && echo y`             |
| `(` at command position (subshell), `((`                                                            | `subshell`   | `(cd /tmp && ls)`                  |
| `<<`, `<<-`, `<<<`                                                                                  | `heredoc`    | `cat <<EOF`                        |
| `$((`, backquote                                                                                    | `arith`      | ``echo `date` $((1+2))``           |
| `${` with anything but `NAME}` or `NAME:-…}`                                                        | `param`      | `echo ${x#*/} ${#x} ${x:+y}`       |
| `<(`, `>(`, `&>`, `>&`, a digit other than `2` before `>`/`<`, `\|&`, `a=(`                         | `redirect`   | `echo hi >&2`                      |
| First word `set shift local return trap read eval exec wait export -f`                              | `sh-builtin` | `set -e`                           |

- `incomplete` counts openers (`if case for select while until {` at command position, `(`) against closers
  (`fi esac done }`, `)`) and waits for a here-doc delimiter line (`<<-` strips leading tabs).
- A fallback line whose first word is `cd`, `export`, `unset`, `source` or `.` prints
  `msh: note: env changes in an sh line are lost` before running.
- Display: dim `sh:` on its own line before the child runs (stderr), only when stderr is a tty.
- Parse errors in native syntax (e.g. `a &&` at end of a complete buffer, `| x`) are errors, not fallback:
  `msh: parse error at <col>: <msg>`, status 2.

### `source` env subset (`envsrc.rs`)

Applied for `source <file>`, `. <file>`, and the stdout of ee/eee. The whole text is parsed first; any line
outside the subset = `msh: source: <name>:<line>: not supported in msh: <first word>`, nothing applied,
status 1.

| Line                                     | Effect                                                                       |
| ---------------------------------------- | ---------------------------------------------------------------------------- |
| blank, `# …`                             | none                                                                         |
| `export K=W`, `K=W`, `export K` (exists) | set (D1); `W` = one native word: quotes, `$VAR`, `${VAR:-x}`, `~`; no `$(…)` |
| `unset K…`                               | remove                                                                       |
| `cd W`                                   | builtin `cd`                                                                 |
| `alias a=W`                              | session alias                                                                |
| `source W`, `. W`                        | nested, depth ≤ 4                                                            |

Cases: `export A='x y'` → `A=x y`; `export B="q'q"` → `B=q'q`; `source '/h/my envs/a'\''b'` → file
`/h/my envs/a'b`; `export C=$(id)` → error, nothing applied; `export D=~/x` → `$HOME/x`; `export E="$HOME/y"`;
the stale-wrapper line of `magic env` (`echo '…' >&2; false`) → error (cannot happen: msh exports
`MAGIC_INIT_V=2`).

## CLI and runtime

```text
msh                          interactive when stdin and stderr are ttys, else read lines from stdin (C3)
msh -c '<line>' [name args…] run one line ($0 = name, $1… = args), exit with its status
msh --check                  load msh.toml, parse every alias and fn body; errors on stderr; exit 0 | 1
msh --stats                  lines, fallback lines, rate, top 5 reasons from the stats file
msh --version | -h
```

- Files: config `$XDG_CONFIG_HOME/magic/msh.toml` (`MSH_CONFIG` overrides, tests); state
  `$XDG_STATE_HOME/magic/msh/{history,stats}`; `XDG_*` unset = `~/.config`, `~/.local/state`.
- Env set by msh: `MAGIC_INIT_V=2`, `SHLVL+1`, `PWD`, `OLDPWD`, `MSH_VERSION`; `$SHELL` untouched.
  Test switches: `MSH_EXIT_AT_PROMPT=1` (exit 0 right after the first prompt is flushed), `MSH_NO_ATUIN=1`.
- Startup order (interactive): read env → load config (D6) → apply `[env]` then `path` → grab the tty
  (while `tcgetpgrp(0) != getpgrp()` send `SIGTTIN` to own group, before handlers exist) → `setpgid(0, 0)`
  (EPERM ignored) → `tcsetpgrp(0, self)` → signal-hook flags for INT, TSTP, TTIN, TTOU, QUIT, HUP → start
  threads → first prompt. Nothing on this path spawns a process.
- Exit status: last command; 127 not found (`msh: command not found: x`), 126 not executable, 128+N on
  signal N (prints a newline on SIGINT), 2 usage/parse error.
- `ee args`: `exec`/`decrypt` as first arg → run `magic env args` as a normal foreground job. Else run
  `MAGIC_EE_WRAP=2 magic env args` as a foreground job (own group, tty handed over: the picker and passphrase
  prompt use /dev/tty) with stdout piped; exit 0 → apply stdout with `envsrc`; non-zero → apply nothing,
  return its status. `eee args`: `magic repo args`, same rule (output is `cd '<dir>'` or nothing). POSIX
  quoting: msh does not set `MAGIC_SHELL`.

## Config schema (`msh.toml`)

| Key                       | Type            | Default              | Rule                                                               |
| ------------------------- | --------------- | -------------------- | ------------------------------------------------------------------ |
| `fallback`                | string          | `"sh"`               | a command name on PATH (`sh`, `bash`); also runs `{ sh = … }` fns  |
| `path`                    | array of string | `[]`                 | `~`/`$VAR` expanded; prepended in order; missing skipped; dedup    |
| `[env]`                   | table           | `{}`                 | `~`, `$VAR`, `${VAR:-x}`; refs to other `[env]` keys resolve first |
| `[alias]`                 | table           | `{}`                 | name `[A-Za-z0-9_.@%+-]+` (`..` allowed); body native text         |
| `[fn]`                    | table           | `{}`                 | body = native line, or `{ sh = "<script>" }` (C1)                  |
| `[prompt]`                | table           |                      | below                                                              |
| `prompt.parts`            | array           | all, order below     | `dir git node k8s gcloud duration user`                            |
| `prompt.symbol`           | string          | `"❯ "`               | second line; green on status 0, red otherwise                      |
| `prompt.dir_parts`        | int             | 4                    | last N path parts, `~` for `$HOME`                                 |
| `prompt.hide_branches`    | array           | `["main", "master"]` | branch hidden, counts still shown                                  |
| `prompt.duration_min_ms`  | int             | 2000                 | duration part only above it                                        |
| `prompt.git_timeout_ms`   | int             | 200                  | async counts dropped after it                                      |
| `prompt.user`             | string          | `"ssh"`              | `always`, `ssh` (only with `SSH_CONNECTION`), `never`              |
| `[prompt.k8s_alias]`      | table           | `{}`                 | context name → shown name                                          |
| `[prompt.style]`          | table           | per part             | part → `red green yellow blue magenta cyan white` + `bold ` prefix |
| `[complete] cobra`        | array           | `[]`                 | tools answering `__complete`                                       |
| `complete.timeout_ms`     | int             | 500                  | external completers                                                |
| `[history] size`, `atuin` | int, string     | 10000, `"auto"`      | `auto` = use atuin when on PATH, `off`                             |
| `[term] title`, `osc7`    | bool            | true, true           |                                                                    |

Unknown keys: warning on start and in `--check` (walk `toml::Table` against the key list), not an error.

Full example (`crates/msh/msh.example.toml`, generalized from the current zsh config):

```toml
# $XDG_CONFIG_HOME/magic/msh.toml
fallback = "bash"
path = [
  "~/.local/bin",
  "~/.cargo/bin",
  "~/.local/share/mise/shims", # node, python: shims only, no activate hook
  "~/.bun/bin",
  "~/.fly/bin",
  "~/.krew/bin",
  "~/go/bin",
]

[env]
EDITOR = "nvim"
VISUAL = "$EDITOR"
PAGER = "less"
LESS = "-R"
GOPATH = "~/go"
BUN_INSTALL = "~/.bun"
KUBE_EDITOR = "$EDITOR"
USE_GKE_GCLOUD_AUTH_PLUGIN = "True"

[alias]
ll = "ls -lah"
la = "ls -A"
".." = "cd .."
"..." = "cd ../.."
k = "kubectl"
# oh-my-zsh git plugin: only the ones the bench script counted as used
g = "git"
gst = "git status"
gco = "git checkout"
gcb = "git checkout -b"
gd = "git diff"
gl = "git pull"
gp = "git push"
gpsup = "git push --set-upstream origin $(git branch --show-current)"
glog = "git log --oneline --decorate --graph"
# from `magic init msh` (ee and eee are builtins)
rr = "magic run"
bt = "magic term"
pp = "magic power"
ap = "magic apps"
bk = "magic backup"
sy = "magic sync"
slk = "magic slack"
tch = "magic teach"

[fn]
gcaa = 'git add -A && git commit -m "${1:-wip}"'
mkcd = 'mkdir -p "$1" && cd "$1"'
# tmux: attach or create one session in a dir
t = 'tmux new-session -A -s "$1" -c "${2:-$PWD}"'
# tmux: sessions from "name:dir1[:dir2…]" lines, one window per dir (v2: a magic subcommand)
tp = { sh = '''
f="${XDG_CONFIG_HOME:-$HOME/.config}/tmux-sessions"
line=$(grep "^$1:" "$f") || { echo "tp: no session '$1' in $f" >&2; exit 1; }
name=${line%%:*}; rest=${line#*:}; first=${rest%%:*}
if ! tmux has-session -t "=$name" 2>/dev/null; then
  tmux new-session -d -s "$name" -c "$first"
  IFS=:; for d in ${rest#*:}; do [ "$d" = "$first" ] || tmux new-window -t "$name" -c "$d"; done
fi
if [ -n "$TMUX" ]; then tmux switch-client -t "$name"; else tmux attach -t "$name"; fi
''' }

[prompt]
parts = ["dir", "git", "node", "k8s", "gcloud", "duration", "user"]
dir_parts = 4
hide_branches = ["main", "master"]
duration_min_ms = 2000

[prompt.k8s_alias]
"gke_example-project_europe-west1_prod" = "prod"
"kind-dev" = "dev"

[prompt.style]
k8s = "bold red"
git = "magenta"

[complete]
cobra = ["kubectl", "helm", "gh", "flyctl"]

[history]
atuin = "auto"
```

`gpsup`: alias body is substituted text, so `$(…)` runs when the line runs. `gcaa "fix x"` binds `$1`;
`gcaa | cat` is refused (D5: the body is an and-or list). tmux in tmux: `default-command "exec msh"` in
`tmux.conf`; `tmux new-window 'msh -c "<cmd>"'` works through `-c`.

## `magic init msh` (crates/magic, T2)

msh needs no eval glue: ee/eee are builtins and msh exports `MAGIC_INIT_V=2`. `magic init msh` prints the
alias block for `msh.toml`, byte for byte:

```text
# magic init msh: merge into $XDG_CONFIG_HOME/magic/msh.toml (msh reads TOML; nothing to eval).
# ee and eee are msh builtins; msh exports MAGIC_INIT_V=2 itself.
[alias]
rr = "magic run"
bt = "magic term"
pp = "magic power"
ap = "magic apps"
bk = "magic backup"
sy = "magic sync"
slk = "magic slack"
tch = "magic teach"
```

Changes in `crates/magic`:

- `cmd/init.rs`: `const MSH`, arm `"msh" => MSH`, error text `unknown shell '<x>' (use bash, zsh, fish, msh)`.
  Tests: the text parses as TOML; its `[alias]` table equals the `alias x='y'` lines of `BASH` (parsed in the
  test, so a new alias cannot be added to one and forgotten in the other); no `ee`/`eee` key; `shells` loop
  unchanged for the eval tests (msh is not a `-c` shell for them).
- `main.rs`: `/// print shell integration (bash, zsh, fish, msh)`.
- `cmd/doctor.rs`: pure `msh_lines(path: Option<&Path>, version: Option<&str>, check: Result<(), String>,
  cfg: Option<&str>) -> Vec<(Status, String, String)>`; section only when `msh` is on PATH: ok
  `msh <version>`; warn with the first `msh --check` stderr line (fix: `msh --check`); warn when the config
  has no `rr` alias (fix: `magic init msh >> $XDG_CONFIG_HOME/magic/msh.toml`, then merge).
- `cmd/update.rs`: `extract_binary(targz)` → `extract_named(targz, name) -> Result<Option<Vec<u8>>>`
  (`magic` required, `msh` optional); `replace_binary` names its temp file after the target
  (`.msh.new.<pid>`); after `magic` is replaced, `msh` is written beside it when the archive has one. Renaming
  over a running shell binary is safe on Unix.
- `.github/workflows/magic-release.yml` (repo file, not in `.splice/lock.toml`): build `-p magic -p msh`
  (cargo and cross); `cp target/<t>/release/msh "$name/"`. `site/public/install.sh`: copy `msh` when the
  archive has it; `--uninstall` removes it. No shell rc change for msh.
- `release-plz.toml`: add `[[package]] name = "msh"` with `release = false` (no own tag: the workspace
  `git_tag_name = "v{{ version }}"` would collide with magic's tags), and `changelog_include = ["msh"]` on
  the `magic` package so `feat:`/`fix:` commits under `crates/msh` reach magic's changelog. Whether
  `changelog_include` also triggers a magic release for msh-only commits is [U]: if not, msh ships with the
  next magic release (it is built from the same tag).

## Test harness

- Unit tests beside pure files (`#[cfg(test)] mod tests`), tables of input → expected.
- `tests/it/script.rs`: run `msh` with piped stdin or `-c`, env `HOME`, `XDG_*`, `MSH_CONFIG`, `MSH_NO_ATUIN=1`
  in a tempdir; assert stdout, stderr, status.
- `tests/it/pty.rs` (no new crate, no unsafe): `nix::pty::openpty(Some(&Winsize))`, child =
  `setsid -c <msh>` (util-linux; makes the pty slave its controlling tty) with stdio = slave clones; a
  reader thread appends master output to `Arc<Mutex<Vec<u8>>>`. API: `Pty::spawn(args, env, rows, cols)`,
  `send(&[u8])`, `expect(&str, Duration) -> Result<Duration, String>` (returns time to match),
  `resize(rows, cols)` (= `stty -F <ptsname> rows R cols C`, the kernel sends SIGWINCH), `screen()` (bytes
  through `vt::Screen`), `wait() -> ExitStatus`. Skips with a note when `setsid` lacks `-c`.
- `tests/it/vt.rs` (~120 lines, test code; `src/editor/render.rs` tests include it with
  `#[path = "../../tests/it/vt.rs"] mod vt;` so there is one copy): CR, LF, BS, CUU/CUD/CUF/CUB, CHA, CUP,
  EL, ED, SGR ignored, wide chars by unicode-width, autowrap at the right margin. Rendering tests compare
  `Screen::rows()` to expected text.
- Tests run as root here and in CI; nothing depends on permissions.

## Tasks

| Id  | Task                                          | Model  | Deps           | Wave |
| --- | --------------------------------------------- | ------ | -------------- | ---- |
| T0  | crate skeleton, types, stubs, pty harness     | sonnet | -              | 1    |
| T1  | owner measurement script                      | sonnet | -              | 1    |
| T2  | magic side: init msh, doctor, update, release | sonnet | -              | 1    |
| T3  | lexer, parser, fallback, `incomplete`         | opus   | T0             | 2    |
| T4  | config, expand, glob, envsrc                  | sonnet | T0             | 2    |
| T5  | exec, jobs, builtins, cooked REPL             | opus   | T0             | 2    |
| T6  | line editor, history, Ctrl-R                  | opus   | T3, T5         | 3    |
| T7  | prompt: sync parts, git worker                | sonnet | T4             | 3    |
| T8  | completion                                    | sonnet | T3, T4         | 3    |
| T9  | wiring, ee/eee, atuin, stats, OSC 7           | opus   | T2, T6, T7, T8 | 4    |
| T10 | budgets, CI, docs                             | sonnet | T6, T7, T8     | 4    |

Merge rule per wave: each task merges into the integration branch when its own tests pass; the last task of a
wave to merge runs `cargo nextest run -p msh` and `cargo clippy -p msh --all-targets -- -D warnings` on the
merged tree and fixes wiring breaks (tests stay owned by their task). Acceptance for every task:
`cargo nextest run -p msh` (and `-p magic` for T2), clippy clean, `cargo fmt -p msh --check`.

### Wave 1

**T0 skeleton** (sonnet). Files: `crates/msh/{Cargo.toml,package.json,turbo.json,AGENTS.md}`, `src/*.rs`
with every module of the layout, the types and signatures above (bodies `unimplemented!()`), `main.rs` argv
parsing complete, `tests/it/{main.rs,pty.rs,vt.rs}`, `.cargo/config.toml` (`[profile.release.package.msh]`
of C2), `Cargo.lock`. Tests first: argv table (`-c x` → `Mode::Command`, `--check`, `--stats`, `--version`,
`-h`, unknown flag → exit 2 with usage on stderr, `-c` without arg → 2); pty harness self-test with
`/bin/cat` (send `hi\r`, expect `hi`), resize seen by `stty size` → `10 40`; `vt::Screen` table (autowrap at
col 80, `\x1b[2K`, CUP, a wide char at the last column wraps). Done: `cargo nextest run -p msh` green;
`cargo build --release -p msh && ls -l target/release/msh` shows a stripped binary (check `file` says
`stripped`; if the `strip` override is refused, note it in AGENTS.md and let T10 strip a copy);
`pnpm --filter @boringdevtools/msh test` runs through turbo; `cargo tree -p msh --prefix none | sort -u`
adds no name missing from `Cargo.lock` before the change; `node scripts/licenses.mjs` shows no diff.

**T1 measurement script** (sonnet). File: `scripts/shell-bench.sh` (seed-style, POSIX sh, no network).
Measures with `hyperfine` when present (`--warmup 3 --runs 30`), else a loop of 30 runs with
`date +%s%N`: `zsh -i -c exit`; `script -qec 'zsh -i' /dev/null` with `exit` piped (first prompt path);
`msh` with `MSH_EXIT_AT_PROMPT=1` through the same `script` call (skipped when msh is absent);
`STARSHIP_SHELL=zsh starship prompt` (skipped when absent); from `atuin history list --cmd-only` (or
`$HISTFILE` when atuin is absent): counts of lines starting with `for`, `if`, `while`, `case`, `[[`, and
containing `<<`, `$((`; the 30 most used first words that are zsh aliases (`zsh -ic alias` list). Output:
one `name<TAB>median_ms<TAB>p90_ms` or `name<TAB>count` line each. Tests first: `sh -n`, `shellcheck` when
present; run with a fake `PATH` holding stub `zsh`, `atuin` (fixed history of 10 lines) and no hyperfine →
expected counts (`for 2`, `if 1`, `gst 3`). Done: `bash scripts/shell-bench.sh` prints all lines on this
machine with the missing tools reported as `skipped`. The owner runs it before wave 2 and pastes the output
into `crates/msh/AGENTS.md` ("Baseline").

**T2 magic side** (sonnet). Files: `crates/magic/src/cmd/{init,doctor,update}.rs`, `crates/magic/src/main.rs`
(one doc line), `.github/workflows/magic-release.yml`, `site/public/install.sh`, `release-plz.toml`. Tests
first: `init::tests::msh_matches_bash_aliases` (above); `init::tests::shells` error text; `doctor` table for
`msh_lines` (absent → no lines; check ok + `rr` present → one ok line; `--check` error → warn with that
text; no `rr` → warn with the `magic init msh` fix); `update` with `make_targz` holding `magic` + `msh` →
both `Some`; only `magic` → msh `None`; neither → error. Done: `cargo run -q -p magic -- init msh | diff -
<expected block>` empty; `cargo nextest run -p magic`; `bash -n site/public/install.sh`; `actionlint` when
present.

### Wave 2

**T3 lexer, parser, fallback** (opus). Files: `lex.rs`, `parse.rs`, `fallback.rs`, `ast.rs` (only `Debug`/
`PartialEq` derives added). Tests first (each `input → expected`):

| Input                               | Expected                                                                   |
| ----------------------------------- | -------------------------------------------------------------------------- |
| `ls -la`                            | one command, words `ls`, `-la`                                             |
| `a \| b && c \|\| d; e &`           | `AndOr[ P[a,b] && P[c] \|\| P[d] ]; Seq`, `AndOr[P[e]]; Bg`                |
| `FOO=1 BAR="x y" cmd arg`           | assigns `FOO`, `BAR` (Dq), words `cmd`, `arg`                              |
| `FOO=1`                             | assigns only                                                               |
| `cmd > out 2>&1 < in 2>> log`       | redirs `Out(out)`, `ErrToOut`, `In(in)`, `ErrAppend(log)`                  |
| `echo 'a b' "c $X ${Y:-d e}" \$Z`   | `Quoted(a b)`, `Dq[Lit(c ), Var X, Lit( ), VarDefault(Y, d e)]`, `Lit($Z)` |
| `echo $(git branch --show-current)` | `Subst(List[git branch --show-current])`                                   |
| `echo "$(a "b c")"`                 | nested quotes inside subst inside dq                                       |
| `echo ~ ~/x a~b`                    | `Tilde`, `Tilde Lit(/x)`, `Lit(a~b)`                                       |
| `ls *.rs src/?.rs [ab]*`            | `Glob` parts                                                               |
| `echo a#b # c`                      | words `echo`, `a#b`; comment dropped                                       |
| `echo $? $# $@ $1 $$`               | `Special` parts                                                            |
| `a \|`                              | `incomplete = true`                                                        |
| `echo "open`                        | `incomplete = true`                                                        |
| `for f in *; do` / `…; done`        | true / false; `Fallback(keyword)`                                          |
| `cat <<EOF\nx\nEOF`                 | `Fallback(heredoc)`, complete; without the last line incomplete            |
| every row of the fallback table     | `Fallback(<reason>)`                                                       |
| `echo hi >&2`                       | `Fallback(redirect)`                                                       |
| `echo "if"`, `echo for`             | native (keyword not at command position)                                   |
| `\| x`, `a ;; b`, `a && && b`       | `ParseError` with column                                                   |

Property-style test: 200 generated native lines (fixed seed, own tiny LCG) → `parse_line` never panics;
`lex` spans cover the input. Done: `cargo nextest run -p msh -E 'test(/parse|lex|fallback/)'` green; the 20
rows above pass.

**T4 config, expand, glob, envsrc** (sonnet). Files: `config.rs`, `expand.rs`, `glob.rs`, `envsrc.rs`,
`msh.example.toml`. Tests first:

- config: the example parses; `path` with `~/.local/bin` (exists in tempdir), `~/missing` (skipped),
  duplicate entry → PATH = `<home>/.local/bin:<old PATH>` once; `[env]` `B = "$A-x"`, `A = "1"` → `B=1-x`
  (any order: `toml` keeps tables sorted and `preserve_order` would change magic's iteration too);
  `A = "$B"`, `B = "$A"` → cycle error naming both; `C = "${UNSET:-d}"` → `d`; unknown key `prmpt` → one warning naming it; bad TOML → `Err` with line
  number (D6); `[fn] x = { sh = "..." }` and `x = "..."` both load; alias name `a b` rejected.
- alias (D4): `gst` → `git status`; `gst -s && gst` → both expanded, `-s` kept; `echo gst` unchanged;
  `l = "ll"`, `ll = "ls -l"` → `l` gives `ls -l`; `a = "a -x"` → `a -x` (no loop); `'gst'` quoted → not
  expanded.
- expand (D2): `$X` with `X="a b"` → one field `a b`; `$(printf 'a b\nc')` (via a fake `Subst`) → `a`, `b`,
  `c`; `"$(…)"` → one field; `"$@"` with args `x`, `y z` → two fields; `$EMPTY` → no field, `"$EMPTY"` → one
  empty field; `${1:-def}` with no args → `def`; `~` → `$HOME`; `$?` → last status.
- glob (D3): `*.rs` in a tempdir with `a.rs b.rs .h.rs` → `a.rs b.rs`; `.*.rs` → `.h.rs`; `[ab].rs`;
  `?.rs`; `x*` no match → `x*`; `src/*.rs` across one dir level; `"*.rs"` quoted → literal.
- envsrc: every row of the subset table and the cases below it.

Done: `cargo nextest run -p msh -E 'test(/config|expand|glob|envsrc/)'`; `cargo run -q -p msh -- --check`
with `MSH_CONFIG=crates/msh/msh.example.toml` exits 0 (after T5 wires `--check`; before that, the unit test
on the example).

**T5 exec, jobs, builtins, cooked REPL** (opus). Files: `exec.rs`, `jobs.rs`, `builtins.rs`, `main.rs`
(REPL with a `CookedReader: LineReader` that reads one line from stdin in cooked mode, used until T6),
`tests/it/{script.rs,jobs.rs}`. Tests first, `tests/it/script.rs` (piped stdin or `-c`):

| Input                                            | Expected                                                     |
| ------------------------------------------------ | ------------------------------------------------------------ |
| `echo a \| tr a b`                               | stdout `b`                                                   |
| `false \|\| echo y; true && echo z`              | `y`, `z`                                                     |
| `sh -c 'exit 3'; echo $?`                        | `3`                                                          |
| `echo x > f; echo y >> f; cat < f`               | `x`, `y`                                                     |
| `ls /nope 2>&1 \| wc -l`                         | `1`                                                          |
| `ls /nope 2> e; cat e`                           | the error text                                               |
| `X=1 sh -c 'echo $X'; echo "[$X]"`               | `1`, `[]`                                                    |
| `export Y=2; sh -c 'echo $Y'`; `unset Y`         | `2`; then empty                                              |
| `cd /tmp; pwd; cd -; cd ..`                      | `/tmp`, old dir printed by `cd -`                            |
| `nosuchcmd`                                      | stderr `msh: command not found: nosuchcmd`, status 127       |
| `yes \| head -1`                                 | `y`, no hang, status 0                                       |
| `for i in 1 2; do echo $i; done`                 | `1`, `2` (fallback); stderr no `sh:` marker when not a tty   |
| `msh -c 'echo $0 $1' n a`                        | `n a`                                                        |
| fn `gcaa` with a stub `git` on PATH logging argv | `add -A` then `commit -m wip`; with arg `"x y"`: `-m`, `x y` |
| fn `t` (`tmux …`) with a stub tmux               | argv `new-session -A -s s -c <cwd>`                          |
| `[fn] tp = { sh = … }` stub                      | runs via fallback, `$1` bound                                |
| `gcaa \| cat`                                    | D5 error, status 2                                           |
| `alias x='echo hi'` then `x` on the next line    | `hi` (aliases apply from the next line, as in sh)            |
| `source envfile` (subset)                        | values set; unsupported line → nothing set, status 1         |
| `exit 4`                                         | status 4                                                     |

`tests/it/jobs.rs` (pty, the spike's list of section 3 as CI tests): child signal state via
`grep Sig /proc/self/status` (`SigBlk: 0…0`, `SigIgn` without INT/TSTP/TTIN/TTOU); `sleep 100` Ctrl-Z →
`[1]+ stopped`, `jobs` lists it, `fg`, Ctrl-C → prompt back, `echo $?` = 130; `cat` Ctrl-Z `fg` Ctrl-D;
`cat | cat` Ctrl-Z, `fg`, Ctrl-C kills both (no `cat` left in `ps -o pid= -g <pgid>`); `true | cat`;
`sleep 1 &` → `[1] <pid>`, later `[1]+ done`; `sleep 5`, Ctrl-Z, `bg`, `jobs` shows running; Ctrl-C at the
prompt keeps the shell; failed spawn mid-pipeline (`true | /nonexistent | cat`) → error and the next
command still reads the tty; `vi` (or `less`) Ctrl-Z `fg` `:q` when installed (skip otherwise); D10 exit
with a stopped job. Done: `cargo nextest run -p msh -E 'test(/script|jobs/)'` green on the merged wave-2
tree; the owner can use `msh` in cooked mode (daily-usable milestone 1 of 2.7).

### Wave 3

**T6 editor, history, Ctrl-R** (opus). Files: `editor/*.rs`, `history.rs`, `term.rs` (raw-mode guard),
`main.rs` (tty → `Editor`, else `CookedReader`), `tests/it/editor.rs`. Tests first:

- buffer (pure, key → state): insert `héllo` + Left×2 + `X` → `hélXlo`; Ctrl-A/E; Alt-B/F over `git push
  origin`; Ctrl-W on `a b/c ` → `a `; Ctrl-U, Ctrl-K then Ctrl-Y restores; Ctrl-D on empty → `Eof`; on text
  → delete; Ctrl-C → `Interrupted`; Enter on `echo "x` → newline inserted (D7).
- render (pure, through `vt::Screen`, 20 cols): prompt `❯ ` + 30 chars → 2 rows, cursor at row 1 col 12;
  a CJK char at col 19 moves to the next row; hint shown dim after the cursor, cut at the screen end;
  multi-row buffer with `> ` rows; `paint(prev, next)` for one inserted char emits ≤ 16 bytes; shrinking from
  3 rows to 1 clears the 2 old rows; menu of 12 candidates shows 10 rows + `2 more`.
- history: escape round trip (`a\nb`, `c\\d`); file of 15,000 lines → last 10,000 loaded, file trimmed to
  10,000 on start when > 20,000; consecutive duplicate skipped; leading space not saved; prefix search for
  `gi` over `[git a, ls, git b, git a]` → `git a`, `git b` (newest first, dedup); `suggest("git p")` →
  newest line with that prefix; 10,000-line scan < 1 ms (release, measured in the test, asserted < 5 ms in
  debug).
- search: Ctrl-R `pu` → newest match, Ctrl-R again → older, Enter accepts, Esc keeps the buffer.
- pty (`tests/it/editor.rs`, 24×40): type `echo hi`, Enter → `hi`; Up recalls; suggestion accepted with
  Right; resize to 24×20 mid-line → screen rows match the vt model; bracketed paste of `echo a\necho b` →
  two rows, Enter runs both; Ctrl-L clears; a job run after the editor leaves cooked termios
  (`stty -a | grep -c icanon` = 1).

Done: the above green; **editor exit-rule check (2.3) at the merge of T6, before wave 4 starts**: if any
wrap/width/resize pty test is still red or flaky (3 runs), T9 switches to reedline 0.53 and drops async
repaint (record in `project.md`). The owner uses the T6 build for one day; issues go to T9.

**T7 prompt** (sonnet). Files: `prompt/{mod,git,ctx}.rs`. Tests first:

- `head`: `ref: refs/heads/feat/x\n` → `feat/x`; 40-hex detached → 7 chars; `.git` file `gitdir: ../.git/
  worktrees/w` followed; `main` hidden by `hide_branches`.
- porcelain v2: `# branch.ab +2 -1`, two `1 M.` lines, one `1 .M`, one `u`, two `?` → `⇡2 ⇣1 +2 !1 =1 ?2`
  (staged, modified, conflict, untracked); no upstream → no arrows; empty output → nothing.
- k8s: `KUBECONFIG=a:b`, `current-context` only in `b` → from `b`; alias map; no file → part hidden;
  mtime cache: second call with unchanged mtimes reads no file (counter in the test reader).
- gcloud: `active_config` = `work`, `configurations/config_work` `[core] project = p1` → `p1`; missing → hidden.
- node: `.nvmrc` `v20.11.0` two dirs up → `20.11.0`; `.tool-versions` `nodejs 22.1.0`; `.node-version`;
  none → hidden; recomputed only when cwd changes.
- render: width 40, dir `/home/u/a/b/c/d/e` with `HOME=/home/u` → `…/b/c/d/e`; `$HOME` → `~`; duration
  2,500 ms → `2.5s`, 120 s → `2m0s`, below `duration_min_ms` hidden; `user = "ssh"` without
  `SSH_CONNECTION` hidden; symbol red on status 1; styles produce SGR codes; `parts = []` → symbol only.
- worker: request `gen=3` for a repo made in a tempdir (`git init`, one untracked file) → `Msg::Git { gen: 3,
  … }` with `?1`; a stub `git` that sleeps 1 s → nothing sent after 200 ms, worker still answers the next
  request. Skip with a note when `git` is absent.

Done: tests green; `prompt::render` for a typical state < 50 µs (release, test prints it).

**T8 completion** (sonnet). Files: `complete/{mod,sources,cobra}.rs`. Tests first:

- context: `gi|` → command prefix `gi`; `git ch|` → arg 1 of `git`; `cat src/ma|` → path `src/ma`;
  `ls "my d|` → path inside a quote; `a && b|` → command; `X=1 cm|` → command; cursor in the middle →
  only the text before the cursor counts.
- sources: tempdir with `src/main.rs`, `src/my dir/` → `src/main.rs`, `src/my\ dir/` (dirs end in `/`,
  spaces escaped, quote kept when the user opened one); `~/` expands for listing, result keeps `~`;
  command names from aliases, fns, builtins and a fake PATH scan, deduped and sorted.
- git: arg 1 → static list (`add bisect branch checkout cherry-pick clone commit diff fetch log merge mv pull
  push rebase reset restore revert rm show stash status switch tag worktree`); `git checkout <prefix>` in a
  temp repo with branches `feat/a`, `fix/b` and tag `v1` → refs filtered by prefix; other subcommands →
  paths.
- cobra: `kubectl get po` → argv `kubectl __complete get po` (empty last word = `""`); output
  `pods\tlist pods\npoddisruptionbudgets\n:4\n` → 2 candidates, directive `NoFileComp`; `:16` → dirs only;
  `:1` → none; a stub sleeping 2 s → empty after 500 ms, child killed; tool not in `complete.cobra` →
  paths.
- merge: one candidate → inserted + space (no space for a dir or `NoSpace`); several → longest common
  prefix inserted, list returned for the menu.

Done: tests green; local sources for 2,000 PATH entries < 20 ms (test prints it).

### Wave 4

**T9 wiring and integrations** (opus). Files: `main.rs`, `builtins.rs` (ee, eee), `atuin.rs`, `stats.rs`,
`term.rs` (OSC 7, title), `editor/mod.rs` (Ctrl-R hand-off to atuin), `tests/it/script.rs` and
`tests/it/editor.rs` (new cases). Wiring: prompt + git worker + `gen` per line, completer with menu, PATH
rescan after `export PATH=`, history append after each line. Tests first:

- ee/eee with a stub `magic` on PATH (as `init.rs` `run_stub`): `ok` mode → `A=[x y] B=[q'q]`; `fail` →
  nothing set, status 3; `empty` → status 0; `bypass` (`ee decrypt x`) → output printed, not applied;
  `stdin` mode (`ee new x --from - < in.txt`) → stdin reaches the stub; `eee` stub printing `cd '/tmp/a b'`
  → `pwd` is `/tmp/a b`; the stub sees `MAGIC_EE_WRAP=2` and `MAGIC_INIT_V=2` in its env and no `MAGIC_SHELL`.
- atuin with a stub `atuin` logging argv: one command → `uuid`, `history start -- echo hi`, `history end
  --exit 0 --duration=<n> -- <id>` (order, in the recorder thread; Enter is not delayed: a stub sleeping
  500 ms in `start` does not delay the next prompt by more than 15 ms); stub exiting 1 → atuin disabled for
  the session, one warning; Ctrl-R (pty) with a stub printing `__atuin_accept__:echo picked` on stderr →
  `picked` runs; plain result → put in the buffer; `MSH_NO_ATUIN=1` / `atuin = "off"` → no call.
- stats: 3 native + 2 fallback lines (`for`, heredoc) → file `lines 5`, `fallback 2`, `reason:keyword 1`,
  `reason:heredoc 1`; two shells writing → counts add (read-add-write, tmp + rename); `msh --stats` →
  `fallback 40.0% (2/5)`.
- term: OSC 7 `\x1b]7;file://<host>/tmp/a%20b\x1b\\` after `cd '/tmp/a b'`; title `msh: <dir>` at the
  prompt, first word while a job runs; both off with `[term]` false.
- async repaint (pty): stub `git` answering after 100 ms → the git part appears on the prompt row while
  typed text stays intact; a stale `gen` (Enter pressed before the answer) is ignored.
- `--check` on `msh.example.toml` exits 0; with an alias body `| x` → exit 1 naming the alias.

Done: all msh tests green; manual pty check in this container of the full example config (`MSH_CONFIG` =
example, stub tools) shows the prompt, completion menu, suggestion.

**T10 budgets, CI, docs** (sonnet). Files: `tests/it/budget.rs`, `scripts/msh-budget.sh`,
`scripts/ci-extra.sh` (seed), `docs/agents/project.md`, `site/pages/docs.md`, `README.md`,
`crates/msh/AGENTS.md`. Budget tests run only when `MSH_BUDGET_BIN` points at a release binary (skip note
otherwise), config `parts = []`, `symbol = "%% "`, `MSH_NO_ATUIN=1`:

| Budget (1.3)                           | Test                                                                                                                | CI limit        |
| -------------------------------------- | ------------------------------------------------------------------------------------------------------------------- | --------------- |
| First prompt ≤ 5 ms                    | spawn → first `%% ` on the pty, median of 50                                                                        | 15 ms           |
| Key → repaint ≤ 1 ms                   | pure: 1,000 inserts through `buffer` + `layout` + `paint`, mean per key                                             | 1 ms (release)  |
| Prompt lag ≤ 2 ms                      | `true\r` sent → next `%% `, median of 50, minus the `/bin/true` exec time                                           | 6 ms            |
| Enter → exec ≤ 2 ms                    | `\r` sent → output of `printf x`, median of 50, minus the same run under `sh -c 'printf x'` from the test           | 6 ms            |
| Git async 200 ms; completion 20/500 ms | covered by T7/T8 timeout tests                                                                                      | as tests        |
| Binary ≤ 1 MB                          | `scripts/msh-budget.sh`: release build, `strip -o` a copy, `stat -c %s`                                             | 1,048,576 bytes |
| No new crates                          | script: `cargo tree -p msh -e normal --prefix none` names ⊆ `cargo tree -p magic -e normal` names ∪ {`signal-hook`} | exact           |
| Loc ≤ 3,500                            | script: count as in "Layout"; warn above 3,500, fail above 3,800                                                    | 3,800           |

`scripts/msh-budget.sh`: `cargo build --release -p msh`, size, loc, crate check, then
`MSH_BUDGET_BIN=target/release/msh cargo nextest run -p msh -E 'test(budget)'`; prints one line per budget
(`name value limit ok|FAIL`). `ci-extra.sh`: run it when `crates/msh`, `Cargo.toml` or `Cargo.lock` changed
(same `git diff --quiet` gate as the magic block). Docs as in the next section. Done: `bash
scripts/msh-budget.sh` prints all lines `ok` here; `pnpm check` and `pnpm run ci` green on the merged branch;
`node scripts/agents-index.mjs`.

## Documentation

- `docs/agents/project.md`: one decision bullet: "`msh` (`crates/msh`, plans `docs/plans/shell-{1,2,3}-*.md`):
  own interactive shell, not the login shell; TOML config `magic/msh.toml` (`path`, `[env]`, `[alias]`,
  `[fn]` native or `{ sh = … }`); native grammar + whole-line `sh -c` fallback (stats in
  `$XDG_STATE_HOME/magic/msh/stats`, kill rule 10%); job control via process groups + signal-hook handlers,
  no unsafe; own editor on crossterm; native prompt with async git counts; ee/eee builtins
  (`MAGIC_EE_WRAP=2`); budgets in `scripts/msh-budget.sh`; unverified list." Plus "next steps (msh)".
- `crates/msh/AGENTS.md`: layout, test commands (`cargo nextest run -p msh`, budget script), pty harness
  notes, baseline numbers from T1, loc reasons.
- `site/pages/docs.md`: section `## msh: the magic shell` (start from the terminal or tmux
  `default-command`, config example trimmed, fallback marker, `magic init msh`); "Install, update, check"
  mentions that `msh` ships in the same archive. `README.md`: add `<code>msh</code> shell` to the tool line.
- `CHANGELOG.md`: only through conventional commits (`feat: msh, a small interactive shell`); release-plz
  entries as in the `magic init msh` section. `docs/agents/index.md` regenerated.

## v2 (listed, not planned)

In the order of 2.5, each only after two weeks of v1 use and stats evidence: native `if`/`for`; `magic tmux`
subcommand (replaces `tp`) + session-name completion; `prompt.command` (starship), OSC 133, right prompt;
`complete.external` (carapace JSON), clap `COMPLETE=`; `import-env`, builtins in pipelines (thread writing
to the pipe), brace expansion; completions for pnpm/bun/fx; syntax highlight, vi mode, undo.

## Unverified / owner-only

- Baseline and counts: T1 script on the owner's machine (before wave 2), and again after the zsh repair.
- zsh repair (architecture C, one day, outside this repo): drop omz/zinit/agnoster/kube-ps1, nvm → mise
  shims, cached `starship`/`atuin` init, `compinit -C`; zsh stays the login shell and the fallback.
- Real terminal and tmux: wrap/wide chars/resize in the owner's emulator; tmux `default-command "exec msh"`;
  OSC 7 "new pane in the same dir"; title; bracketed paste from the browser.
- Job control beyond the CI list: Ctrl-Z in ssh sessions, nested shells, a child changing its own group,
  `&` jobs reading the tty, SIGHUP to jobs on terminal close, macOS (CI builds only).
- atuin: `history start/end` flags, `search -i` fd convention and `__atuin_accept__:` with the installed
  version; sync still working.
- Prompt data: kubeconfig with several files and real GKE context names, gcloud config layout, git
  worktrees/submodules, reftable repos (fall back: branch from `git` async).
- cobra `__complete` against real kubectl/helm/gh/flyctl and a slow remote cluster.
- `ee`/`eee` with the real picker and passphrase prompt (tty hand-over to `magic env`).
- Release: `changelog_include` behaviour of release-plz; `magic update` replacing a running `msh`; install.sh on
  macOS; musl/cross build of msh.
- Kill rule after two weeks: `msh --stats` fallback rate ≤ 10% and zsh started by hand ≤ once a day.
- Tests run as root in this container and CI; non-root tty permissions are not covered.

## Wave list

- Wave 1: T0 skeleton + harness, T1 measurement script, T2 magic side (parallel).
- Wave 2: T3 parser, T4 config/expand, T5 exec/jobs/cooked REPL (parallel) → daily-usable in cooked mode.
- Wave 3: T6 editor/history, T7 prompt, T8 completion (parallel) → editor exit-rule check at T6 merge.
- Wave 4: T9 wiring/ee/atuin/stats, T10 budgets/CI/docs (parallel) → one PR to `main`.
