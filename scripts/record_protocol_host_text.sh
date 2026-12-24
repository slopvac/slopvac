#!/usr/bin/env bash
# Record the host snapshot that crates/slopvac-plugins/tests/it/protocol_host_text.rs compares with,
# from the host of the merge base, before the slopvac-plugin core existed.
#
# Usage: scripts/record_protocol_host_text.sh [<base-commit>]
#
# The script checks out <base-commit> (default: the merge base 8522b3cc of the slopvac-plugin
# core, PR #1625) in a scratch worktree, puts the current tree's host harness
# (tests/acceptance/, tests/protocol_host_text.rs) and corpus over that host, adds insta as a
# dev-dependency there, and runs the test once with INSTA_UPDATE=always. It copies the recorded
# snapshot into tests/snapshots/ of the current tree and removes the scratch worktree. The
# harness uses no slopvac-plugin item, so it builds against the old host unchanged.
#
# Run it once when the baseline is set, or again only for a reviewed change of host text; then
# review and commit the .snap diff. The test itself never writes the snapshot.
set -euo pipefail

base="${1:-8522b3ccedc490d9840f9005181edd626e4fe8cf}"
root="$(git rev-parse --show-toplevel)"
tests=crates/slopvac-plugins/tests
snap=snapshots/protocol_host_text__host_text.snap
scratch="$(mktemp -d)"
tree="$scratch/base"

cleanup() {
  git -C "$root" worktree remove --force "$tree" 2>/dev/null || true
  rm -rf "$scratch"
}
trap cleanup EXIT

git -C "$root" worktree add --detach "$tree" "$base"

rm -rf "${tree:?}/$tests/fixtures/protocol-acceptance"
cp -R "$root/$tests/fixtures/protocol-acceptance" "$tree/$tests/fixtures/"
cp "$root/$tests/fixtures/protocol-acceptance-plugin.py" "$tree/$tests/fixtures/"
cp -R "$root/$tests/acceptance" "$tree/$tests/"
cp "$root/$tests/protocol_host_text.rs" "$tree/$tests/"
rm -f "$tree/$tests/$snap"

(
  cd "$tree"
  cargo add --quiet --dev --package slopvac-plugins insta
  INSTA_UPDATE=always CARGO_TARGET_DIR="$scratch/target" \
    cargo test --package slopvac-plugins --test protocol_host_text
)

mkdir -p "$root/$tests/snapshots"
cp "$tree/$tests/$snap" "$root/$tests/$snap"
printf 'recorded %s from the host at %s\n' "$tests/$snap" "$(git -C "$root" rev-parse --short "$base")"
