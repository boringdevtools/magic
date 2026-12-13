# palette, lane P: size and perf results

Plan: `docs/plans/palette-7-plan.md` section 10; levers from `docs/plans/palette-6-eval.md` section 8.
Machine: 4 vCPU cloud VM (paint ~15-20 % slower than the one lane B measured on). MB = 10^6 bytes,
stripped with `strip`.

## Size

Profile `palette` lives in `.cargo/config.toml` (cargo accepts custom profiles and per-package
tables from config: plan P1 check passed); `scripts/palette-build.sh` builds
`cargo build --profile palette -p magic-palette` (output `target/palette/`). `magic` keeps
`release`.

| step                                                                 | magic-palette | delta     | kept                                             |
| -------------------------------------------------------------------- | ------------: | --------- | ------------------------------------------------ |
| `release` (thin LTO, 16 CGU), stripped                               |      37.98 MB | baseline  | -                                                |
| L1 + L2: `strip = "symbols"`, `lto = "fat"`, `codegen-units = 1`     |      29.25 MB | -8.73 MB  | yes                                              |
| L4: `opt-level = "s"` for 31 cold crates (stylo, html5ever, icu, …)  |      27.66 MB | -1.59 MB  | yes (perf below: no budget moved)                |
| unused deps removed (cargo machete + grep)                           |      27.66 MB | 0         | yes (smaller build graph only)                   |
| L3: `panic = "abort"` (measured on top)                              |      24.73 MB | -2.93 MB  | no: winit `catch_unwind` + editor recovery first |
| L6-L13 (svg, image formats, fonts, ICU, x11, dedupe, regex, keyring) |             - | not tried | reserves; only while > 30 MB                     |

- `magic`: 12.36 MB stripped `release` (budget 15.36); 9.07 MB if built with `palette`.
- Dedupe (`cargo tree -d`): our `sha2` 0.10 vs `secret-service`'s 0.11 (+ aes/hmac/digest pairs),
  `x11rb` 0.13 (softbuffer) + 0.14 (winit), `miniz_oxide` 0.8 (png) + 0.9 (flate2). Unifying
  `sha2` needs `pbkdf2` 0.13 and `magic`'s age stack: not worth ~0.1 MB now.
- Build cost: a cold `--profile palette` build is 5-8 min on 4 cores (thin-LTO release ~7 min).
- `perf_binary_size` asserts 30.0 MB for `magic-palette` when the test binary is built with the
  `palette` profile and 15.36 MB for a `magic` binary next to it.
- Not run: `cargo bloat` (crate table); the levers met the budget without it.

## Perf (before = `release` at the start of lane P; after = `palette` profile, 5 runs)

| metric                                     | before           | after                    | budget |
| ------------------------------------------ | ---------------- | ------------------------ | ------ |
| key → buffer committed p95 (headless sway) | 14.0-17.3 ms     | 4.2-4.7 ms               | 8 ms   |
| show → buffer committed, warm p95          | 1.0-1.5 ms       | 0.7-0.9 ms               | 4 ms   |
| show → buffer committed, first show        | 6.2-6.7 ms       | 5.4-6.6 ms               | 16 ms  |
| daemon RSS hidden, no plugin               | 45.6 MB          | 39.3-40.0 MB             | 60 MB  |
| wakeups while hidden (3 s)                 | 0                | 0                        | 0      |
| list type @2 p95                           | 4.14 ms          | 3.8-4.3 ms               | 8 ms   |
| actions panel @2 p95                       | 5.23 ms          | 4.7-5.6 ms               | 8 ms   |
| long rows (ellipsis) @2 p95                | 7.36 ms          | 6.9-7.6 ms               | 8 ms   |
| split preview at once @2 p95               | 6.70 ms          | 4.6-4.9 ms               | 8 ms   |
| editor 1100x800@2 type / select avg        | 10.8 / 17.8 ms ✗ | 10.6-11.3 / 11.7-14.4 ms | 16 ms  |
| emoji `>s` empty query (warm)              | 12.4 ms          | 0.23 ms                  | 0.5 ms |

Regression cause (key → commit, present since lane D `5fb2863`): emoji mode `emoji_item` scanned
the whole table per row for skin-tone children (O(n²), ~10 ms), the empty query rebuilt all
2033 items on every key, and the first word query built the index on the key path. Fix: parent
set built once, empty query capped at the engine's `MAX_ITEMS` (500, all a slot keeps), index
built on a thread when the mode is created, emoji/CJK glyphs in `App::prewarm` so their fallback
font families (fontconfig) load at start.

Tried and reverted: vello_cpu glyph atlas (`set_glyph_caching(true)`): p50 -10 %, but p95 of the
list cases went to 13-17 ms (atlas inserts on new glyphs).

Flakes fixed: `daemon_keys_to_document_and_effects` (calc action answers from a thread; ~1/40),
daemon `quit` reply lost when the process exited first (real bug, EOF on the client under load),
e2e `e2e_actions_panel` / `e2e_windows_focus` (fixed sleeps; first keys dropped before keyboard
focus under load): the daemon prints `MAGIC_PALETTE_TRACE=1` lines (model per render, keyboard
enter) and the tests wait on them with a held virtual keyboard. 0/25 e2e failures with 4 busy
loops (was 4-6 per 20-25).
