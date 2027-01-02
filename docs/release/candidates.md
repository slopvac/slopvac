# Release candidates

A release candidate is a published build that testers install before a stable release. Cut one on demand, test it, then promote the tested code to stable. For the stable release workflow, see [distribution](distribution.md).

## Cut a candidate

Release-please cuts each candidate. The root package in `release-please-config.json` is in candidate mode, with these settings:

- `versioning: prerelease`, `prerelease: true` and `prerelease-type: rc` bump `X.Y.Z-rc.N` to `X.Y.Z-rc.N+1` for any releasable commit, breaking changes included.
- `component: rc`, `include-component-in-tag: true` and `tag-separator: /` make the tag `rc/vX.Y.Z-rc.N`. The `rc/` prefix is a deliberate exception to the plain `vX.Y.Z-rc.N` form that release-please uses by default, as [Tag format](#tag-format) explains.
- `.release-please-manifest.json` holds the last candidate, `X.Y.Z-rc.N`. Release-please finds the `rc/vX.Y.Z-rc.N` tag, so the changelog starts after that commit, and the release PR that follows proposes `X.Y.Z-rc.N+1`. A stable version in the manifest would restart the count at `rc.1`.
- A `Release-As:` footer applies to every package whose paths the commit touches. A plugin release commit that also changes a root path, such as `.slopvac/plugins.lock`, retargets the candidate to the plugin's version. Keep plugin `Release-As:` commits to the plugin's own paths. When one has already landed, a later commit that touches a root path and carries `Release-As: X.Y.Z-rc.N` sets the candidate back, because release-please takes the newest footer.

The plugin packages (`packages/slopvac-plugin`, `plugins/terms`) carry none of these keys. They keep their own release PRs and `<component>-vX.Y.Z` tags.

To cut a candidate:

1. Close every scope bead of the slice, as [Cut beads](#cut-beads) describes. Check the latest scheduled nightly on `main`. On a candidate the release gate reports its status and does not fail on it, because the release build's own `heavy` run tests the release commit. A stable release's gate blocks on it. There, each failed job of a red nightly needs a bead and a stated reason in `scripts/nightly-waivers.toml`, with the run id, and a status the gate cannot read fails closed.
2. Merge the root release PR, `chore: release main`, from the branch `release-please--branches--main--components--rc`, through the merge queue. Its queue entry runs the release build ([Before the tag](#before-the-tag-the-release-build)), and the PR merges only when it passes.
3. Release-please then makes an unpublished GitHub prerelease and creates the `rc/vX.Y.Z-rc.N` tag with the release app token. The tag push starts `publish-pypi.yml`.

The `rc/v*` tag ruleset lets the release App create the tag, so nobody tags by hand. A repository admin can push the tag by hand as a fallback, when the release PR merged but release-please made no tag. The tag run publishes only the queue's build of the tagged commit, so tag only a commit whose manifest names the tag's version and whose merge-queue entry ran the release build. Both checks must pass before the tag:

```sh
sha=<commit>
git show "$sha:.release-please-manifest.json" | jq -r '.["."]'   # the version to tag
version=X.Y.Z-rc.N
test "$(git show "$sha:.release-please-manifest.json" | jq -r '.["."]')" = "$version"
gh run list --workflow test.yml --event merge_group --commit "$sha" --status success \
  --json databaseId,attempt --jq '.[] | select(.attempt == 1) | .databaseId' | grep .
git tag "rc/v$version" "$sha"
git push origin "rc/v$version"
```

The run must be younger than 14 days, the time its `release-dist` artifact is kept. Its release build must also have run. An entry that moved no version and changed no release workflow uploads no `release-dist`, and the tag run then fails closed.

Stable `vX.Y.Z` tags have a limit that candidate tags do not reveal. The `validate` version check (step 1 below) runs from the workflow file of the tagged commit, not from `main`. A tree older than the check is therefore not covered: a `v*` tag on such a commit runs the old workflow, which has no check. These controls keep such a tree from getting a stable tag:

- The ruleset `tags: v* created by the release app only` (id 27468006) lets only the release App create `v*` tags. No person has a bypass, repository admins included.
- The `tag` job of `release-sign.yml` creates the stable tag, after the signatures and the tap pull request and before `announce`. Release-please creates no stable tag, because stable mode sets `skip-github-release`.
- Before any manual step that would lead to a stable tag or publish one, `python3 scripts/release/stable_version.py vX.Y.Z Cargo.toml` must exit 0 on the tree in question. A tree that lacks the script predates the check, so do not tag or publish it.

### Before the tag: the release build

The release PR's merge queue entry builds and tests the candidate once, before the tag exists. The queue merges the commit that the entry tested, and release-please tags that commit, so the tag names the tested commit. The `release-build` job of `test.yml` calls `.github/workflows/release-build.yml` on a `merge_group` entry whose manifest gives the root package (`"."`) another release tag than the manifest of `merge_group.base_sha`, the commit the entry sits on. It also calls it on an entry that matches the `release-build` class of `.github/ci-paths.yml`. That class matches a change to a workflow that builds or publishes a release. A change to the release build therefore runs in the queue before a tag needs it. A plugin's release PR moves only its own key of the manifest, so it runs no CLI release build. When the `changes` job cannot read either manifest or the classification, the plan fails, and so does the gate. `ci-gate` needs the job, so a failure fails the required `ci-gate / verdict`, and nothing merges or is tagged. The queue's own jobs run the rest of the suite: the `ci` profile in six shards, the offline accuracy gate (the plan selects it on this path), pytest and the static checks.

1. `version` reads the tag of the manifest's root version (`release_provenance.py manifest-tag`): `rc/vX.Y.Z-rc.N` for a candidate, and `vX.Y.Z` for a stable release PR. For a candidate it derives the Cargo version `X.Y.Z-rc.N` and the PyPI version `X.Y.ZrcN`, and requires `keys/slopvac-release.pub`.
2. `release-gate` runs the release gate's command items (`release_gate.py --commands-only`, see [the readiness gate](readiness-gate.md#command-items-in-the-release-jobs)) for that tag on Linux, with read-only permissions and no secrets, with the axe-core and TypeScript SDK referee jobs. It also reads the latest completed scheduled `nightly.yml` run on `main`. On a candidate that item is advisory: a red or unreadable nightly shows in its evidence and does not fail the gate. On a stable release the run must have succeeded, or each of its failed jobs must have a waiver entry in `scripts/nightly-waivers.toml` for that run, with a bead and a reason. A status it cannot read is exit 2. An exit of 1 or 2 fails the job.
3. `heavy` calls `heavy.yml`, the heavy test tier, in its default `surface` scope. It runs the OS-surface tests of `linux-arm64`, both musl targets and the macOS target ([testing, OS surface](../testing-rust.md#os-surface)). It runs the whole suite on linux-x64 in the `ci` and `nightly` profiles. A failed leg fails the run. After GitHub cancels a leg that it could not give a runner, add the release PR to the queue again. Then `heavy-suites` ("Heavy tier suites") reads the `ci` and `nightly` JUnit reports of heavy's two linux-x64 partitions. It fails when a report is missing, or when one of the Rust suites that the gate once ran passed no test (`scripts/ci/heavy_suites.py`).
4. `wheels` calls `wheels.yml` for the maturin wheels, and `archives` builds the cargo-dist archives and checksums for the four release targets. They start beside the gate. The SBOM is a global cargo-dist artifact, so candidates leave it out. Before it uploads an archive, `archives` extracts it and checks the binary inside. `scripts/ci/check_release_test_seams.py` fails when the binary's bytes name a test seam. `scripts/ci/check_release_docs_base.py` runs the binary and fails unless its rule links point at the published docs and the archive holds exactly one `THIRD-PARTY-NOTICES` member beside the binary, a regular file (no link) identical to `crates/slopvac/THIRD-PARTY-NOTICES`. It reads that member from the archive, not the extracted file. Each target builds on a runner of its own OS and architecture, so both checks run for every target. A stable release ships these archives, so it ships checked bytes too.
5. `release-dist` runs `release_provenance.py check-dist` and the package-contents check on the wheels. `check-dist` fails unless there is exactly one wheel for each target in the `wheels.yml` matrix, and each wheel's own metadata names `slopvac` and the manifest's version. Each binary wheel must hold one regular `.dist-info/licenses/THIRD-PARTY-NOTICES`, identical to `crates/slopvac/THIRD-PARTY-NOTICES`. The plugin SDK's wheels are not in this artifact: `publish-plugin-sdk.yml` runs `check-dist` on them and on the SDK's sdist. Each must ship `LICENSE` and `THIRD-PARTY-NOTICES` identical to the files in `packages/slopvac-plugin/`. A wheel's notices must also name each library that the wheel repair copied into `slopvac_plugin.libs/` ([maintainer setup](maintainer-setup.md#pypi-trusted-publishing)). The `release-dist` job uploads the wheels and archives as the one artifact `release-dist`, kept 14 days. Only this job uploads that name, and a run takes each name once, so no other job can add a file to it.
6. `verdict` runs always, after every other job. It fails unless each of them succeeded, the release gate's own `verdict` passed (its command items, axe and the TypeScript SDK referee each succeeded), and `release-dist` uploaded its artifact. A called workflow reports success when a job inside it skips, so this job is what turns a skip into a failure. Nothing in the release build skips by design: a stable version builds the archives too.

### On the tag

The push of an `rc/v*` tag starts the `Publish to PyPI` workflow (`.github/workflows/publish-pypi.yml`). It builds and tests nothing. The push of a stable `vX.Y.Z` tag starts nothing: `release-after.yml` dispatches the one stable run, after `announce` ([promote to stable](#promote-to-stable)). For a candidate tag:

1. `validate` parses the tag and derives the versions. The tag reaches every script through an environment variable. For a publishing run it also requires the commit to be on `main` or a `release-please--` branch, and requires `keys/slopvac-release.pub`.
2. `verified` calls `release-verified-run.yml` of sjors-agentic/ci-workflows. It finds the successful `merge_group` run of `test.yml` in this repository whose head commit is the tag's commit, in its first attempt, and that run's one unexpired `release-dist` artifact. It downloads the artifact by its id, checks that the run is still in its first attempt, and copies the files into this run as `verified-run`. A `pull_request`, `push` or `workflow_dispatch` run does not count, and nor does a rerun, whose artifacts can come from either attempt. When there is no such run or artifact, the job fails and names the run it looked for, and nothing is signed or published. After a failed queue run of a release PR, add the PR to the queue again rather than rerun the run. Only this job reads the Actions API.
3. `dist-check` runs `release_provenance.py check-dist` on the fetched wheels against the tag's version, so a tag that names another version than its commit's manifest stops here.
4. `sign` signs the fetched archives, checksums and wheels with minisign and checks each signature, as [distribution](distribution.md#signatures) describes. It runs before the PyPI upload, which cannot be undone, so a signing failure stops the candidate first.
5. `publish` waits for approval in the `pypi` environment, then uploads `X.Y.ZrcN` to PyPI by Trusted Publishing. It runs only after `verified`, `dist-check` and `sign` pass. Before the upload it runs `release_provenance.py check-dist` and the package-contents check again, on the files it uploads.
6. `prerelease` runs after `publish` passes. It attests the build provenance of the archives and wheels. It attaches the archives, checksums, wheels and `.minisig` files to the unpublished prerelease that release-please made for the tag. To find it, the job lists the releases of the repository, drafts included. Only a list call that succeeds with no release for the tag counts as absent. Release-please creates the tag before that prerelease, so after an absent result the job looks again up to five times over about a minute. It creates the prerelease itself only when the last lookup still finds none, as for a tag pushed by hand. A list call that fails, a 404 included, stops the job before it creates a release. Two releases for the tag, or a published release, stop it too. Then it publishes the prerelease. With immutable releases on, a published release takes no new assets, so the assets go on first. Candidates get no Homebrew formula and no installers.

A tag on a commit that never went through the merge queue, such as a candidate tagged by hand on a branch, has no verified run, so its `verified` job fails. The queue may batch the release PR with other entries. Its ruleset uses the `ALLGREEN` grouping strategy, so each entry of a group has its own `merge_group` run, with that entry's commit as `head_sha`, and `main` takes each of those commits. A release entry need not be last in its group.

The Cargo workspace version, the wheel version and the PyPI version come from the one manifest version, which the tag repeats. The release PR also writes `X.Y.Z-rc.N` into the files that release-please versions. `README.md` is not one of them in candidate mode, so its pre-commit example keeps the last stable tag. Release-please would write `vX.Y.Z-rc.N` there, and no such tag exists. cargo-dist reads `X.Y.Z-rc.N` as a prerelease, so `dist plan` marks the announcement as a prerelease.

## Install a candidate

Candidates are opt-in. Plain installs and `slopvac@latest` stay on the latest stable release, because pip and uv skip prereleases by default.

```sh
curl -fsS https://pypi.org/pypi/slopvac/json | jq -r '.releases | keys[] | select(test("rc"))' | sort -V
uvx --from 'slopvac==X.Y.ZrcN' slopvac --version
uv tool install --prerelease allow slopvac
pip install --pre slopvac
```

The first command lists the published candidates. The second pins one: replace `X.Y.ZrcN` with a version from that list. The other two take the newest release, candidates included. The GitHub prerelease also carries the archives for manual download, each with a `.minisig` file that [verifies](distribution.md#signatures) the same way as a stable release. The `slopvac` binary does not check for candidates on its own.

## Check without publishing

Dispatch `publish-pypi.yml` with `dry-run` on. Start it on a commit whose merge-queue entry ran the release build in the last 14 days, and give the tag that the commit's manifest names. The tag need not exist. The newest candidate tag names such a commit while its build artifact is still kept:

```sh
git fetch origin --tags
tag="$(git tag --list 'rc/v*' --sort=-v:refname | head -n 1)"
gh workflow run publish-pypi.yml --ref "$tag" -f tag="$tag" -f dry-run=true
```

The run parses the tag, fetches the verified build of the commit, checks its wheels against the tag's version, and stops. It builds and tests nothing. It never signs, uploads to PyPI, writes a GitHub release or enters a deployment environment, so it does not test the signing key, the PyPI trusted publisher, the environments or the tag rulesets. On a commit with no such build, `verified` fails.

To publish from a dispatch, turn `dry-run` off and start the run on the candidate tag itself, with the same tag as the input. Any other ref fails in `validate`. A pushed tag is the usual path.

## Promote to stable

A stable release follows cargo-dist's documented flow ([distribution](distribution.md#how-a-release-flows)). The merge of the stable release PR creates no tag. `release-stable.yml` then creates the branch `release-verify/vX.Y.Z` at the merge commit and dispatches `release.yml` on it with `tag=vX.Y.Z`. That run fetches the archives that the release PR's merge-queue entry built and tested for that commit. It signs every asset and opens the tap pull request. What follows runs in this order:

1. The `tag` job of `release-sign.yml` creates the tag.
2. The `announce` job of `release.yml` creates the GitHub Release on that tag. A run that fails between these two jobs leaves a tag without a release ([recovery](distribution.md#publish-order-and-recovery)).
3. `release-after.yml` dispatches `publish-pypi.yml` on the tag, starts the release smoke test and the docs deploy, and relabels the release PR.
4. After those jobs succeed, it deletes the `release-verify/vX.Y.Z` branch.

No candidate carries the stable version. The tree sets the version of the wheels and archives, and a tag publishes only the merge queue's build of the tagged commit. The unmerged stable release PR has no such build, so you cannot tag it as a candidate. The final candidate is therefore the last one that release-please cuts. Testers verify its code, and the merge-queue entry of the stable release PR builds and tests the stable tree. Between the two, only the promotion pull request and the version bump may change `main`. The passed-candidate check of `publish-pypi.yml` enforces part of this, but only after the tag and the GitHub Release exist (see the end of this section), so the checks below are yours.

To promote `3.0.0`, the release notes must warn users of unpinned 2.x Actions. Old Action tags cannot warn their users, and a 2.x root Action with an empty `version` and `source` can resolve to 3.0.0. A `BREAKING CHANGE:` footer puts the warning under breaking changes in the 3.0.0 release notes only. Add the text of `docs/release/3.0.0-unpinned-action-footer.txt` to the squash commit message of the step 4 pull request, after its `Release-As` footer, so the footer lands in the release range without a direct push to `main`. Print the text to paste with:

```sh
cat docs/release/3.0.0-unpinned-action-footer.txt
```

The file repeats the facts of the migration guide's root-Action warning, and `tests/test_release_notes_footer.py` fails when the guide and the file differ. The file is one line that starts with the `BREAKING CHANGE:` marker and a space. release-please 17.6.0 reads commit messages with `@conventional-commits/parser` 0.4.1, which reads that line as one breaking note. A later line of the form `Token: value` would start a second footer, so the test requires exactly one nonempty line.

To promote `X.Y.Z`:

1. Cut the final candidate as [Cut a candidate](#cut-a-candidate) describes, and wait for its `publish-pypi.yml` push run to finish with success, the `pypi` approval included. From the merge of its release PR until the `vX.Y.Z` tag exists, merge only the promotion pull request of step 4 and the stable release PR.
2. Dispatch the candidate smoke test on `main`, wait for it to succeed, and copy its `signed-artifacts-<triple>` records into `scripts/release-evidence.toml` (see [Fill the evidence file](readiness-gate.md#fill-the-evidence-file)):

   ```sh
   gh workflow run release-candidate-smoke.yml --ref main -f tag=rc/vX.Y.Z-rc.N
   ```

3. Check out the candidate tag and run the full gate, which checks the `release-validation` approval against that tag. Go on only when it exits 0:

   ```sh
   git fetch origin --tags
   git checkout rc/vX.Y.Z-rc.N
   uv sync --locked --extra dev --all-packages
   uv run --no-sync python scripts/release_gate.py --candidate rc/vX.Y.Z-rc.N
   ```

   The gate hands `--candidate` to the error-code comparison (V6) as the release identity when it has no `--tag`, so the comparison reads the lock of the tag before the candidate. The comparison needs the earlier `rc/v3.*` and `v3.*` tags in the clone, which `git fetch origin --tags` brings. Without a tag before it, the gate fails the comparison; it never falls back to the checked-out candidate.

4. Change the root package in `release-please-config.json` in a pull request, the promotion pull request, and merge it:
   - Set `prerelease` to `false`. Keep `versioning: prerelease`: it then drops the suffix, so `3.0.0-rc.4` becomes `3.0.0`.
   - Set `skip-github-release` to `true`, so the merge of the stable release PR creates no tag and no release. `release.yml` creates both, after it has signed the assets. A candidate needs release-please's tag, so this key must not be set in candidate mode.
   - Remove `component`, `tag-separator` and `include-component-in-tag`, so the tag is a plain `vX.Y.Z` again and the release PR returns to the branch `release-please--branches--main`.
   - In the same pull request, change `test_the_candidate_tag_keeps_the_rc_prefix` in `tests/test_release_please_config.py` to check for a stable tag. Otherwise CI fails on this pull request and on the stable release PR. Replace the five statements under its comment with these three, exactly as written, with `3.0.0` for every release:

     ```python
         tag = _tag(ROOT_PACKAGE, "3.0.0")
         assert tag == "v3.0.0"
         assert provenance.tag_kind(tag) == "stable"
     ```

   - In the same pull request, set `RELEASE_MODE = "stable"` in `scripts/ci/check_release_guards.py`. The guard then accepts `X.Y.Z` at rest as well as the last `X.Y.Z-rc.N`, which the manifest holds until the stable release PR writes `X.Y.Z`. The release guards check that resting version on every other pull request. So does the required tooling pytest lane (`tests/test_release_please_config.py`), on every pull request and merge queue entry except a release-please pull request from this repository. In the default `candidate` mode a stable manifest fails both, so the stable release PR's merge queue entry would fail.
   - Give the squash commit of the pull request a `Release-As: X.Y.Z` footer. Without the `rc` component, release-please can read earlier commits again, and a `Release-As: X.Y.Z-rc.N` footer among them comes back into range. The newest footer in range wins over the computed bump, so without the new footer the stable release PR can propose a candidate version.
   The stable PyPI upload accepts only these edits: [the passed-candidate check](#promote-to-stable) refuses any other change to the three files.

5. Close the open candidate release PR on `release-please--branches--main--components--rc`, if there is one.
6. Wait for release-please to open `chore: release main` for `X.Y.Z` on `release-please--branches--main`, and do not edit it.
7. Check that `main` and the release PR hold the final candidate's code. Run the block in bash, with the final candidate and the stable version. It stops at the first check that fails:

   ```sh
   (
   set -euo pipefail
   rc_version=X.Y.Z-rc.N
   version=X.Y.Z
   rc="rc/v$rc_version"
   git fetch origin --tags
   main=$(git rev-parse origin/main)
   head=$(git rev-parse origin/release-please--branches--main)

   # The candidate is an ancestor of main, and one commit follows it.
   git merge-base --is-ancestor "$rc" "$main"
   test "$(git rev-list --count "$rc..$main")" = 1

   # That commit changes three files, and two of them only as step 4 says.
   test "$(git diff --name-only --no-renames "$rc" "$main")" = "$(printf '%s\n' release-please-config.json scripts/ci/check_release_guards.py tests/test_release_please_config.py)"
   diff <(git show "$rc:release-please-config.json" | jq -S '.packages["."] |= (.prerelease = false | ."skip-github-release" = true | del(.component, ."tag-separator", ."include-component-in-tag"))') \
     <(git show "$main:release-please-config.json" | jq -S .)
   diff <(git show "$rc:scripts/ci/check_release_guards.py" | sed 's/^RELEASE_MODE = "candidate"$/RELEASE_MODE = "stable"/') \
     <(git show "$main:scripts/ci/check_release_guards.py")

   # The release PR is one commit on main. It adds changelog lines and changes the version, nothing else.
   test "$(git rev-parse "$head^")" = "$main"
   test "$(git show "$head:.release-please-manifest.json" | jq -r '.["."]')" = "$version"
   test "$(git diff --numstat "$main" "$head" -- CHANGELOG.md | cut -f2)" = 0
   for file in $(git diff --name-only --no-renames "$main" "$head" -- . ':!CHANGELOG.md'); do
     diff <(git show "$main:$file" | sed "s/$rc_version/$version/g") <(git show "$head:$file")
   done

   git diff "$rc" "$main" -- tests/test_release_please_config.py
   git diff "$main" "$head" -- CHANGELOG.md
   echo "promotion diffs ok: $head"
   )
   ```

   The [passed-candidate check](#promote-to-stable) of `publish-pypi.yml` enforces part of this step again. It compares the tree of the stable tag with the candidate's tree and allows only the edits of step 4, the version change, the README `rev:` pin and the changelog. It runs after the tag and the GitHub Release exist, and it does not check the commits between them, so it does not replace this block.

   Go on only when the last line starts with `promotion diffs ok`, and the two diffs above it pass your reading. The test diff may change only `test_the_candidate_tag_keeps_the_rc_prefix`, and the changelog diff may only add the `X.Y.Z` entry. Otherwise stop, and do not merge.
8. Add the release PR to the merge queue, for a squash merge. Before its queue run finishes, check that the queue entry holds the tree that step 7 checked. Run the block in bash, with the PR number and the commit that step 7 printed:

   ```sh
   (
   set -euo pipefail
   pr=<number>
   head=<commit>
   git fetch origin main
   main=$(git rev-parse "$head^")
   test "$(git rev-parse origin/main)" = "$main"
   git fetch origin "refs/heads/gh-readonly-queue/main/pr-$pr-$main"
   test "$(git rev-parse 'FETCH_HEAD^{tree}')" = "$(git rev-parse "$head^{tree}")"
   echo "queue tree ok"
   )
   ```

   The name of a queue branch holds the PR number and the commit that the entry sits on, so the fetch fails unless an entry of this PR sits directly on the checked `main`. The branch can take a moment to appear. When the block does not print `queue tree ok`, remove the PR from the queue on its GitHub page before the run finishes, and do not merge.

   The queue run is the release build (`release-build.yml`) on the stable tree, with the gate's command items for the `vX.Y.Z` tag. Release-please creates no tag. On the push of the merge, the `stable-release` job of `release-stable.yml` creates the branch `release-verify/vX.Y.Z` at the merge commit. It dispatches `release.yml` on that branch with `tag=vX.Y.Z`, so later merges to `main` do not change what it releases. Watch that run. It builds and tests nothing: it fetches the queue entry's release build of that commit, and creates the tag only after the fetch, dist's builds and every signature passed. After `announce`, `release-after.yml` dispatches `publish-pypi.yml` on the tag; approve its `pypi` deployment. When a run fails, follow [publish order and recovery](distribution.md#publish-order-and-recovery).

9. After the `vX.Y.Z` release publishes, test the Homebrew install before you announce the release. The `homebrew` job of `release-sign.yml` opened the `ciwf/slopvac-X.Y.Z` pull request on the tap before `announce`, and the tap serves the new version only once that pull request merges:
   1. Land the tap pull request with `delivery_land`, for a release the owner cut.
   2. Dispatch the smoke test with the tag. The tap does not send its merge event yet, so no run starts on its own; once it does, use that run and dispatch only when none appears. Replace `vX.Y.Z` with the stable tag:

      ```sh
      gh workflow run release-smoke-homebrew.yml -f tag=vX.Y.Z
      ```

   3. Wait for that run to pass. Do not announce the release before it does. The workflow skips a tag that is not the latest stable release, and a skip is not a pass.

   A candidate does not need this step. `release.yml` never runs for a candidate: `release-sign.yml` refuses any tag that is not a stable `vX.Y.Z` before the tap job, so no candidate opens a tap pull request.

When another change merges to `main` before the release PR merges, the final candidate no longer holds the released code. Before the promotion pull request merges, cut another candidate and start again from step 1. After it, first return to candidate mode: revert the promotion pull request and give the revert commit a `Release-As: X.Y.Z-rc.M` footer, with `M` one above the last candidate. Then start again from step 1.

To cut candidates of a later version such as `3.1.0`, restore the candidate keys, restore the candidate-mode tests that step 4 changed, and give one commit a `Release-As: 3.1.0-rc.1` footer. Without the footer, release-please proposes `3.1.0-rc` with no number. Keep `RELEASE_MODE = "stable"` in that pull request, because the manifest still holds `X.Y.Z`. After the `3.1.0-rc.1` release PR merges and the manifest holds the candidate, set `RELEASE_MODE = "candidate"` again in a separate pull request.

What stops a stable release, in `release.yml`:

- Each of these skips `host`, and with it the sign, tap and `announce` jobs, so no tag and no GitHub Release exist:
  - a dispatched commit that did not itself move the root version to the tag's version;
  - no successful merge-queue release build for the dispatched commit;
  - archives that do not match dist's plan;
  - a failed global build.
- A failed signature, signature verification or tap job stops the `tag` job and `announce`.
- The `tag` job of `release-sign.yml` creates the tag with the release App's token after the signatures and the tap pull request. It refuses unless the fetch of the verified build, dist's global build, the signatures and the tap job each succeeded. So a stable tag exists only once all of the above passed, and `announce` then creates the release on it.

`release-after.yml` dispatches `publish-pypi.yml` on the tag after `announce`. There, the `verified` job fetches the wheels of the merge queue's release build for the tag's commit. `provenance` runs the passed-candidate check and the tag ruleset check, and `release-signatures` requires the release's signature of every wheel, which `release-sign.yml` made before `announce`. A failure in any of them uploads nothing to PyPI. The upload does not skip an existing version, so a repeated run fails. The PyPI upload attaches PEP 740 attestations through Trusted Publishing, which `pypa/gh-action-pypi-publish` does by default.

The passed-candidate check (`release_provenance.py check-stable`) fails closed. It needs an `rc/vX.Y.Z-rc.N` tag of the same version whose tree is the stable tree. The two trees may differ only in the version change, the changelog, the README `rev:` pin and the edits of step 4 of [Promote to stable](#promote-to-stable). That candidate's `publish-pypi.yml` push run must have succeeded at the tag's commit. A `release-candidate-smoke.yml` run on `main` for the tag must have succeeded, and its evidence job, whose name holds the commit the tag pointed at when the run began, must name that same commit (step 2 of [Promote to stable](#promote-to-stable)). A smoke run from before the evidence job named the commit does not count, so the final candidate needs a new one.

## Planning slices

The ledger splits a release into slices, one for each candidate. A slice is a planning target. A candidate is the build that ships it. [Decision record 0002](../design/0002-release-candidate-slices.md) gives the reasons.

The ledger opts in with these settings:

```sh
bd config set release.model rc
bd config set release.current 3.0.0
```

### Labels

- Every epic, feature, bug and standalone task carries one `rc.N` label and the `release:X.Y.Z` label of its release. Cut beads are the exception: they carry `release_cut` metadata instead of an `rc.N` label.
- Work that no release plans yet carries `release:backlog` and no `rc.N` label.
- An epic carries the slice that it finishes in. A child carries its own slice, and that slice is never later than its epic's.
- Workflow steps of a feature carry no slice. They follow their feature.
- No other spelling is valid. `rc1`, `post-rc1`, `release:rc.N`, `release:X.Y.Z-rc.N`, `rc.N-candidate`, `release-blocking` and `*-blocker` are deprecated.

### Cut beads

- Each slice has one cut bead: a task with metadata `release_cut=rc.N` and the `release:X.Y.Z` label.
- Each cut bead depends on the previous cut bead, so candidate N ships every slice from `rc.1` to `rc.N`.
- A final cut bead, with metadata `release_cut=final`, depends on the last candidate's cut bead. It owns the promotion to stable.
- The `blocks` edges of a cut bead, other than the edge to the previous cut bead, are the scope of its slice. The `rc.N` label of each bead must match those edges. Move a bead to another slice by changing its label and its edge in the same step.
- Push the `rc/vX.Y.Z-rc.N` tag, or merge the candidate release PR that creates it, only after every scope bead of the cut bead is closed. Close the cut bead after the `prerelease` job publishes the candidate's GitHub prerelease.

### What a candidate tests

- CI tests the whole tagged tree, as [Cut a candidate](#cut-a-candidate) describes. The slices set which new work must be complete in that tree.
- Work for a later slice merges behind a feature flag that is off by default, so the candidate runs it on the flags-off path only.
- From the first candidate on, the contract, the schemas, the config format and the CLI change by addition only. A breaking change needs a maintainer decision bead first.

### Tag format

The harness-plugins release setup writes candidate tags as `vX.Y.Z-rc.N`, the form that release-please and semantic-release use. Slopvac keeps `rc/vX.Y.Z-rc.N`, because the `candidate-signing` environment, the `rc/v*` tag ruleset and the provenance gate all match the `rc/` prefix. Release-please writes that form through the `rc` component and the `/` tag separator of the root package.

## Maintainer setup

The prerequisites are the PyPI Trusted Publisher for `publish-pypi.yml`, the `pypi` environment rules and an `rc/v*` tag ruleset. See [maintainer setup](maintainer-setup.md).
