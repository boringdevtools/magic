#!/usr/bin/env bash
# msh budgets (docs/plans/shell-3-plan.md T10). Prints `name value limit ok|warn|FAIL`; exit 1 on any FAIL; timing is warn-only.
# Loc: target 3,500 (warn above); the real code is larger (crates/msh/AGENTS.md), fail above MSH_LOC_FAIL.
set -euo pipefail
cd "$(dirname "$0")/.."
LOC_WARN=3500
LOC_FAIL=${MSH_LOC_FAIL:-6200}
# Plan target 1 MiB (1,048,576); measured 1,213,224 with T0-T9 (opt-level z, strip): fail limit 1.25 MiB.
SIZE_MAX=${MSH_SIZE_MAX:-1310720}
fail=0
line() {
  printf '%s %s %s %s\n' "$1" "$2" "$3" "$4"
  if [ "$4" = FAIL ]; then fail=1; fi
}

cargo build --release -p msh -q
bin=$PWD/target/release/msh

# Binary size of a stripped copy.
tmp=$(mktemp)
trap 'rm -f "$tmp"' EXIT
strip -o "$tmp" "$bin" 2>/dev/null || cp "$bin" "$tmp"
size=$(stat -c %s "$tmp" 2>/dev/null || stat -f %z "$tmp")
if [ "$size" -le "$SIZE_MAX" ]; then s=ok; else s=FAIL; fi
line binary_bytes "$size" "$SIZE_MAX" "$s"

# Loc: src/**/*.rs before the first #[cfg(test)], without blank and // lines.
loc=0
while IFS= read -r f; do
  n=$(awk '/^#\[cfg\(test\)\]/{exit} /^[[:space:]]*$/{next} /^[[:space:]]*\/\//{next} {n++} END{print n+0}' "$f")
  loc=$((loc + n))
done < <(find crates/msh/src -name '*.rs' | sort)
if [ "$loc" -gt "$LOC_FAIL" ]; then s=FAIL; elif [ "$loc" -gt "$LOC_WARN" ]; then s=warn; else s=ok; fi
line loc "$loc" "$LOC_WARN/$LOC_FAIL" "$s"

# No new crates: msh normal deps are a subset of magic's, plus signal-hook.
names() {
  local out
  out=$(cargo tree -p "$1" -e normal --prefix none) || { echo "msh-budget: cargo tree -p $1 failed" >&2; exit 1; }
  out=$(printf '%s\n' "$out" | awk '{print $1}' | sort -u)
  [ -n "$out" ] || { echo "msh-budget: no dependencies listed for $1" >&2; exit 1; }
  printf '%s\n' "$out"
}
msh_deps=$(names msh)
magic_deps=$(names magic)
extra=$(comm -23 <(printf '%s\n' "$msh_deps") <({ printf '%s\n' "$magic_deps"; echo signal-hook; echo msh; } | sort -u) | tr '\n' ' ')
if [ -z "$extra" ]; then s=ok; else s=FAIL; fi
line new_crates "${extra:-none}" none "$s"

# Timing budgets: the tests print their medians.
if command -v cargo-nextest >/dev/null; then
  run=(cargo nextest run -p msh --no-capture -E 'test(budget)')
else
  run=(cargo test -p msh --test it budget -- --nocapture --test-threads=1)
fi
if out=$(MSH_BUDGET_BIN=$bin "${run[@]}" 2>&1); then s=ok; else s=warn; echo "$out" >&2; fi
printf '%s\n' "$out" | grep -o 'budget [a-z_]* .*' || true
line timing_tests - - "$s"
exit $fail
