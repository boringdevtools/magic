#!/bin/sh
# Checks shell-bench.sh output read from stdin (fixture history + aliases, no tools needed):
#   SHELL_BENCH_HIST=tests/fixtures/shell-bench/history.txt \
#   SHELL_BENCH_ALIASES=tests/fixtures/shell-bench/aliases.txt \
#   SHELL_BENCH_NO_HYPERFINE=1 SHELL_BENCH_RUNS=3 bash scripts/shell-bench.sh | bash scripts/shell-bench.test.sh
set -eu

out=$(cat)
printf '%s\n' "$out"
tab=$(printf '\t')
fail=0
check() {
  printf '%s\n' "$out" | grep -q "$1" || {
    echo "FAIL: $1" >&2
    fail=1
  }
}
check "^for${tab}2\$"
check "^if${tab}1\$"
check "^while${tab}0\$"
check "^case${tab}0\$"
check "^\[\[${tab}1\$"
check "^<<${tab}1\$"
check "^\\\$((${tab}1\$"
check "^gst${tab}3\$"
check "^\(zsh_i_c_exit\|msh\|starship_prompt\)${tab}\(skipped\|[0-9]*${tab}[0-9]*\)\$"
[ "$fail" = 0 ] && echo ok
exit "$fail"
