# Rust tool

A crate in the root Cargo workspace (`Cargo.toml`, `crates/*`), run by Turborepo through package scripts.

- Scripts always pass `-p <crate>`; never `--workspace` (it would pull in `src-tauri`, which needs webkit2gtk).
- `build` is `cargo build --release -p <crate>`; Turbo caches `$TURBO_ROOT$/target/release/<crate>`.
- Lint is `cargo clippy -D warnings`, format is `cargo fmt --check`, tests run with `cargo nextest`.
- `typecheck` is `cargo check -p <crate> --all-targets`.
- `Cargo.lock` lives at the repo root and is committed; edit dependencies with `cargo add -p <crate>`.
- This is for in-repo tools. For a distributed CLI (npm, GitHub release) use `rust-cli`.
- One integration-test binary per crate: `tests/it/main.rs` with `mod` per topic, not one file per test (each top-level file in `tests/` links its own binary and slows CI).
- Crate graph: split a kitchen-sink crate whose parts change apart; keep proc-macro crates and
  heavy derive deps at the leaves, not in a crate everything depends on. Local rebuilds: set
  `RUSTC_WRAPPER=sccache` if you have it (CI restores `target/` with its cache instead).

## vv

- Plan: `docs/plans/vv-plan.md`. Modules `hl`, `search`, `fsx` are pure/std-only; UI only in `app`.
- `hl` API: `line(Lang, &mut State, &str) -> Vec<Span>` (spans = non-Plain parts only, sorted, char boundaries; `State` is `Copy + Eq`, carries comments/strings/heredoc/HTML/YAML/TOML-multiline across lines). `Cache::new(lang)`, then `edit(line)` / `splice(at, removed, inserted)` + `sync(n_lines, |i| text)` (returns lines relexed; stops on re-convergence) + `spans(idx, text)`. Call `sync` between structural edits.
- `search`: `walk(root,&WalkOpts)` (skips .git/node_modules/target, hidden, simple .gitignore name globs incl. nested; sorted), `files(&[PathBuf], q)` -> `(score, idx)` best first, `grep(root,&GrepOpts,&AtomicBool,on_hit)` (UTF-8 text only, NUL in 8 KiB = binary, size cap, `Hit{path,line(1),col(char,0),text}`; run on a thread, cancel via flag).
- `fsx`: `Tree` (lazy rows: dirs first, case-insensitive; `expand/collapse/toggle/refresh/reveal`, hidden off by default) + `create/rename/delete/copy` (free fns take `root`; `Tree` methods wrap them and refresh). Lexical `..` and symlink-escape checks; never overwrite; root can't be renamed/deleted.
