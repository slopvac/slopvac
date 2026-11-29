#!/bin/sh
# Crate checks at the run worktree's HEAD: fmt, workspace clippy, slopvac nextest, doctests.
set -u
first=0
step() {
  name=$1; shift
  echo "== step $name"
  CARGO_BUILD_JOBS=4 nice -n 10 "$@"
  s=$?
  echo "$name=$s"
  [ "$first" -eq 0 ] && [ "$s" -ne 0 ] && first=$s
}
echo "HEAD=$(git rev-parse HEAD)"
step fmt cargo fmt --all --check
step clippy cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
step nextest cargo nextest run -p slopvac --locked --no-fail-fast --test-threads 4
step doctests cargo test --doc -p slopvac --locked
echo "HEAD_after=$(git rev-parse HEAD)"
exit $first
