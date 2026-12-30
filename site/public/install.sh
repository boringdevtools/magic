#!/bin/sh
# Install magic (ee/eee/rr/bt/share/pp/ap/bk/sy/slk/tch) — https://github.com/boringdevtools/magic
#
#   curl -fsSL https://magic.boringdevtools.com/install.sh | sh
#
# Downloads a release archive from GitHub, verifies its checksum, installs
# `magic` (and `magic-palette` when the archive has it), symlinks ee/eee/rr/bt/pp/ap/bk/sy/slk/tch to it, and (unless --no-shell) adds
# `eval "$(magic init <shell>)"` to your shell rc file. Linux and macOS only.
#
# Env vars:
#   MAGIC_VERSION      pin a release tag, e.g. v0.1.0 (default: latest)
#   MAGIC_INSTALL_DIR  install directory (default: ~/.local/bin)
#   MAGIC_DOWNLOAD_BASE / MAGIC_API_URL  override release locations (testing)
#
# Re-running upgrades in place.
#
# Flags:
#   --no-shell       skip rc-file editing; print the integration line instead
#   --bin-dir DIR    same as MAGIC_INSTALL_DIR
#   --uninstall      remove magic, the symlinks and the shell-integration block
#   -h, --help       show this help

set -eu

REPO="boringdevtools/magic"
LINKS="ee eee rr bt pp ap bk sy slk tch pal dr shot cg tx vv vo"
MARKER_BEGIN="# >>> magic shell integration >>>"
MARKER_END="# <<< magic shell integration <<<"

INSTALL_DIR="${MAGIC_INSTALL_DIR:-$HOME/.local/bin}"
VERSION="${MAGIC_VERSION:-}"
NO_SHELL=0
UNINSTALL=0

log() { printf '%s\n' "$*"; }
err() { printf 'install.sh: %s\n' "$*" >&2; }
die() {
  err "$*"
  exit 1
}

usage() {
  cat <<'EOF'
Usage: install.sh [--no-shell] [--bin-dir DIR] [--uninstall]

Installs the magic binary, symlinks ee/eee/rr/bt/pp/ap/bk/sy/slk/tch to it, and wires up shell
integration via `magic init`.

Env vars:
  MAGIC_VERSION      pin a release tag (e.g. v0.1.0); default: latest
  MAGIC_INSTALL_DIR  install directory; default: ~/.local/bin
EOF
}

while [ $# -gt 0 ]; do
  case "$1" in
    --no-shell)
      NO_SHELL=1
      ;;
    --bin-dir)
      shift
      [ $# -gt 0 ] || die "--bin-dir requires an argument"
      INSTALL_DIR="$1"
      ;;
    --uninstall)
      UNINSTALL=1
      ;;
    -h | --help)
      usage
      exit 0
      ;;
    *)
      die "unknown argument: $1 (see --help)"
      ;;
  esac
  shift
done

need() {
  command -v "$1" >/dev/null 2>&1 || die "'$1' is required but not found"
}

fetch() {
  # fetch <url> <outfile>
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL "$1" -o "$2"
  elif command -v wget >/dev/null 2>&1; then
    wget -q "$1" -O "$2"
  else
    die "curl or wget is required"
  fi
}

fetch_stdout() {
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL "$1"
  elif command -v wget >/dev/null 2>&1; then
    wget -q -O - "$1"
  else
    die "curl or wget is required"
  fi
}

# Must match the target names in .github/workflows/magic-release.yml.
detect_target() {
  os="$(uname -s)"
  arch="$(uname -m)"
  case "$os" in
    Linux)
      case "$arch" in
        x86_64 | amd64) echo "x86_64-unknown-linux-musl" ;;
        aarch64 | arm64) echo "aarch64-unknown-linux-musl" ;;
        *) die "unsupported Linux architecture: $arch" ;;
      esac
      ;;
    Darwin)
      case "$arch" in
        x86_64) echo "x86_64-apple-darwin" ;;
        arm64) echo "aarch64-apple-darwin" ;;
        *) die "unsupported macOS architecture: $arch" ;;
      esac
      ;;
    *)
      die "unsupported OS: $os (only Linux and macOS are supported; on Windows, use WSL)"
      ;;
  esac
}

resolve_version() {
  if [ -n "$VERSION" ]; then
    case "$VERSION" in
      v*) echo "$VERSION" ;;
      *) echo "v$VERSION" ;;
    esac
    return
  fi
  tag=$(fetch_stdout "${MAGIC_API_URL:-https://api.github.com/repos/${REPO}/releases/latest}" \
    | grep -m1 '"tag_name"' \
    | sed -E 's/.*"tag_name": *"([^"]+)".*/\1/')
  [ -n "$tag" ] || die "could not look up the latest release (offline, or GitHub rate limit?). Retry later, or pin one: MAGIC_VERSION=v0.1.0"
  echo "$tag"
}

