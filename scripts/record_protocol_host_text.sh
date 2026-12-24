#!/usr/bin/env bash
# Record the host snapshot that crates/slopvac-plugins/tests/it/protocol_host_text.rs compares with,
# from the host of the merge base, before the slopvac-plugin core existed.
#
# Usage: scripts/record_protocol_host_text.sh [<base-commit>]
#        scripts/record_protocol_host_text.sh --stage <tree>
#        scripts/record_protocol_host_text.sh --collect <tree> <root>
#
# The script checks out <base-commit> (default: the merge base 8522b3cc of the slopvac-plugin
# core, PR #1625) in a scratch worktree, puts the current tree's host harness and corpus over
# that host, adds insta as a dev-dependency there, and runs the test once with
# INSTA_UPDATE=always. It copies the recorded snapshot into tests/it/snapshots/ of the current
# tree and removes the scratch worktree. The harness uses no slopvac-plugin item, so it builds
# against the old host unchanged.
#
# The current tree holds the harness as modules of the crate's one `it` test binary
# (tests/it/acceptance/, tests/it/protocol_host_text.rs). The base predates that binary, so the
# script stages them in the layout of its time: tests/acceptance/ and a tests/protocol_host_text.rs
# target that declares its own `common` and `acceptance` modules. The test there records
# snapshots/protocol_host_text__host_text.snap; here it reads it/snapshots/it__protocol_host_text__host_text.snap.
# `--stage` and `--collect` run only those two steps, against a tree you give; `--stage` refuses
# the current checkout.
#
# Run it once when the baseline is set, or again only for a reviewed change of host text; then
# review and commit the .snap diff. The test itself never writes the snapshot.
set -euo pipefail

root="$(git rev-parse --show-toplevel)"
tests=crates/slopvac-plugins/tests
base_snap=snapshots/protocol_host_text__host_text.snap
snap=it/snapshots/it__protocol_host_text__host_text.snap

# Put the current harness and corpus over the tests of the tree at $1, in the historical layout.
# It refuses the current tree, or any path that resolves to its tests, before it changes anything:
# staging there would delete the fixtures it copies from.
stage() {
  local tree=$1 here src
  here="$(cd "$tree" && pwd -P)"
  src="$(cd "$root/$tests" && pwd -P)"
  if [[ "$here" == "$(cd "$root" && pwd -P)" ]] ||
    { [[ -d "$tree/$tests" ]] && [[ "$(cd "$tree/$tests" && pwd -P)" == "$src" ]]; }; then
    echo "error: --stage needs a tree other than the current checkout $root" >&2
    exit 1
  fi
  mkdir -p "$tree/$tests/fixtures"
  rm -rf "${tree:?}/$tests/fixtures/protocol-acceptance" "${tree:?}/$tests/acceptance"
  cp -R "$root/$tests/fixtures/protocol-acceptance" "$tree/$tests/fixtures/"
  cp "$root/$tests/fixtures/protocol-acceptance-plugin.py" "$tree/$tests/fixtures/"
  cp -R "$root/$tests/it/acceptance" "$tree/$tests/"
  # In the `it` binary the root declares the modules; a target of its own declares them itself.
  local use='use crate::acceptance;'
  if [[ "$(grep -cxF "$use" "$root/$tests/it/protocol_host_text.rs")" != 1 ]]; then
    echo "error: $tests/it/protocol_host_text.rs must hold exactly one line '$use'" >&2
    exit 1
  fi
  awk -v use="$use" '$0 == use { print "mod common;"; print ""; print "mod acceptance;"; next } { print }' \
    "$root/$tests/it/protocol_host_text.rs" >"$tree/$tests/protocol_host_text.rs"
  rm -f "$tree/$tests/$base_snap"
}

# Copy the snapshot recorded in the tree at $1 to the current layout under the root $2.
collect() {
  local tree=$1 dest=$2
  mkdir -p "$(dirname "$dest/$tests/$snap")"
  cp "$tree/$tests/$base_snap" "$dest/$tests/$snap"
}

case "${1:-}" in
  --stage)
    stage "${2:?usage: --stage <tree>}"
    exit 0
    ;;
  --collect)
    collect "${2:?usage: --collect <tree> <root>}" "${3:?usage: --collect <tree> <root>}"
    exit 0
    ;;
esac

base="${1:-8522b3ccedc490d9840f9005181edd626e4fe8cf}"
scratch="$(mktemp -d)"
tree="$scratch/base"

cleanup() {
  git -C "$root" worktree remove --force "$tree" 2>/dev/null || true
  rm -rf "$scratch"
}
trap cleanup EXIT

git -C "$root" worktree add --detach "$tree" "$base"
stage "$tree"

(
  cd "$tree"
  cargo add --quiet --dev --package slopvac-plugins insta
  INSTA_UPDATE=always CARGO_TARGET_DIR="$scratch/target" \
    cargo test --package slopvac-plugins --test protocol_host_text
)

collect "$tree" "$root"
printf 'recorded %s from the host at %s\n' "$tests/$snap" "$(git -C "$root" rev-parse --short "$base")"
