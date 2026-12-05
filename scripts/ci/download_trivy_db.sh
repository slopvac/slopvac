#!/usr/bin/env bash
# Download the Trivy vulnerability database into the runner temp cache and scan nothing.
#
# Like run_trivy.sh, this keeps Trivy's stdout and stderr in files, so nothing Trivy
# prints reaches the job log raw. The cache sits under RUNNER_TEMP, the path the scan
# jobs in security.yml restore, never in a checkout.
#
# usage: download_trivy_db.sh
set -uo pipefail

temp="${RUNNER_TEMP:?RUNNER_TEMP is not set}"
logs="$temp/trivy-logs"

mkdir -p "$logs"
status=0
trivy image --download-db-only \
  --cache-dir "$temp/trivy-cache" \
  --quiet \
  >"$logs/stdout.txt" 2>"$logs/stderr.txt" || status=$?

if [ "$status" -ne 0 ]; then
  echo "Trivy database download failed (exit $status)"
fi
exit "$status"
