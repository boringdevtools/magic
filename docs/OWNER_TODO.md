# Owner TODO

Actions only the repo owner can do:

- bosun: set up (skipped; owner action).
- hoist: secrets.toml and deploy secrets (skipped; owner action).
- Cloudflare: Pages project `magic` exists (magic-7zg.pages.dev); add GitHub secrets CLOUDFLARE_API_TOKEN (Pages:Edit) and CLOUDFLARE_ACCOUNT_ID, then merge to main to deploy. Delete the interim Worker `magic` (workers.dev) afterwards.
- Renovate: install the app on the repo.
- teach: in `boringdevtools/teach-docs`, merge the seed PR, add a branch ruleset (PR review, `check` required); decide whether to add the `magic teach agent` line to this repo's `AGENTS.md` seed.
- palette: add `magic-palette` to `magic-release.yml` (`cargo build --release -p magic-palette` for `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu` and macOS; glibc, not musl: Blitz/SCTK/winit; build deps `libxkbcommon-dev libfontconfig1-dev`, see `scripts/palette-deps.sh`) and ship it next to `magic` in the archives. Until then: `cargo install --locked --git https://github.com/boringdevtools/magic magic-palette`. Build it with `--profile palette` (defined in `.cargo/config.toml`: fat LTO, 1 codegen unit, `strip`, `opt-level = "s"` for cold crates; 27.7 MB, output `target/palette/`) instead of `--release` (38.0 MB stripped); it takes ~6-8 min of 4 cores and more link memory than thin LTO. Optional, not applied: `panic = "abort"` would save another 2.9 MB (24.7 MB) but needs the winit `catch_unwind` in `shell/winit.rs` replaced and editor recovery on a panic hook (plan palette-7 P3). Build `-p magic` and `-p magic-palette` in separate cargo runs: one run unifies palette-core's `keyring` feature into `magic`.
- palette editor: try the built-in editor on your real Hyprland/sway session (`magic palette open kaihuman.braindump`; the float rule by title still matches `kaihuman-braindump`), an IME (fcitx5/ibus) popup position, a fractional-scale output, and `git config core.editor "magic palette edit --wait"`; report anything that differs from the docs. `editor = "external"` in `palette.toml` is the way back.
- drive: install rclone >= 1.76 in CI (workflows are template-owned) so the `drive_real` tests run instead of skipping.
- drive: run the T0 spike on rclone >= 1.76 (items 2, 4, 5, 6 and the lock exit code) and record the results in `docs/plans/drive-3-plan.md`.
- drive: write provider recipes (Hetzner Storage Box via sftp, Backblaze B2) and try them on a real account.
