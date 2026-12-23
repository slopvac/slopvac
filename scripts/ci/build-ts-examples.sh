#!/usr/bin/env bash
# Build the TypeScript SDK's addon and compile its example plugins with `bun build --compile`
# into target/slopvac-plugin-ts/examples. Usage:
#   build-ts-examples.sh [<example>...]
# nextest runs it as the setup script `build-ts-examples` (.config/nextest.toml) once per run,
# before the first test of slopvac-plugin-node::conformance, which only reads its output.
# There it writes the directory to $NEXTEST_ENV as SLOPVAC_TS_EXAMPLES. Each artifact is
# written beside its place and renamed over it, so a run never sees a half-written file.
# It needs node, npm and bun on PATH (mise.toml pins node and bun). Outside CI it builds
# nothing when one is missing, and the test skips; in CI that fails the run.
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
for tool in bun node npm; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    if [ -n "${CI:-}" ]; then
      echo "build-ts-examples.sh: CI must build the TypeScript examples: no $tool on PATH" >&2
      exit 1
    fi
    echo "build-ts-examples.sh: no $tool on PATH; the TypeScript examples are not built" >&2
    exit 0
  fi
done
cd "$root/packages/slopvac-plugin-ts"
npm ci --ignore-scripts --no-audit --no-fund --silent
node scripts/build-addon.mjs >/dev/null
node scripts/build-examples.mjs "$@" >/dev/null
if [ -n "${NEXTEST_ENV:-}" ]; then
  echo "SLOPVAC_TS_EXAMPLES=$root/target/slopvac-plugin-ts/examples" >> "$NEXTEST_ENV"
fi
