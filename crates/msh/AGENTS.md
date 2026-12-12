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
- T7 prompt: `render(&PromptState, &config::PromptCfg, width)` (width unused: no truncation yet); `PromptState` holds raw
  values (branch from `git::branch`, `counts` from `Msg::Git`, k8s raw context, alias applied in render). Fs-injected
  caches `ctx::{K8sCache, NodeCache}`, `gcloud_project`; worker `git::spawn_worker(program, timeout_ms, Sender<Msg>)`
  → `Sender<git::Request{generation,cwd}>`. Render ~2 µs release. T9 wires state gathering and `generation`.
