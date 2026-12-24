#!/usr/bin/env bash
# The TypeScript SDK's strict type check that CI runs in the generated job: the package's
# tsconfig (protocol.ts and the sources) and every declaration file of api/. About one second.
# It needs `npm ci` in packages/slopvac-plugin-ts. CI's Fast checks skip this hook
# (SKIP=ts-sdk-typecheck): the required TypeScript SDK workflow (ts-sdk.yml) runs the same two
# checks.
set -euo pipefail
cd "$(dirname "$0")/../packages/slopvac-plugin-ts"
if [ ! -x node_modules/.bin/tsc ]; then
  echo "ts-sdk-typecheck: TypeScript is not installed. Run 'npm ci' in packages/slopvac-plugin-ts first." >&2
  exit 1
fi
node_modules/.bin/tsc -p tsconfig.json --noEmit
node_modules/.bin/tsc -p tsconfig.api.json
