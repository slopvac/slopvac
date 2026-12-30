# Release candidates

A release candidate is a build of the tree that a stable release ships. Cut one on demand, let it pass, then promote it. For the stable release workflow, see [distribution](distribution.md).

## Cut a candidate

Release-please cuts each candidate. The root package in `release-please-config.json` is in candidate mode, with these settings:

- `versioning: prerelease`, `prerelease: true` and `prerelease-type: rc` bump `3.0.0-rc.N` to `3.0.0-rc.N+1` for any releasable commit, breaking changes included.
- `component: rc`, `include-component-in-tag: true` and `tag-separator: /` make the tag `rc/vX.Y.Z-rc.N`. The `rc/` prefix is a deliberate exception to the plain `vX.Y.Z-rc.N` form that release-please uses by default, as [Tag format](#tag-format) explains.
- `.release-please-manifest.json` holds the last candidate, for example `3.0.0-rc.3`. Release-please finds the `rc/v3.0.0-rc.3` tag, so the changelog starts after that commit, and the release PR that follows proposes `3.0.0-rc.4`. A stable version in the manifest would restart the count at `rc.1`.
- A `Release-As:` footer applies to every package whose paths the commit touches. A plugin release commit that also changes a root path, such as `.slopvac/plugins.lock`, retargets the candidate to the plugin's version. Keep plugin `Release-As:` commits to the plugin's own paths. When one has already landed, a later commit that touches a root path and carries `Release-As: 3.0.0-rc.N` sets the candidate back, because release-please takes the newest footer.

The plugin packages (`packages/slopvac-plugin`, `plugins/terms`) carry none of these keys. They keep their own release PRs and `<component>-vX.Y.Z` tags.

To cut a candidate:

1. Close every scope bead of the slice, as [Cut beads](#cut-beads) describes. Check the latest scheduled nightly on `main`. On a candidate the release gate only reports its status, because the release build's own `heavy` run tests the release commit. A stable release's gate blocks on it. There, each failed job of a red nightly needs a bead and a stated reason in `scripts/nightly-waivers.toml`, with the run id, and a status the gate cannot read fails closed.
2. Merge the root release PR, `chore: release main`, from the branch `release-please--branches--main--components--rc`, through the merge queue. Its queue entry runs the release build ([Before the tag](#before-the-tag-the-release-build)), and the PR merges only when it passes.
3. Release-please then makes an unpublished GitHub prerelease and creates the `rc/vX.Y.Z-rc.N` tag with the release app token. The tag push starts `publish-pypi.yml`.

The `rc/v*` tag ruleset lets the release App create the tag, so nobody tags by hand. A repository admin can push the tag by hand as a fallback, when the release PR merged but release-please made no tag. The tag run publishes only the queue's build of the tagged commit, so tag only a commit whose manifest names the tag's version and whose merge-queue entry ran the release build. Both checks must pass before the tag:

```sh
sha=<commit>
test "$(git show "$sha:.release-please-manifest.json" | jq -r '.["."]')" = 3.0.0-rc.5
gh run list --workflow test.yml --event merge_group --commit "$sha" --status success \
  --json databaseId,attempt --jq '.[] | select(.attempt == 1) | .databaseId' | grep .
git tag rc/v3.0.0-rc.5 "$sha"
git push origin rc/v3.0.0-rc.5
```

The run must be younger than 14 days, the time its `release-dist` artifact is kept. Its release build must also have run. An entry that moved no version and changed no release workflow uploads no `release-dist`, and the tag run then fails closed.

Stable `vX.Y.Z` tags have a limit that candidate tags do not reveal. The `validate` version check (step 1 below) runs from the workflow file of the tagged commit, not from `main`. A tree older than the check is therefore not covered: a `v*` tag on such a commit runs the old workflow, which has no check. These controls keep such a tree from getting a stable tag:

- The ruleset `tags: v* created by the release app only` (id 27468006) lets only the release App create `v*` tags. No person has a bypass, repository admins included.
- Release-please creates the stable tags.
- Before any manual step that would lead to a stable tag or publish one, `python3 scripts/release/stable_version.py vX.Y.Z Cargo.toml` must exit 0 on the tree in question. A tree that lacks the script predates the check, so do not tag or publish it.

### Before the tag: the release build

The release PR's merge queue entry builds and tests the candidate once, before the tag exists. The queue merges the commit that the entry tested, and release-please tags that commit, so the tag names the tested commit. The `release-build` job of `test.yml` calls `.github/workflows/release-build.yml` on a `merge_group` entry whose manifest gives the root package (`"."`) another release tag than the manifest of `merge_group.base_sha`, the commit the entry sits on. It also calls it on an entry that matches the `release-build` class of `.github/ci-paths.yml`. That class matches a change to a workflow that builds or publishes a release. A change to the release build therefore runs in the queue before a tag needs it. A plugin's release PR moves only its own key of the manifest, so it runs no CLI release build. When the `changes` job cannot read either manifest or the classification, the plan fails, and so does the gate. `ci-gate` needs the job, so a failure fails the required `ci-gate / verdict`, and nothing merges or is tagged. The queue's own jobs run the rest of the suite: the `ci` profile in six shards, the offline accuracy gate (the plan selects it on this path), pytest and the static checks.

1. `version` reads the tag that release-please gives the manifest's root version (`release_provenance.py manifest-tag`): `rc/vX.Y.Z-rc.N`. It derives the Cargo version `X.Y.Z-rc.N` and the PyPI version `X.Y.ZrcN`, and requires `keys/slopvac-release.pub`.
2. `release-gate` runs the release gate's command items (`release_gate.py --commands-only`, see [the readiness gate](readiness-gate.md#command-items-in-the-release-jobs)) for that tag on Linux, with read-only permissions and no secrets, with the axe-core and TypeScript SDK referee jobs. It also reads the latest completed scheduled `nightly.yml` run on `main`. On a candidate that item only reports: a red or unreadable nightly shows in its evidence and does not fail the gate. On a stable release the run must have succeeded, or each of its failed jobs must have a waiver entry in `scripts/nightly-waivers.toml` for that run, with a bead and a reason. A status it cannot read is exit 2. An exit of 1 or 2 fails the job.
3. `heavy` calls `heavy.yml`, the heavy test tier, in its default `surface` scope. It runs the OS-surface tests of `linux-arm64`, both musl targets and the macOS target ([testing, OS surface](../testing-rust.md#os-surface)). It runs the whole suite on linux-x64 in the `ci` and `nightly` profiles. A failed leg fails the run. After GitHub cancels a leg that it could not give a runner, add the release PR to the queue again. Then `heavy-suites` ("Heavy tier suites") reads the `ci` and `nightly` JUnit reports of heavy's two linux-x64 partitions. It fails when a report is missing, or when one of the Rust suites that the gate once ran passed no test (`scripts/ci/heavy_suites.py`).
4. `wheels` calls `wheels.yml` for the maturin wheels, and `archives` builds the cargo-dist archives and checksums for the four release targets. They start beside the gate. The SBOM is a global cargo-dist artifact, so candidates leave it out.
5. `release-dist` runs `release_provenance.py check-dist` and the package-contents check on the wheels. `check-dist` fails unless there is exactly one wheel for each target in the `wheels.yml` matrix, and each wheel's own metadata names `slopvac` and the manifest's version. It uploads the wheels and archives as the one artifact `release-dist`, kept 14 days. Only this job uploads that name, and a run takes each name once, so no other job can add a file to it.
6. `verdict` runs always, after every other job. It fails unless each of them succeeded, the release gate's own `verdict` passed (its command items, axe and the TypeScript SDK referee each succeeded), and `release-dist` uploaded its artifact. A called workflow reports success when a job inside it skips, so this job is what turns a skip into a failure. Nothing in the release build skips by design: a stable version builds the archives too.

### On the tag

The tag push starts the `Publish to PyPI` workflow (`.github/workflows/publish-pypi.yml`). It builds and tests nothing. Stable tags are paused, as [Promote to stable](#promote-to-stable) describes.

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
uvx --from 'slopvac==3.0.0rc1' slopvac --version
uv tool install --prerelease allow slopvac
pip install --pre slopvac
```

The first command pins one candidate. The other two take the newest release, candidates included. The GitHub prerelease also carries the archives for manual download, each with a `.minisig` file that [verifies](distribution.md#signatures) the same way as a stable release. The `slopvac` binary does not check for candidates on its own.

## Check without publishing

Run the workflow from the Actions tab with `workflow_dispatch`. Pick the branch, give the tag that the branch head's manifest names, and leave `dry-run` on. The tag need not exist. The run fetches the verified build of the branch head, checks its wheels against the tag's version, and stops: it never signs or publishes. On a commit that never ran the release build in the merge queue, `verified` fails. The stable gate accepts push runs only, so a dispatch run is not a candidate.

To publish from a dispatch, turn `dry-run` off and start the run on the candidate tag itself, with the same tag as the input. Any other ref fails in `validate`. A pushed tag is the usual path.

## Promote to stable

Stable tags are paused. `publish-pypi.yml` refuses a stable tag in `validate` until `release.yml` also fetches its files from the merge queue's release build. The steps below describe the flow before the release build, and change with that follow-up.

The provenance gate (`check_stable` in `scripts/release_provenance.py`) accepts a stable tag when a passed candidate has the same tree, or a tree that differs only in the version that release-please promotes. A passed candidate is a successful push run of `publish-pypi.yml` on the candidate tag whose `heavy / heavy-gate` and "Heavy tier suites" jobs both succeeded. The gate reads those jobs from the attempt that the list of runs reports, then reads the run again. A rerun started in between fails the check, because the jobs count only while that attempt is still the run's current completed, successful attempt. The stable tag inherits that heavy result, because `publish-pypi.yml` runs the heavy tier on candidates only. The gate conditions below list the accepted differences. The steps below cut the final candidate from the tree of the stable release PR, so its tree equals the stable tag's tree.

To promote `3.0.0`, the release notes must warn users of unpinned 2.x Actions. Old Action tags cannot warn their users, and a 2.x root Action with an empty `version` and `source` can resolve to 3.0.0. A `BREAKING CHANGE:` footer puts the warning under breaking changes in the 3.0.0 release notes only. Add the text of `docs/release/3.0.0-unpinned-action-footer.txt` to the squash commit message of the step 1 pull request, after its `Release-As` footer, so the footer lands in the release range without a direct push to `main`. Print the text to paste with:

```sh
cat docs/release/3.0.0-unpinned-action-footer.txt
```

The file repeats the facts of the migration guide's root-Action warning, and `tests/test_release_notes_footer.py` fails when the guide and the file differ. The file is one line that starts with the `BREAKING CHANGE:` marker and a space. release-please 17.6.0 reads commit messages with `@conventional-commits/parser` 0.4.1, which reads that line as one breaking note. A later line of the form `Token: value` would start a second footer, so the test requires exactly one nonempty line.

To promote `X.Y.Z`:

1. Change the root package in `release-please-config.json` in a pull request, and merge it:
   - Set `prerelease` to `false`. Keep `versioning: prerelease`: it then drops the suffix, so `3.0.0-rc.4` becomes `3.0.0`.
   - Remove `component`, `tag-separator` and `include-component-in-tag`, so the tag is a plain `vX.Y.Z` again and the release PR returns to the branch `release-please--branches--main`.
   - Add `README.md` back to `extra-files`, so the stable release PR moves the pre-commit example to `vX.Y.Z`.
   - In the same pull request, change `test_the_candidate_tag_keeps_the_rc_prefix` in `tests/test_release_please_config.py` to check for the tag `vX.Y.Z`, with `tag_kind` equal to `stable`. Otherwise CI fails on this pull request and on the stable release PR.
   - In the same pull request, set `RELEASE_MODE = "stable"` in `scripts/ci/check_release_guards.py`. The guard then accepts `X.Y.Z` at rest as well as the last `X.Y.Z-rc.N`, which the manifest holds until the stable release PR writes `X.Y.Z`. The release guards check that resting version on every other pull request. So does the required tooling pytest lane (`tests/test_release_please_config.py`), on every pull request and merge queue entry except a release-please pull request from this repository. In the default `candidate` mode a stable manifest fails both, so the stable release PR's merge queue entry would fail.
   - Give the squash commit of the pull request a `Release-As: X.Y.Z` footer. Without the `rc` component, release-please can read earlier commits again, and a `Release-As: X.Y.Z-rc.N` footer among them comes back into range. The newest footer in range wins over the computed bump, so without the new footer the stable release PR can propose a candidate version.
2. Close the open candidate release PR on `release-please--branches--main--components--rc`.
3. Wait for release-please to open `chore: release main` for `X.Y.Z` on `release-please--branches--main`. From now until the `vX.Y.Z` tag exists, merge nothing else to `main` and do not edit the release PR. Either change gives the merge a tree that no candidate tested.
4. Fetch the head of the release PR. Check that its parent is the head of `main`, so a squash merge keeps that tree. Then check that the release PR proposes exactly `X.Y.Z`. When it proposes another version, stop and do not tag the commit:

   ```sh
   git fetch origin
   head=$(git rev-parse origin/release-please--branches--main)
   test "$(git rev-parse "$head^")" = "$(git rev-parse origin/main)"
   test "$(git show "$head:.release-please-manifest.json" | jq -r '.["."]')" = X.Y.Z
   ```

5. Tag that commit with the next candidate number, one above the last `rc/vX.Y.Z-rc.N` tag, and push the tag. Release-please is in stable mode here and does not create it, so a repository admin tags by hand:

   ```sh
   git tag rc/vX.Y.Z-rc.N "$head"
   git push origin rc/vX.Y.Z-rc.N
   ```

   `validate` accepts the commit because it is on `release-please--branches--main`. The candidate's Cargo and PyPI versions come from the tag, not from the `X.Y.Z` in its tree.
6. Wait for the `publish-pypi.yml` push run for that tag to finish with success, the `pypi` approval included. Its `prerelease` job finds no unpublished release and makes the GitHub prerelease. Then dispatch the candidate smoke test on `main`, wait for it to succeed, and copy its `signed-artifacts-<triple>` records into `scripts/release-evidence.toml` (see [Fill the evidence file](readiness-gate.md#fill-the-evidence-file)):

   ```sh
   gh workflow run release-candidate-smoke.yml --ref main -f tag=rc/vX.Y.Z-rc.N
   ```

7. Run the commands of step 4 again. `head` must still be the commit you tagged. Then check out the candidate tag and run the full gate, which checks the `release-validation` approval against that tag. Squash-merge the release PR only when it exits 0:

   ```sh
   git checkout rc/vX.Y.Z-rc.N
   uv sync --locked --extra dev --all-packages
   uv run --no-sync python scripts/release_gate.py --candidate rc/vX.Y.Z-rc.N
   ```

   The gate hands `--candidate` to the error-code comparison (V6) as the release identity when it has no `--tag`, so the comparison reads the lock of the tag before the candidate. That needs the earlier `rc/v3.*` and `v3.*` tags in the clone: run `git fetch --tags` first. Without a tag before it, the gate fails the comparison; it never falls back to the checked-out candidate.

   Then squash-merge the release PR. Release-please tags the merge commit `vX.Y.Z`. Its tree equals the candidate's tree, so the provenance gate accepts it.

8. After the `vX.Y.Z` release publishes, test the Homebrew install before you announce the release. The Homebrew job of `release.yml` ends by opening the `ciwf/slopvac-X.Y.Z` pull request on the tap, and the tap serves the new version only once that pull request merges:
   1. Land the tap pull request with `delivery_land`, for a release the owner cut.
   2. Dispatch the smoke test with the tag. The tap does not send its merge event yet, so no run starts on its own; once it does, use that run and dispatch only when none appears. Replace `vX.Y.Z` with the stable tag:

      ```sh
      gh workflow run release-smoke-homebrew.yml -f tag=vX.Y.Z
      ```

   3. Wait for that run to pass. Do not announce the release before it does. The workflow skips a tag that is not the latest stable release, and a skip is not a pass.

   A candidate does not need this step. The `publish-homebrew-formula` job runs for a prerelease only when the plan output `publish_prereleases` is true, and `dist-workspace.toml` does not set `publish-prereleases`, so an `rc/` tag opens no tap pull request. When someone sets it and a candidate opens one, do not land that pull request: it would serve the candidate to `brew install slopvac/tap/slopvac`. Close it.

When release-please updates the release PR or `main` moves before step 7, the trees no longer match. Repeat from step 4 with the next candidate number.

To cut candidates of a later version such as `3.1.0`, restore the candidate keys, remove `README.md` from `extra-files` again, restore the candidate-mode tests that step 1 changed, and give one commit a `Release-As: 3.1.0-rc.1` footer. Without the footer, release-please proposes `3.1.0-rc` with no number. Keep `RELEASE_MODE = "stable"` in that pull request, because the manifest still holds `X.Y.Z`. After the `3.1.0-rc.1` release PR merges and the manifest holds the candidate, set `RELEASE_MODE = "candidate"` again in a separate pull request.

Release-please makes the unpublished release for the stable `vX.Y.Z` tag, as [distribution](distribution.md) describes. A candidate prerelease uses a different tag and never touches that release.

The stable tag starts two workflows: the cargo-dist release workflow, which makes the GitHub release, and `publish-pypi.yml`, which publishes the wheels as `X.Y.Z` after approval in the `pypi` environment. Each first runs `release-gate`. In the cargo-dist workflow (`release.yml`) it runs only on pushes of gated 3.x tags, and `plan` and `custom-release-provenance` wait for it. Each also calls the provenance gate (`release-provenance.yml`, backed by `scripts/release_provenance.py`), which requires all of these:

- An `rc/vX.Y.Z-rc.N` tag exists for the same version.
- That candidate's tree is the stable tag's tree, or differs from it only in the version that release-please promotes. The gate checks each changed path against these rules:
  - The root package's changelog, `CHANGELOG.md` at the root of the tree, may change in any way while both versions stay text. The gate uses this fixed path and ignores `changelog-path`, so the config cannot exempt another file.
  - Only the files that release-please versions for the root package may change otherwise. The gate reads them from `release-please-config.json` in the stable tree:
    - the `extra-files` of the root package
    - `.release-please-manifest.json`
    - `version.txt`, for the `simple` release type
  - In these files, each changed line must be the candidate's line with its version replaced by `X.Y.Z`. The gate reads each file as strict UTF-8 and compares lines with their endings. A change from LF to CRLF or CR blocks the promotion, and a file that is not UTF-8 counts as binary. The version can be `X.Y.Z-rc.N`, `X.Y.ZrcN` or `X.Y.Z-rcN`, with the candidate tag's own `X.Y.Z` and `N`. So a file that says `3.0.1-rc.2` blocks the promotion of `3.0.0`. The gate replaces only a whole version token. A letter, digit, dot, `+` or `-` before it, except a `v` prefix, keeps it as it is. So does any of them after it, except a dot that ends the token. So `3.0.0-rc.2.preview` to `3.0.0.preview` blocks the promotion.
  - `release-please-config.json` may carry the changes of the going-stable pull request, in the root package (`"."`) only. The gate parses both versions as JSON and ignores these changes:
    - `prerelease` goes from `true` to `false`, or the key goes away.
    - `component`, `tag-separator` and `include-component-in-tag` change or go away.
    - `extra-files` gains entries for `README.md`, as a path string or as an object with that `path`. The other entries keep their content and order. The gate compares the key's presence too. The stable config can add the key only with `README.md` entries in it, and a removed key blocks the promotion.

    The rest of the two configs must be equal. The gate compares JSON types too, so `false` is not `0`. Any other difference blocks the promotion, and the message names its key path, such as `["packages"]["."]["draft"]`. A config that does not parse blocks it too, and so does one that holds `NaN`, `Infinity` or `-Infinity`, which are not JSON.
  - In `README.md`, a changed line may also move its pre-commit pin from `rev: vA.B.C` to `rev: vX.Y.Z`, the stable version that the gate promotes. Candidates leave that pin at the last stable release. These README changes block the promotion:
    - a pin moved to another version, to a prerelease or to a longer version
    - any other changed line
    - a changed line count
  - Any other change blocks the promotion: another changed file, an added, removed or renamed file, a mode change, a binary file, or a git error. The message names each path that blocked it. A git error while the gate compares any candidate fails the gate at once, so an older candidate cannot pass in its place.

  A squash merge of the tested release PR keeps the tree.
- A run of `publish-pypi.yml` for the push of that exact tag, at that commit, finished with success. Runs of other workflows, other events, other refs or other commits do not count.

Each workflow runs its own `release-gate` job. A gate that fails or cannot run stops the workflow it runs in, before that workflow builds a release artifact or publishes:

- In `publish-pypi.yml`, nothing is uploaded to PyPI.
- In the cargo-dist workflow (`release.yml`), no GitHub release is created and no archive is published.

On a stable tag, a failure stops the other workflow as well. The provenance job of each workflow waits for two jobs of the other workflow's push run for the tag: its `release-gate` job and its axe-core job. The conclusion of the run as a whole does not count. Only those two jobs do. The provenance job checks the runs as follows:

- A push run measures from the time it was created.
- A manual dispatch measures from the push run of its own workflow for the tag and commit. Every later listing of that workflow's runs must show that same run.
- The dispatch fails when that workflow has no such push run or more than one. It also fails when that run changes or disappears while the check runs. Rerun the push run instead.
- Only runs created within ten minutes of that time, before or after, count.
- Every listing refuses two or more visible push runs of either workflow in that window. A poll that lists no run of the other workflow waits. Acceptance needs exactly one such run in the first and in the final listing.
- It lists the runs of both workflows again on every poll and once more just before it passes. It fails when the other workflow's run ids in the window differ between them. A run created or deleted after the final listing is not seen.
- It reads the jobs of the other workflow's run on each poll. It does not read them again after the last listing of the runs.

When a workflow has two push runs of the tag within ten minutes, the provenance job fails and names both runs. The tag rulesets should prevent a second push, so a maintainer looks into how it happened. The check cannot pass while both runs exist.

The provenance job also fails in these cases:

- The other workflow's gate job or axe-core job fails or is canceled. The provenance job fails at once.
- No such run, gate job or axe-core job appears or finishes within two hours.
- The workflow token cannot read the runs.
- A list of runs or jobs is incomplete.

To recover:

- After a failed gate, rerun the gate job, and then rerun the provenance job that waited for it.
- After a failure because the other workflow's runs changed between the last two reads, rerun the provenance job. A rerun keeps the run id, so the check measures from the same push.

Each workflow also checks the conditions above with its own provenance job. In `release.yml`, a failure there stops the archives and the GitHub release as well. In `publish-pypi.yml`, `provenance` is a separate job beside `wheels`, so the wheels may still build and stay files of the run, but nothing reaches PyPI. The upload job needs `provenance`, and it checks again that the tag still points at the built commit. The wheels come from the tagged commit, the one the gate checked.

Stable runs build no archives and make no minisign signatures, because the cargo-dist workflow owns those. The PyPI upload still attaches PEP 740 attestations through Trusted Publishing, which `pypa/gh-action-pypi-publish` does by default. The upload does not skip an existing version, so a repeated run fails. The cargo-dist workflow does not start on candidate tags, so a candidate cannot publish through it. `publish-pypi.yml` ignores a stable tag below major 3.

`tests/test_publish_pypi_workflow.py` checks that the gate accepts a passed push run of this workflow file.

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
