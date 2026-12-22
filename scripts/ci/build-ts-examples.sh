#!/usr/bin/env bash
# Build the TypeScript SDK's addon and compile its example plugins with `bun build --compile`
# into target/slopvac-plugin-ts/examples. Usage:
#   build-ts-examples.sh [<example>...]
# CI runs it before slopvac-plugin-node::conformance (the rust-doctests job of test.yml);
# outside CI the test runs it itself. It needs node, npm and bun on PATH (mise.toml
# pins node and bun).
set -euo pipefail
cd "$(dirname "$0")/../../packages/slopvac-plugin-ts"
npm ci --ignore-scripts --no-audit --no-fund --silent
node scripts/build-addon.mjs >/dev/null
node scripts/build-examples.mjs "$@" >/dev/null
