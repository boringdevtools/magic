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

## palette-core

- Plan: `docs/plans/palette-3-plan.md`. UI-free, musl-safe; `magic` links it (keep it lean: feature `keyring` only for `magic-palette`).
- Frozen after M0 (plan rule 2): module lists (`lib.rs`, every `mod.rs`), `proto/`, `manifest.rs`, `modes/mod.rs` registry and `Mode`/`Sink`/`Ctx`. A change = one `feat(palette-core)!: proto …` commit touching nothing else. After M5 (single session) the freeze is lifted; exception taken: `modes::reserved_prefixes` became a const list (T5.2, keeps the built-ins out of `magic`).
- Protocol goldens: `tests/fixtures/proto/{host,plugin}-<type>.jsonl` (canonical encoding = struct field order), plus `unknown-field`, `unknown-type`, `stale-id`; `oversize` is generated in `proto::tests`.
- Built-in modes: each file keeps `pub fn new(ctx: Ctx) -> Box<dyn Mode>`; the registry calls it.
- Exception to the one-binary rule: the plan names `tests/perf.rs` (and in magic-palette `tests/{ui,smoke}.rs`) as separate binaries (release/GUI runs).
