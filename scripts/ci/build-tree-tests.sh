#!/usr/bin/env bash
# Runs the test binaries that need the build tree (BUILD_TREE_TESTS in test.yml) for the
# packages in the affected scope. Usage:
#   build-tree-tests.sh <profile>
# Environment:
#   RUST_AFFECTED     `--workspace` or `-p NAME` pairs (rust_scope.py)
#   BUILD_TREE_TESTS  nextest filter of `binary_id(PACKAGE::TEST)` terms joined by `|`
# nextest's -E filters what runs, not what cargo builds, so the binaries are also passed as
# cargo target selectors (-p PACKAGE --test TEST): cargo then compiles those four test
# targets and their dependencies, and no other test target. When no affected package has
# such a binary, nothing builds or runs.
set -euo pipefail
[ "$#" -eq 1 ] || { echo "usage: $0 <profile>" >&2; exit 2; }
profile=$1

read -r -a affected <<<"${RUST_AFFECTED:?}"
packages=()
if [ "${affected[*]}" != --workspace ]; then
  [ $(( ${#affected[@]} % 2 )) -eq 0 ] || { echo "malformed RUST_AFFECTED: $RUST_AFFECTED" >&2; exit 2; }
  for ((i = 0; i < ${#affected[@]}; i += 2)); do
    [ "${affected[i]}" = -p ] || { echo "malformed RUST_AFFECTED: $RUST_AFFECTED" >&2; exit 2; }
    packages+=("${affected[i + 1]}")
  done
fi

ids=$(grep -oE 'binary_id\([^)]*\)' <<<"${BUILD_TREE_TESTS:?}" | sed -E 's/^binary_id\((.*)\)$/\1/' | awk '!seen[$0]++')
[ -n "$ids" ] || { echo "BUILD_TREE_TESTS names no binary_id" >&2; exit 2; }

selectors=()
while read -r id; do
  package=${id%%::*}
  test=${id#*::}
  [ -n "$package" ] && [ -n "$test" ] && [ "$package" != "$id" ] \
    || { echo "malformed binary_id: $id" >&2; exit 2; }
  selected=0
  if [ "${#packages[@]}" -eq 0 ]; then
    selected=1
  else
    for p in "${packages[@]}"; do [ "$p" = "$package" ] && selected=1; done
  fi
  [ "$selected" -eq 1 ] && selectors+=(-p "$package" --test "$test")
done <<<"$ids"

if [ "${#selectors[@]}" -eq 0 ]; then
  echo "No affected package has a test binary that needs the build tree; nothing to run."
  exit 0
fi
exec cargo nextest run "${selectors[@]}" --locked --profile "$profile" --no-tests=pass \
  -E "$BUILD_TREE_TESTS"
