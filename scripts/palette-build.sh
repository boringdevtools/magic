#!/usr/bin/env bash
# `build` for crates/magic-palette. Locally: the optimized binary (turbo caches
# target/release/magic-palette). In CI (CI=true) a debug build: the PR check only has to prove it
# links, the test task has already built it, and a cold optimized build of Blitz/stylo costs
# minutes of the 10-minute CI job. Archives are built by the release workflow.
set -euo pipefail
here=$(dirname "$0")
bash "$here/palette-deps.sh"
if [ "${CI:-}" = true ]; then
  exec cargo build -p magic-palette
fi
exec cargo build --release -p magic-palette
