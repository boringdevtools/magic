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

## magic-palette

- Plan: `docs/plans/palette-3-plan.md`. glibc/macOS only (Blitz, SCTK, winit); never a dependency of `magic` (`cargo tree -p magic | grep -c 'blitz\|winit'` = 0).
- Linux build deps: `scripts/palette-deps.sh` (xkbcommon, fontconfig); package scripts call it first.
- All Blitz use behind `src/ui/` (shells only paint a `BaseDocument`); `src/shell/mod.rs` (`Shell`, `Handler`, `choose`, `NullShell`) is frozen after M0.
- Exact pins: `cascivo-blitz =0.1.0`, `blitz-* =0.3.0-beta.6`, `winit =0.31.0-beta.4`, `smithay-client-toolkit =0.21.1`.
- Exception to the one-binary rule: the plan names `tests/perf.rs` (and in magic-palette `tests/{ui,smoke}.rs`) as separate binaries (release/GUI runs).
- Mock (`src/mock/`, `fixtures/mock/`): `cargo run -p magic-palette -- --mock [--theme T] [--script F] [--keep]`
  (= `magic palette demo`). Parent builds a temp root (XDG, HOME, `bin/` stubs, seeded files, kaihuman
  installed), runs the in-process fake GitHub/DeepL/Claude server (`server.rs`) seeded from
  `fixture_repo.rs`, and spawns `daemon` with env pointed at it (dead proxies, no D-Bus,
  `MAGIC_PALETTE_MOCK=1` = in-memory keyrings). New fixture files must be listed in `fixture_repo.rs` /
  `fixture_host.rs` (a test compares with the directory). Script lines: `show hide toggle quit`,
  `key <k>`, `type <text>`, `wait <ms>`, `shot <png>`, `grim <png>` (whole output), `latency <ms>` (fake server), `edit <file>` (built-in editor), `open <plugin.view>`, `theme <name | inline table>` (`theme { name = "dark", overrides = { density = "compact" } }`); headless
  with `MAGIC_PALETTE_SHELL=null` (`shot` paints the panel without a window). Test: `tests/ui/mock.rs`.
- Themes: `ui/theme.rs` (`PALETTES` = cascivo-tui's 12 palettes, synced by a test, + `EXTRA` = default `kaihuman`; `look` flat|card; CSS vars),
  `palette_core::theme` (config parse/validate/`auto`), `theme_live.rs` (system scheme probe,
  `palette.toml` watcher → `reload`), `theme_app.rs` (child of `app.rs`: reload/key/shot).
- Look (plan `docs/plans/palette-design-plan.md`): `Theme::derived()` = readable variants of the
  15 roles (`ensure` mixes toward `fg` in 5 % steps until WCAG 4.5, UI marks 3.0), CSS
  `--accent-t --accent-ts --dim-s --dim-k --{ok,warn,bad,info}-t --mark --edge --hov --scrim
  --foot-bg` (names: `palette_core::theme::DERIVED_TOKENS`); test `contrast_contract_all_themes`
  checks every text pair in all 13 themes plus an override. Text colours in CSS use the `-t`
  variants, never a raw role. `Theme::metrics()` = bar/foot/row/section/list heights from density
  × `font_size / 15` (rows even px); `rows::window` and the CSS (`--row-h --sec-h --list-h`) use
  the same numbers. Row markup `rows::ROW_HTML` + `theme::row_css()` are shared with the editor
  switcher; `sel` goes on `.main`, never on the row root (the section header sits above it).
  Blitz 0.3.0-beta.6 paints no `text-overflow: ellipsis` (clip), and an id rule beats `.off`:
  give `#id` blocks with `display` their own `#id.off` rule.
- Actions panel / split preview (plan palette-7 lane B2): `ui/actions.rs` (8 pooled rows, filter
  with its own caret), `ui/preview.rs` (pane at x 328, `kv` table), `ui/ellipsis.rs` (`Fit`:
  budget from advances measured once in `PaletteDoc::new`; rows get `Some(&mut Fit)`, the editor
  switcher `None`). Pointer: `PaletteDoc::{hover, action_at, link_at}`; hover never touches the
  model.
