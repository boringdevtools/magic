# Owner TODO

Actions only the repo owner can do:

- bosun: set up (skipped; owner action).
- hoist: secrets.toml and deploy secrets (skipped; owner action).
- Cloudflare: Pages project `magic` exists (magic-7zg.pages.dev); add GitHub secrets CLOUDFLARE_API_TOKEN (Pages:Edit) and CLOUDFLARE_ACCOUNT_ID, then merge to main to deploy. Delete the interim Worker `magic` (workers.dev) afterwards.
- Renovate: install the app on the repo.
- teach: in `boringdevtools/teach-docs`, merge the seed PR, add a branch ruleset (PR review, `check` required); decide whether to add the `magic teach agent` line to this repo's `AGENTS.md` seed.
- palette: add `magic-palette` to `magic-release.yml` (`cargo build --release -p magic-palette` for `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu` and macOS; glibc, not musl: Blitz/SCTK/winit; build deps `libxkbcommon-dev libfontconfig1-dev`, see `scripts/palette-deps.sh`) and ship it next to `magic` in the archives. Until then: `cargo install --locked --git https://github.com/boringdevtools/magic magic-palette`. Strip it in the archive (48.5 → 36 MB; still over the 30 MB plan budget: decide whether to accept or try `opt-level = "s"` for the Blitz/stylo crates in the template-owned root `Cargo.toml`). Build `-p magic` and `-p magic-palette` in separate cargo runs: one run unifies palette-core's `keyring` feature into `magic`.
- palette editor: try the built-in editor on your real Hyprland/sway session (`magic palette open kaihuman.braindump`; the float rule by title still matches `kaihuman-braindump`), an IME (fcitx5/ibus) popup position, a fractional-scale output, and `git config core.editor "magic palette edit --wait"`; report anything that differs from the docs. `editor = "external"` in `palette.toml` is the way back.
