#!/usr/bin/env bash
# The TypeScript SDK's strict type check that CI runs in the generated job: the package's
# tsconfig (protocol.ts and the sources) and every declaration file of api/. About one second.
# It needs `npm ci --prefix packages/slopvac-plugin-ts`.
set -euo pipefail
cd "$(dirname "$0")/../packages/slopvac-plugin-ts"
node_modules/.bin/tsc -p tsconfig.json --noEmit
node_modules/.bin/tsc -p tsconfig.api.json
