#!/usr/bin/env bash
# Screenshots of the main vv screens (tmux capture -> chromium): scripts/vv-screenshots.sh [OUTDIR]
# Default OUTDIR docs/screenshots/vv. Needs tmux, git, python3, node with playwright. SCALE=2 for docs.
set -euo pipefail
root=$(git rev-parse --show-toplevel)
out=${1:-$root/docs/screenshots/vv}
mkdir -p "$out"
cargo build -q -p vv --manifest-path "$root/Cargo.toml"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
d=$tmp/demo
mkdir -p "$d/src/api" "$d/web" "$d/tests"
cp "$root/crates/vv/src/hl/cache.rs" "$d/src/cache.rs"
cp "$root/crates/vv/src/search/fuzzy.rs" "$d/src/fuzzy.rs"
cp "$root/crates/vv/src/fsx/tree.rs" "$d/src/api/tree.rs"
printf '[package]\nname = "demo"\nversion = "0.1.0"\nedition = "2024"\n' >"$d/Cargo.toml"
printf '{\n  "scripts": { "dev": "vite", "build": "vite build", "test": "vitest run" }\n}\n' >"$d/package.json"
printf 'mod cache;\nmod fuzzy;\n\nfn main() {\n    println!("hello");\n}\n' >"$d/src/main.rs"
printf '# demo\n\nA small project.\n' >"$d/README.md"
printf 'export const answer: number = 42; // ok\n' >"$d/web/app.ts"
printf '#[test]\nfn ok() {}\n' >"$d/tests/it.rs"
git -C "$d" init -q -b main
git -C "$d" add -A
git -C "$d" -c user.name=Demo -c user.email=demo@example.com commit -qm "first version"
printf '# notes\n' >"$d/notes.md"
python3 - "$d" <<'E'
import sys
p = sys.argv[1] + "/src/cache.rs"
L = open(p).read().split("\n")
L[11] += " (demo change)"
del L[29]
L[39:39] = ["    // added line one", "    // added line two"]
open(p, "w").write("\n".join(L))
p = sys.argv[1] + "/web/app.ts"
s = open(p).read().replace("42", "43")
open(p, "w").write(s)
E
s() {
  n=$1
  shift
  VV="$root/target/debug/vv" python3 "$root/scripts/vv-shot.py" "$out/$n.png" 110 30 "$d" "$@" &
}
s start . '~0.5'
s editor src/cache.rs L:32j '~0.5'
s which src/cache.rs Space '~0.5'
s files src/cache.rs Space f '~0.4' L:ca '~0.5'
wait
s panel src/cache.rs Space g '~1'
s hunk src/cache.rs 'L:]c' '~0.3' Space h '~0.5'
s help src/cache.rs F1 '~0.5'
s symbols src/cache.rs Space f '~0.3' L:fuzzy Enter '~0.4' Space s '~0.6'
wait
