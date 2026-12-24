#!/usr/bin/env bash
# Fail unless the committed release workflow equals what scripts/dist_generate.sh produces.
#
# Run from the repository root with dist at its pin. The generator deletes and recreates
# release.yml, so a file missing from HEAD would come back as an untracked file that
# `git diff` ignores. HEAD must therefore hold every generated file, and the comparison is
# against HEAD. DIST_GENERATE names another generator, for the tests.
set -euo pipefail

files=(.github/workflows/release.yml scripts/release_workflow_pins.json dist-workspace.toml)

for file in "${files[@]}"; do
	if ! git cat-file -e "HEAD:$file" 2>/dev/null; then
		echo "::error title=release-workflow::$file is not committed in HEAD; restore it and run scripts/dist_generate.sh" >&2
		exit 1
	fi
done

bash "${DIST_GENERATE:-scripts/dist_generate.sh}"

if ! git diff --exit-code HEAD -- "${files[@]}"; then
	echo "::error title=release-workflow::the committed files differ from the generator output; run scripts/dist_generate.sh and commit the result" >&2
	exit 1
fi
