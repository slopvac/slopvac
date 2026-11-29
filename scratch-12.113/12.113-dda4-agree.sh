#!/bin/sh
# Red/green run of the agreement tests at the run worktree's HEAD.
set -u
echo "HEAD=$(git rev-parse HEAD)"
CARGO_BUILD_JOBS=4 nice -n 10 cargo nextest run -p slopvac --locked --no-fail-fast --test-threads 4 --test inspect_lint_agreement
r=$?
echo "HEAD_after=$(git rev-parse HEAD)"
exit $r
