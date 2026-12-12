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

## palette-base

- Plan: `docs/plans/palette-7-plan.md` (lane 0 created it; lanes C, D, E add modes). The built-in
  modes that are not engine plumbing: `ask`, `tools`, `convert`, `symbols`, `files`, `translate`,
  `wifi` (Linux), `claude_code`. `palette-core` keeps `search`, `runner`, the `Mode` trait,
  `Registry` and `RESERVED_PREFIXES`.
- `register(reg, paths, cfg)` adds every mode in help order, skipping `[base] disable`; one line
  per lane, append at the end. `PREFIXES` lists every (id, prefix) on every OS; a new prefix
  also goes into `palette_core::modes::RESERVED_PREFIXES` (`reserved_prefixes_match_base`).
- Linked by `magic-palette` only, never by `magic` (size budget) nor by `palette-kaihuman`.
- Each mode file keeps `pub fn new(ctx: Ctx) -> Box<dyn Mode>`; mode ids never change (recents).
- Lane C modes (plan palette-7): `apps/` (`desktop.rs` pure parse + `Exec` field codes; `mod.rs` scan cache keyed on directory mtimes, `session`/`spawn_argv`, `launch`), `windows/` (`h`; `magic_sys::wm`; focus/close argv), `system/` (`z`; rows hidden when the tool is missing; reboot/poweroff/logout carry `confirm`). Perf: `tests/perf.rs` (`perf_apps_cold_300` ≤ 30 ms, `perf_apps_warm_query` ≤ 0.3 ms, `--ignored`).
