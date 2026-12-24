#!/usr/bin/env bash
# Fail unless the committed release workflow equals what scripts/dist_generate.sh produces.
#
# Run from inside the repository with dist at its pin. The generator deletes and recreates
# release.yml, so it runs in a disposable checkout of HEAD and never touches this working
# tree: an unstaged edit stays where it is. A file missing from HEAD would come back from the
# generator as an untracked file that `git diff` ignores, so HEAD must hold every generated
# file, and the comparison is against HEAD. DIST_GENERATE names another generator, as an
# absolute path, for the tests.
set -euo pipefail

files=(.github/workflows/release.yml scripts/release_workflow_pins.json dist-workspace.toml)
generator="${DIST_GENERATE:-scripts/dist_generate.sh}"

for file in "${files[@]}"; do
	if ! git cat-file -e "HEAD:$file" 2>/dev/null; then
		echo "::error title=release-workflow::$file is not committed in HEAD; restore it and run scripts/dist_generate.sh" >&2
		exit 1
	fi
done

origin="$PWD"
scratch="$(mktemp -d)"
cleanup() {
	cd "$origin"
	git worktree remove --force "$scratch/head" >/dev/null 2>&1 || true
	git worktree prune
	rm -rf "$scratch"
}
trap cleanup EXIT

git worktree add --detach -q "$scratch/head" HEAD
cd "$scratch/head"
bash "$generator"

if ! git diff --exit-code HEAD -- "${files[@]}"; then
	echo "::error title=release-workflow::the committed files differ from the generator output; run scripts/dist_generate.sh and commit the result" >&2
	exit 1
fi
