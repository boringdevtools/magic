#!/usr/bin/env bash
# Repo-specific CI checks. CI runs this last, as `bash scripts/ci-extra.sh`, only when the change
# is not docs-only or unaffected. Keep it fast; a non-zero exit fails CI. Delete the file to opt out.
set -euo pipefail

# msh budgets (size, loc, crates, timing) when msh or the lockfile changed; pushes and unknown bases always run.
if ! { [ "${GITHUB_EVENT_NAME:-}" = pull_request ] && git rev-parse --verify -q origin/main >/dev/null 2>&1 &&
  git diff --quiet origin/main...HEAD -- crates/msh Cargo.toml Cargo.lock 2>/dev/null; }; then
  bash scripts/msh-budget.sh
fi

# Pull requests that leave crates/magic alone skip the rest; pushes and unknown bases always run.
if [ "${GITHUB_EVENT_NAME:-}" = pull_request ] && git rev-parse --verify -q origin/main >/dev/null 2>&1 &&
  git diff --quiet origin/main...HEAD -- crates/magic Cargo.toml Cargo.lock 2>/dev/null; then
  echo "ci-extra: crates/magic unaffected, skipping"
  exit 0
fi

# ee end-to-end tests need real zsh and fish: install them on Linux CI when missing.
if [ "$(uname -s)" = Linux ] && { ! command -v zsh >/dev/null || ! command -v fish >/dev/null; }; then
  if [ "$(id -u)" = 0 ]; then sudo=""; elif command -v sudo >/dev/null; then sudo="sudo"; else sudo="none"; fi
  if [ "$sudo" != none ]; then
    $sudo apt-get update -qq
    $sudo apt-get install -y --no-install-recommends zsh fish
  else
    echo "ci-extra: zsh/fish missing and no sudo" >&2
  fi
fi

if command -v cargo-nextest >/dev/null; then
  MAGIC_REQUIRE_SHELLS=1 cargo nextest run -p magic -E 'test(wrapper) | test(e2e)'
  # onepassword is a default feature; keep the build without it working.
  cargo nextest run -p magic --no-default-features --features portal,keyring -E 'test(/cmd::env::/)'
else
  MAGIC_REQUIRE_SHELLS=1 cargo test -p magic wrapper
  MAGIC_REQUIRE_SHELLS=1 cargo test -p magic e2e
  cargo test -p magic --no-default-features --features portal,keyring cmd::env::
fi
