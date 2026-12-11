#!/usr/bin/env bash
# System libraries magic-palette links on Linux (xkbcommon via smithay-client-toolkit, fontconfig
# via blitz system fonts). Called first by crates/magic-palette/package.json scripts.
# CI (CI=true, apt-get present): installs what is missing. Locally: prints the install line and
# fails, so the cargo error that would follow is not the first thing you see. macOS/other: no-op.
set -euo pipefail
[ "$(uname -s)" = Linux ] || exit 0
missing=()
for lib in xkbcommon fontconfig; do
  pkg-config --exists "$lib" 2>/dev/null || missing+=("$lib")
done
[ ${#missing[@]} -eq 0 ] && exit 0
pkgs=(pkg-config libxkbcommon-dev libfontconfig1-dev)
if [ "${CI:-}" = true ] && command -v apt-get >/dev/null; then
  sudo=()
  [ "$(id -u)" -eq 0 ] || sudo=(sudo)
  "${sudo[@]}" apt-get update -qq
  "${sudo[@]}" apt-get install -y -qq "${pkgs[@]}" >/dev/null
  exit 0
fi
echo "palette-deps: missing ${missing[*]}; install: sudo apt-get install -y ${pkgs[*]}" \
  "(Fedora: sudo dnf install pkgconf libxkbcommon-devel fontconfig-devel)" >&2
exit 1