previous_version() {
  # previous_version <target>: the newest release that has files for it
  fetch_stdout "${MAGIC_RELEASES_URL:-https://api.github.com/repos/${REPO}/releases?per_page=20}" \
    | grep -o "\"magic-[0-9.]*-$1\.tar\.gz\"" \
    | sed -E 's/^"magic-([0-9.]+)-.*/v\1/' \
    | sort -t. -k1.2,1n -k2,2n -k3,3n \
    | tail -n 1
}

sha256_check() {
  # sha256_check <file> <sumfile>
  file="$1"
  sumfile="$2"
  dir=$(dirname "$file")
  sum_base=$(basename "$sumfile")
  if command -v sha256sum >/dev/null 2>&1; then
    (cd "$dir" && sha256sum -c "$sum_base") >/dev/null \
      || die "checksum verification failed for $(basename "$file")"
  elif command -v shasum >/dev/null 2>&1; then
    (cd "$dir" && shasum -a 256 -c "$sum_base") >/dev/null \
      || die "checksum verification failed for $(basename "$file")"
  else
    die "no sha256sum/shasum found — cannot verify download integrity"
  fi
}

print_snippet() {
  cat <<'EOF'

  # bash/zsh — add to ~/.bashrc or ~/.zshrc:
  eval "$(magic init bash)"    # or: magic init zsh

  # fish — add to ~/.config/fish/config.fish:
  magic init fish | source

EOF
}

# rc files to touch when *installing* integration: any that already exist,
# or (on a fresh machine with none of them yet) the one matching $SHELL.
rc_files_for_install() {
  files=""
  if [ -f "$HOME/.bashrc" ]; then files="$files $HOME/.bashrc"; fi
  if [ -f "$HOME/.zshrc" ]; then files="$files $HOME/.zshrc"; fi
  if [ -f "$HOME/.config/fish/config.fish" ]; then files="$files $HOME/.config/fish/config.fish"; fi

  if [ -z "$files" ]; then
    shell_name=$(basename "${SHELL:-sh}")
    case "$shell_name" in
      zsh) files="$HOME/.zshrc" ;;
      fish) files="$HOME/.config/fish/config.fish" ;;
      *) files="$HOME/.bashrc" ;;
    esac
  fi
  echo "$files"
}

# rc files to touch when *uninstalling*: only ones that actually exist.
rc_files_existing() {
  files=""
  for f in "$HOME/.bashrc" "$HOME/.zshrc" "$HOME/.config/fish/config.fish"; do
    if [ -f "$f" ]; then files="$files $f"; fi
  done
  echo "$files"
}

append_block() {
  # append_block <file> <bash|zsh|fish>
  file="$1"
  sh_name="$2"
  if grep -qF "$MARKER_BEGIN" "$file" 2>/dev/null; then
    log "  already configured: $file"
    return
  fi
  mkdir -p "$(dirname "$file")"
  {
    printf '\n%s\n' "$MARKER_BEGIN"
    if [ "$sh_name" = fish ]; then
      printf 'magic init fish | source\n'
    else
      printf 'eval "$(magic init %s)"\n' "$sh_name"
    fi
    printf '%s\n' "$MARKER_END"
  } >>"$file"
  log "  updated: $file"
}

remove_block() {
  file="$1"
  if ! grep -qF "$MARKER_BEGIN" "$file" 2>/dev/null; then
    return
  fi
  tmp=$(mktemp)
  awk -v begin="$MARKER_BEGIN" -v end="$MARKER_END" '
    $0 == begin { skip=1 }
    skip != 1 { print }
    $0 == end { skip=0 }
  ' "$file" >"$tmp"
  mv "$tmp" "$file"
  log "  removed integration block from: $file"
}

setup_shell_integration() {
  log ""
  log "Setting up shell integration for magic..."
  for f in $(rc_files_for_install); do
    case "$f" in
      */config.fish) append_block "$f" fish ;;
      */.zshrc) append_block "$f" zsh ;;
      *) append_block "$f" bash ;;
    esac
  done
}

name_files() {
  # sets what depends on $version and $target
  version_num="${version#v}"
  name="magic-${version_num}-${target}"
  archive="${name}.tar.gz"
  sumfile="${archive}.sha256"
  base_url="${MAGIC_DOWNLOAD_BASE:-https://github.com/${REPO}/releases/download/${version}}"
}

