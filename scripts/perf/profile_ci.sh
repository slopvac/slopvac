#!/usr/bin/env bash
# SCRATCH (bead slopvac-8l4.14.87): same-job A/B of two release binaries. Never lands.
set -uo pipefail

FIX=scripts/perf/fixtures
T="$RUNNER_TEMP"
O="$T/out"
mkdir -p "$O"
BENCH=(python3 scripts/perf/binary_bench.py run)
HELPER=(python3 scripts/perf/profile_helper.py)
LINT_FIXTURE=(lint --config "$FIX/slopvac.toml" "$FIX/clean.md")

word_ab() {
  local round b
  for round in 1 2 3; do
    "${BENCH[@]}" --binary "$T/slopvac-base" --output "$O/base-$round.json"
    "${BENCH[@]}" --binary "$T/slopvac-variant" --output "$O/variant-$round.json"
  done
  for round in 1 2 3; do
    echo "== round $round"
    python3 scripts/perf/binary_bench.py compare "$O/base-$round.json" "$O/variant-$round.json"
  done | tee "$O/compare.txt"
  for b in base variant; do
    "${HELPER[@]}" peak 15 "$T/slopvac-$b" "${LINT_FIXTURE[@]}" >"$O/smaps-$b.json"
  done
  # Lint output must not change: diff the JSON of both binaries over many documents.
  mapfile -t docs < <(find docs crates packages scripts/perf/fixtures README.md -name '*.md' 2>/dev/null | sort | head -600)
  echo "documents: ${#docs[@]}" | tee "$O/diff.txt"
  for b in base variant; do
    "$T/slopvac-$b" lint --config "$FIX/slopvac.toml" --format json "${docs[@]}" >"$O/lint-$b.json" 2>"$O/lint-$b.err"
    echo "$b exit $?" | tee -a "$O/diff.txt"
  done
  if cmp -s "$O/lint-base.json" "$O/lint-variant.json"; then
    echo "LINT OUTPUT IDENTICAL ($(wc -c <"$O/lint-base.json") bytes)" | tee -a "$O/diff.txt"
  else
    echo "LINT OUTPUT DIFFERS" | tee -a "$O/diff.txt"
    diff "$O/lint-base.json" "$O/lint-variant.json" | head -50 | tee -a "$O/diff.txt"
  fi
  for b in base variant; do
    "$T/slopvac-$b" rules --config "$FIX/slopvac.toml" --format json >"$O/rules-$b.json" 2>&1
  done
  cmp -s "$O/rules-base.json" "$O/rules-variant.json" && echo "RULES JSON IDENTICAL" | tee -a "$O/diff.txt" || echo "RULES JSON DIFFERS" | tee -a "$O/diff.txt"
}

case "$1" in
  word-ab) word_ab ;;
  *) echo "unknown step: $1" >&2; exit 2 ;;
esac
