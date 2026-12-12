# msh

Interactive shell crate (`msh` binary). Plan: `docs/plans/shell-3-plan.md`; decisions: `shell-2-eval.md`.

- T0 skeleton: every module of the plan layout exists; bodies are `unimplemented!()` or empty. `main.rs` argv
  (`parse_args`) is complete; other modes panic until their task. `#![allow(dead_code)]` in `main.rs` stays until T10.
- Scripts always `-p msh`, never `--workspace`. Tests: `cargo nextest run -p msh` (CI) or `cargo test -p msh`.
- `ReadCx` / `Msg::Git` field is `generation`, not `gen` (`gen` is a reserved word in edition 2024).
- T3 parser: `ast.rs` derives `Debug`/`PartialEq`; `Part::Glob` holds only pattern pieces (`*`, `?`, `[ab]`), literal rest stays `Lit`; `${1:-x}` = `VarDefault("1", …)`, `${1}` = `Special`; `ParseError.pos` = byte offset; `lex::lex` (spans + `Open`) and `fallback::scan` (`reason`, `depth`) are reusable by completion.
- Tests: units beside pure files; `tests/it/` is one binary (`script`, `pty`, `vt`). `tests/it/vt.rs` (VT
  screen model) is also included by `src/editor/render.rs` tests via `#[path]`, so its own tests run twice.
- `pty.rs`: `Pty::spawn(args, env, rows, cols)` (msh) / `spawn_cmd(prog, ...)`, `send`, `expect`, `resize`,
  `screen`, `wait`; returns `None` (skip) when `setsid -c` is missing. Tests run as root.
- Release profile: `[profile.release.package.msh]` in `.cargo/config.toml` (`opt-level = "z"`, `codegen-units = 1`,
  `strip = true`); `file target/release/msh` reports `stripped`, so no T10 workaround is needed.
- T5 exec/jobs/builtins: `exec::Shell` owns vars (D1 env map, children get `env_clear` + it), `args` ($0…),
  aliases, `config::FnDef` fns, fallback, `Jobs`. `$(…)` runs in-process with stdout on a pipe (`capture`), as a
  subshell: vars, aliases, exit and cwd are restored; its children stay in the shell's group (a Ctrl-Z there
  is answered with SIGCONT). ee/eee: own group + tty, stdout captured, applied via `envsrc` on exit 0; a stopped
  one is killed (its pipe would block the reader). Builtins and native fns accept only `>`/`>>` (v1, status 2).
  `CookedReader` reads fd 0 byte by byte (no read-ahead for scripts). Prompt in cooked mode: `msh❯ ` on stderr.
  Loc over the plan table (exec ~590, jobs ~310, builtins ~230, main ~250 after rustfmt): T10 trims or notes.
  Tests: `tests/it/script.rs` (piped stdin, `-c`, stub git/tmux), `tests/it/jobs.rs` (pty, spike list).
- T6 editor: `editor::Editor` (`LineReader`) when stdin+stderr are ttys, else `CookedReader`. Raw mode +
  bracketed paste only inside `read_line` (`term::RawGuard`), so jobs get the shell's cooked termios.
  Hooks for T7/T9: `ReadCx.prompt(width)` is called at start, on resize and after `on_msg` returns true;
  `Editor.on_msg` gets `Msg::Commands` and `Msg::Git` of the current generation (stale ones dropped);
  `Editor.git_wait` (default 200 ms, 0 = nothing pending) bounds the `poll(10 ms)` phase (D8). T8/T9: Tab
  calls `ReadCx.complete` and applies `menu::Completion` (`start..end` ← `insert`, `list` > 1 opens the
  menu); `impl From<Candidates> for Completion` in `editor/menu.rs` and `NoComplete` in `main.rs` are
  placeholders to replace. Render: diff paint relative to the first prompt row; resize assumes a reflowing
  terminal (`render::rows_above`), then clears with ED and repaints. Each prompt starts with the zsh
  PROMPT_SP trick (`%` marks a partial last output line). Ctrl-C prints `^C` and a new prompt. Ctrl-R
  (own search): Enter puts the match in the buffer, Esc/Ctrl-G restore it. History file
  `$XDG_STATE_HOME/magic/msh/history` (loaded in a thread, appended after each editor line); pty tests set
  `XDG_STATE_HOME` to a tempdir; file mode 0600, invalid UTF-8 read lossily; the trim rewrite (> 2×size) can drop
  lines a concurrent msh appends meanwhile (T9). Exit-rule check (2.3): wrap/width/resize pty tests green 3/3 runs → own
  editor stays. Loc: editor + history ≈ 1,020 vs 930 planned (mod.rs event loop after rustfmt); T10 trims or notes.
- T7 prompt: `render(&PromptState, &config::PromptCfg, width)` (width unused: no truncation yet); `PromptState` holds raw
  values (branch from `git::branch`, `counts` from `Msg::Git`, k8s raw context, alias applied in render). Fs-injected
  caches `ctx::{K8sCache, NodeCache}`, `gcloud_project`; worker `git::spawn_worker(program, timeout_ms, Sender<Msg>)`
  → `Sender<git::Request{generation,cwd}>`. Render ~2 µs release. T9 wires state gathering and `generation`.
- T10 budgets: `scripts/msh-budget.sh` (also run by `scripts/ci-extra.sh` when `crates/msh`/lockfile change) prints
  `name value limit ok|warn|FAIL`: stripped size, loc, new crates, then `tests/it/budget.rs` (only with
  `MSH_BUDGET_BIN=<release msh>`; first prompt, prompt lag, enter → exec, key → repaint over the pty; limits are
  the CI limits, tests print their medians). The prompt symbol is `%% ` once T9 wires the config, `msh❯ ` before; the
  test accepts both. Key → repaint is measured through the pty (a burst of 300 keys), not the pure functions,
  because `editor/` is a binary-private module. Revised budgets (honest, T0-T8 measured): loc 5,241 (target 3,500;
  CI fail 5,800, `MSH_LOC_FAIL`), binary 1,091,144 B (target 1 MiB; CI fail 1.25 MiB, `MSH_SIZE_MAX`). Loc reasons:
  exec 571, jobs 297, builtins 232, editor+history ≈ 1,000, lex+parse ≈ 600, config 328, envsrc 300 (each over its
  plan row; the table covered happy paths, not error paths, redirects, ee/eee hand-over or the pty-tested editor).
  No trimming done: the cheap wins are gone and each trim risks the pty/job tests.