do_install() {
  need tar
  need uname

  target=$(detect_target)
  version=$(resolve_version)
  name_files

  tmpdir=$(mktemp -d)
  trap 'rm -rf "$tmpdir"' EXIT

  log "Downloading ${archive} (${version})..."
  if ! fetch "${base_url}/${archive}" "${tmpdir}/${archive}"; then
    # A new release gets its files only once they are built, which can take an hour.
    [ -z "$VERSION" ] || die "cannot download ${archive}"
    newest="$version"
    version=$(previous_version "$target")
    { [ -n "$version" ] && [ "$version" != "$newest" ]; } || die "cannot download ${archive}"
    name_files
    log "${newest} has no files yet. Downloading ${archive} (${version})..."
    fetch "${base_url}/${archive}" "${tmpdir}/${archive}"
  fi
  fetch "${base_url}/${sumfile}" "${tmpdir}/${sumfile}"
  sha256_check "${tmpdir}/${archive}" "${tmpdir}/${sumfile}"

  log "Extracting..."
  tar -xzf "${tmpdir}/${archive}" -C "$tmpdir"

  [ -f "${tmpdir}/${name}/magic" ] || die "archive did not contain ${name}/magic"
  mkdir -p "$INSTALL_DIR" || die "cannot create ${INSTALL_DIR} (set MAGIC_INSTALL_DIR to a writable directory)"
  [ -w "$INSTALL_DIR" ] || die "${INSTALL_DIR} is not writable (set MAGIC_INSTALL_DIR to a directory you own)"
  previous=""
  if [ -x "${INSTALL_DIR}/magic" ]; then
    previous=$("${INSTALL_DIR}/magic" --version 2>/dev/null || true)
  fi
  # Copy beside, then rename: safe to re-run while magic is running.
  cp "${tmpdir}/${name}/magic" "${INSTALL_DIR}/.magic.new.$$"
  chmod +x "${INSTALL_DIR}/.magic.new.$$"
  mv -f "${INSTALL_DIR}/.magic.new.$$" "${INSTALL_DIR}/magic"
  if [ -f "${tmpdir}/${name}/magic-palette" ]; then
    cp "${tmpdir}/${name}/magic-palette" "${INSTALL_DIR}/.magic-palette.new.$$"
    chmod +x "${INSTALL_DIR}/.magic-palette.new.$$"
    mv -f "${INSTALL_DIR}/.magic-palette.new.$$" "${INSTALL_DIR}/magic-palette"
    log "Installed magic-palette (desktop command palette) to ${INSTALL_DIR}"
  fi
  for l in $LINKS; do
    ln -sf magic "${INSTALL_DIR}/${l}"
  done
  # The binary knows its own alias list (newer than this script's).
  "${INSTALL_DIR}/magic" update --link >/dev/null 2>&1 || true

  previous="${previous#magic }"
  if [ "$previous" = "$version_num" ]; then
    log "magic ${version_num} was already installed; refreshed ${INSTALL_DIR}"
  elif [ -n "$previous" ]; then
    log "Upgraded (${previous} -> ${version_num}) in ${INSTALL_DIR}"
  else
    log "Installed magic ${version_num} (+ ${LINKS}) to ${INSTALL_DIR}"
  fi

  case ":$PATH:" in
    *":$INSTALL_DIR:"*) ;;
    *)
      log ""
      err "warning: ${INSTALL_DIR} is not on your PATH"
      log "  add this to your shell rc file:"
      log "    export PATH=\"${INSTALL_DIR}:\$PATH\""
      ;;
  esac

  if [ "$NO_SHELL" -eq 1 ]; then
    log ""
    log "Shell integration skipped (--no-shell). Add this to your shell rc file"
    log "so 'ee'/'eee' work without a manual eval:"
    print_snippet
  else
    setup_shell_integration
  fi

  log ""
  log "Next steps:"
  step=1
  case ":$PATH:" in
    *":$INSTALL_DIR:"*) ;;
    *)
      log "  ${step}. add ${INSTALL_DIR} to your PATH (see above)"
      step=$((step + 1))
      ;;
  esac
  log "  ${step}. open a new shell (or run: exec \$SHELL) so ee/eee are available"
  step=$((step + 1))
  log "  ${step}. run: magic doctor    (checks setup and optional dependencies)"
  log ""
  log "Update later with: magic update"
}

do_uninstall() {
  for bin in magic magic-palette $LINKS; do
    if [ -e "${INSTALL_DIR}/${bin}" ] || [ -L "${INSTALL_DIR}/${bin}" ]; then
      rm -f "${INSTALL_DIR}/${bin}"
      log "removed ${INSTALL_DIR}/${bin}"
    fi
  done

  for f in $(rc_files_existing); do
    remove_block "$f"
  done

  rm -rf "${XDG_CACHE_HOME:-$HOME/.cache}/magic"
  log "Uninstalled. Open a new shell to drop the ee/eee functions."
}

main() {
  if [ "$UNINSTALL" -eq 1 ]; then
    do_uninstall
    exit 0
  fi
  do_install
}

main
