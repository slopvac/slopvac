#!/usr/bin/env bash
# SCRATCH (scratch/perf-profile, bead slopvac-8l4.14.87): steps of the profiling
# workflow. Usage: profile_ci.sh <step> [args]. Never lands.
set -uo pipefail

FIX=scripts/perf/fixtures
T="$RUNNER_TEMP"
O="$T/out"
mkdir -p "$O"
BENCH=(python3 scripts/perf/binary_bench.py run)
HELPER=(python3 scripts/perf/profile_helper.py)
LINT_FIXTURE=(lint --config "$FIX/slopvac.toml" "$FIX/clean.md")
LINT_README=(lint --config "$FIX/slopvac.toml" "$FIX/readme.md")
RULES_JSON=(rules --config "$FIX/slopvac.toml" --format json)

env_bench() {
  local b="$T/slopvac-release"
  for round in 1 2; do
    "${BENCH[@]}" --binary "$b" --output "$O/env-default-$round.json"
    MALLOC_ARENA_MAX=1 "${BENCH[@]}" --binary "$b" \
      --output "$O/env-arena1-$round.json"
    env -u CI "${BENCH[@]}" --binary "$b" \
      --output "$O/env-noci-update-$round.json"
    env -u CI SLOPVAC_NO_UPDATE_CHECK=1 "${BENCH[@]}" --binary "$b" \
      --output "$O/env-noci-noupdate-$round.json"
  done
}

elf_facts() {
  local b=$1
  ls -l "$b"
  size -A "$b" | sort -k2 -n -r | head -25
  echo "--- max GLIBC symbol versions"
  objdump -T "$b" | grep -o 'GLIBC_[0-9A-Z_.]*' | sort -V | uniq | tail -4
  echo "--- dynamic relocations"
  readelf -d "$b" | grep -Ei 'RELR|RELA|FLAGS'
  readelf -S -W "$b" \
    | grep -E '\.rela?\.dyn|\.relr|\.data\.rel\.ro|\.text|\.rodata'
}

prof_one() {
  local perf=$1 name=$2
  shift 2
  local b="$T/slopvac-sym" data="$T/$name.data"
  "$perf" stat -r 10 -e task-clock,page-faults,context-switches \
    -- "$b" "$@" >/dev/null 2>"$O/perf-stat-$name.txt"
  "$perf" record -F 1999 --call-graph dwarf,65528 -o "$data" -- \
    bash -c 'for i in 1 2 3 4 5 6 7 8 9 10; do "$0" "$@" >/dev/null 2>&1; done' \
    "$b" "$@"
  "$perf" report -i "$data" --stdio --no-children -g none --sort dso,sym \
    --percent-limit 0.3 >"$O/perf-self-$name.txt" 2>/dev/null
  "$perf" report -i "$data" --stdio --children -g none --sort sym \
    --percent-limit 1.5 >"$O/perf-incl-$name.txt" 2>/dev/null
  "$perf" report -i "$data" --stdio --no-children -g none --sort dso \
    >"$O/perf-dso-$name.txt" 2>/dev/null
  "$perf" script -i "$data" -F comm,ip,sym,dso 2>/dev/null \
    | gzip >"$O/script-$name.txt.gz"
}

perf_all() {
  local perf
  perf=$(ls /usr/lib/linux-tools/*/perf | head -1)
  prof_one "$perf" lint-fixture "${LINT_FIXTURE[@]}"
  prof_one "$perf" lint-readme "${LINT_README[@]}"
  prof_one "$perf" rules-json "${RULES_JSON[@]}"
  prof_one "$perf" version --version
}

rss_all() {
  local b n f
  for b in "$T/slopvac-release" "$T/slopvac-sym"; do
    n=$(basename "$b")
    "${HELPER[@]}" peak 15 "$b" "${LINT_FIXTURE[@]}" \
      >"$O/smaps-peak-lint-fixture-$n.json"
    "${HELPER[@]}" peak 15 "$b" --version >"$O/smaps-peak-version-$n.json"
    "${HELPER[@]}" peak 15 "$b" "${LINT_README[@]}" \
      >"$O/smaps-peak-lint-readme-$n.json"
  done
  b="$T/slopvac-sym"
  heaptrack --record-only -o "$T/ht-lint" "$b" "${LINT_FIXTURE[@]}" \
    >/dev/null 2>&1
  f=$(ls "$T"/ht-lint*.zst "$T"/ht-lint*.gz 2>/dev/null | head -1)
  heaptrack_print -f "$f" --print-peaks 1 --print-allocators 1 \
    --print-temporary 0 --print-leaks 0 --peak-limit 30 --sub-peak-limit 8 \
    >"$O/heaptrack-lint-fixture.txt" 2>&1
  heaptrack_print -f "$f" --print-flamegraph "$O/heaptrack-peak-folded.txt" \
    --flamegraph-cost-type peak >/dev/null 2>&1
  tail -20 "$O/heaptrack-lint-fixture.txt"
}

bloat() {
  cargo install cargo-bloat --locked
  cargo bloat --release --locked -p slopvac --bin slopvac --crates -n 60 \
    >"$O/bloat-crates.txt" 2>&1
  cargo bloat --release --locked -p slopvac --bin slopvac -n 60 \
    >"$O/bloat-functions.txt" 2>&1
  cargo tree -d -e normal -p slopvac --locked >"$O/tree-duplicates.txt" 2>&1
}

variant_bench() {
  local v=$1 b
  for round in $(seq 1 "${ROUNDS:-2}"); do
    "${BENCH[@]}" --binary "$T/slopvac-base" --output "$O/$v-base-$round.json"
    "${BENCH[@]}" --binary "$T/slopvac-variant" \
      --output "$O/$v-variant-$round.json"
  done
  for b in base variant; do
    { echo "== $b"; elf_facts "$T/slopvac-$b"; } >>"$O/$v-elf.txt" 2>&1
    "${HELPER[@]}" peak 15 "$T/slopvac-$b" "${LINT_FIXTURE[@]}" \
      >"$O/$v-smaps-$b.json"
  done
}

case "$1" in
  env-bench) env_bench ;;
  elf) elf_facts "$T/slopvac-release" >"$O/elf-release.txt" 2>&1 ;;
  perf) perf_all ;;
  rss) rss_all ;;
  bloat) bloat ;;
  variant-bench) variant_bench "$2" ;;
  *) echo "unknown step: $1" >&2; exit 2 ;;
esac
