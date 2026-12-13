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
- Built-in modes: core keeps `search` and `runner`; the rest live in `palette-base` (plan palette-7 lane 0) and are added to `modes::Registry` by `palette_base::register`. Each file keeps `pub fn new(ctx: Ctx) -> Box<dyn Mode>`.
- Plan palette-7 seams: `engine/seam_a.rs` (lane A) and `engine/seam_b.rs` (lane B) are children of `state.rs` holding no-op hooks; `state.rs` call sites are frozen (a new hook = request to the parent session). New engine state lives in `AState`/`BState`, read through `Engine` accessors (no new `UiModel`/`Row`/`Snapshot` fields before lane B2).
- Lane A (plan palette-7 section 5): pure `engine/{frecency,root,alias,fallback,pins}.rs`, glue + tests in `seam_a.rs` / `seam_a_tests.rs`; the daemon calls `Engine::{set_usage_file, configure, set_frecency_modes}`.
- Exception to the one-binary rule: the plan names `tests/perf.rs` (and in magic-palette `tests/{ui,smoke}.rs`) as separate binaries (release/GUI runs).
- Plugin author notes (protocol v1 additions, plan palette-7 section 3, all optional): `Item.confirm` / `ItemAction.confirm` + `destructive` (question before the action), `Item.preview` + host `preview` / plugin `preview` messages (`plain | md | kv`, text ≤ 64 KiB, answer must carry the pending `id` and `item`), `Item.image`, effects `type_text` (permission `input`) and `copy.secret`; `secret_set` is host-internal (built-ins). Manifest: `min_palette`, `[[mode]] preview|frecency`, `[[action]] mode`, `[permissions] input`. Caps in `hello.caps` appear only when usable.
- Lane B (plan palette-7 section 6): pure `engine/{panel,preview}.rs`, glue + tests in `seam_b.rs` / `seam_b_tests.rs`; hook `b_insert` (panel filter) added to `Engine::insert`. `Mode::preview` for plugins = `ChildMode::preview` (host `preview` message).
- Plugin author docs: `docs/plugins/` (manifest, protocol, testing, publishing, base-mode, `AGENT.md`). A change to `manifest.rs`, `proto/`, `host/` or effect handling updates them; `tests/plugin_examples.rs` installs and drives `docs/plugins/examples/*` (update `examples/palette-index.toml` sha256 when an example changes).
