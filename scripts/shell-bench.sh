#!/bin/sh
# Shell measurements for the msh baseline (docs/plans/shell-3-plan.md, T1). No network.
# Output: `name<TAB>median_ms<TAB>p90_ms`, `name<TAB>count`, or `name<TAB>skipped` per line.
# Env: SHELL_BENCH_RUNS (default 30), SHELL_BENCH_NO_HYPERFINE=1 (force the plain loop).
set -eu

# One measured command per key; hyperfine and the plain loop both call `--run <key>`.
run_key() {
  case $1 in
    zsh_i_c_exit) zsh -i -c exit ;;
    zsh_first_prompt) script -qec 'zsh -i -c exit' /dev/null </dev/null ;;
    msh) MSH_EXIT_AT_PROMPT=1 script -qec msh /dev/null </dev/null ;;
    starship_prompt) STARSHIP_SHELL=zsh starship prompt ;;
    *) return 2 ;;
  esac
}
if [ "${1:-}" = "--run" ]; then
  run_key "${2:-}"
  exit $?
fi

self=$0
runs=${SHELL_BENCH_RUNS:-30}
tab=$(printf '\t')
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

have() { command -v "$1" >/dev/null 2>&1; }
skip() { printf '%s%sskipped\n' "$1" "$tab"; }

# stdin: one duration in ms per line -> "median<TAB>p90"
stats() {
  sort -n | awk -v t="$tab" '
    { v[NR] = $1 }
    END {
      if (NR == 0) { print "0" t "0"; exit }
      m = int((NR + 1) / 2); p = int((NR * 9 + 9) / 10); if (p < 1) p = 1
      printf "%d%s%d\n", v[m], t, v[p]
    }'
}

# bench <key>: key doubles as the output name
bench() {
  name=$1
  if have hyperfine && [ -z "${SHELL_BENCH_NO_HYPERFINE:-}" ]; then
    if hyperfine --warmup 3 --runs "$runs" --style none --export-json "$tmp/h.json" "sh $self --run $name" >/dev/null 2>&1; then
      tr -d ' \n' <"$tmp/h.json" | sed 's/.*"times":\[\([^]]*\)\].*/\1/' | tr ',' '\n' |
        awk '{ printf "%d\n", $1 * 1000 }' | stats | sed "s/^/$name$tab/"
      return
    fi
  fi
  : >"$tmp/t"
  i=0
  while [ "$i" -lt "$runs" ]; do
    s=$(date +%s%N)
    run_key "$name" >/dev/null 2>&1 || true
    e=$(date +%s%N)
    echo $(((e - s) / 1000000)) >>"$tmp/t"
    i=$((i + 1))
  done
  stats <"$tmp/t" | sed "s/^/$name$tab/"
}

# --- startup timings ---
if have zsh; then
  bench zsh_i_c_exit
  if have script; then
    bench zsh_first_prompt
  else
    skip zsh_first_prompt
  fi
else
  skip zsh_i_c_exit
  skip zsh_first_prompt
fi

if have msh && have script; then
  bench msh
else
  skip msh
fi

if have starship; then
  bench starship_prompt
else
  skip starship_prompt
fi

# --- history analysis ---
# Test overrides: SHELL_BENCH_HIST (one command per line), SHELL_BENCH_ALIASES (one alias name per line).
hist="$tmp/hist"
: >"$hist"
aliases="$tmp/aliases"
: >"$aliases"
if [ -n "${SHELL_BENCH_HIST:-}" ]; then
  hist=$SHELL_BENCH_HIST
elif have atuin; then
  atuin history list --cmd-only >"$hist" 2>/dev/null || : >"$hist"
elif [ -n "${HISTFILE:-}" ] && [ -r "$HISTFILE" ]; then
  # zsh extended history: `: 123:0;cmd`
  sed 's/^: [0-9]*:[0-9]*;//' "$HISTFILE" >"$hist"
fi

if [ -s "$hist" ]; then
  for kw in for if while case; do
    printf '%s%s%s\n' "$kw" "$tab" "$(grep -c "^[[:space:]]*$kw[[:space:]]" "$hist" || true)"
  done
  printf '%s%s%s\n' '[[' "$tab" "$(grep -c '^[[:space:]]*\[\[' "$hist" || true)"
  printf '%s%s%s\n' '<<' "$tab" "$(grep -c '<<' "$hist" || true)"
  printf '%s%s%s\n' '$((' "$tab" "$(grep -c '\$((' "$hist" || true)"

  if [ -n "${SHELL_BENCH_ALIASES:-}" ]; then
    aliases=$SHELL_BENCH_ALIASES
  elif have zsh; then
    zsh -ic alias 2>/dev/null | sed "s/^alias //; s/=.*//" | sort -u >"$aliases" || : >"$aliases"
  fi
  if [ -s "$aliases" ]; then
    awk '{ print $1 }' "$hist" | sort | uniq -c | sort -rn |
      awk -v t="$tab" 'NR == FNR { a[$1] = 1; next } ($2 in a) { print $2 t $1 }' "$aliases" - |
      head -n 30
  fi
else
  skip history
fi
