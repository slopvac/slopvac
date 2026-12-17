#!/usr/bin/env bash
# Regression for the startup check of `config_extends`: on a case-folding TMPDIR the BUILT
# target must exit 2 with a TMPDIR hint on stderr and leave no `crash-*` artifact. An `exit` in
# the input callback is a crash to libFuzzer, so this runs the real binary under libFuzzer.
#
# Run it on a case-insensitive volume (the macOS default): `bash fuzz/check_case_folding.sh`.
# On a case-sensitive TMPDIR it exits 77 (skipped), because there is nothing to refuse.
set -u
root=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d) || exit 1
trap 'rm -rf -- "$work"' EXIT
touch "$work/CaseProbe"
if [ -e "$work/caseprobe" ]; then folds=1; else folds=0; fi
rm -f "$work/CaseProbe"
if [ "$folds" = 0 ]; then
  echo "skip: TMPDIR volume is case-sensitive" >&2
  exit 77
fi
mkdir "$work/cwd" "$work/tmp" || exit 1
cd "$root" || exit 1
TMPDIR="$work/tmp" cargo +nightly fuzz build config_extends >"$work/build.log" 2>&1 \
  || { cat "$work/build.log" >&2; echo "FAIL: build" >&2; exit 1; }
bin=$(find "$root/fuzz/target" -type f -path '*/release/config_extends' | head -n1)
[ -n "$bin" ] || { echo "FAIL: built target not found" >&2; exit 1; }
cd "$work/cwd" || exit 1
TMPDIR="$work/tmp" "$bin" -runs=1 >"$work/out" 2>"$work/err"
status=$?
fail=0
if [ "$status" != 2 ]; then echo "FAIL: exit status $status, want 2" >&2; fail=1; fi
grep -q 'TMPDIR' "$work/err" || { echo "FAIL: no TMPDIR hint on stderr" >&2; fail=1; }
[ -z "$(find "$work/cwd" -name 'crash-*')" ] || { echo "FAIL: crash-* in cwd" >&2; fail=1; }
[ -z "$(ls -A "$work/tmp")" ] || { echo "FAIL: scratch left in TMPDIR" >&2; fail=1; }
[ "$fail" = 0 ] && echo "ok: exit 2, TMPDIR hint, no crash artifact, no leftover scratch"
exit "$fail"
