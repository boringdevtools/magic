#!/usr/bin/env bash
# `build` for crates/magic-palette. Locally: the size-tuned binary, profile `palette` from
# .cargo/config.toml (fat LTO, one codegen unit, stripped, opt-level "s" for cold crates):
# target/palette/magic-palette, ~28 MB instead of ~38 MB for a stripped `release` build. In CI
# (CI=true) a debug build: the PR check only has to prove it links, the test task has already
# built it, and a cold optimized build of Blitz/stylo costs minutes of the 10-minute CI job.
# Archives are built by the release workflow (docs/OWNER_TODO.md: use `--profile palette`).
set -euo pipefail
here=$(dirname "$0")
bash "$here/palette-deps.sh"
if [ "${CI:-}" = true ]; then
  exec cargo build -p magic-palette
fi
exec cargo build --profile palette -p magic-palette
