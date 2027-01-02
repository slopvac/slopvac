# Distribution

The `slopvac` binary ships through cargo-dist (`dist`). The configuration lives in `dist-workspace.toml`, and `dist generate` writes `.github/workflows/release.yml` from it. Do not edit the workflow by hand: run `dist generate` and commit its output unedited. The `dist plan` job of `test.yml` (the ci-workflows `dist-plan` action) runs `dist plan` and `dist generate --check`, with dist at its pin, on every ready pull request and every merge-queue entry, whatever the change touched. It fails on a dist config that dist cannot plan and on any difference in `release.yml`, and `ci-gate / verdict` requires it. A pull request that is not ready for review runs no CI, so it runs no plan either.

## What a release contains

- Archives for four targets:
  - macOS arm64.
  - Linux arm64 and x86_64 (glibc).
  - Linux x86_64 (musl).
- A Homebrew formula, opened as a pull request on `slopvac/homebrew-tap`. The release ships no shell installer.
- GitHub build attestations, checksums, a CycloneDX SBOM, and binaries built with `cargo-auditable`.
- A minisign signature (`<file>.minisig`) for each published file: archives, the Homebrew formula, checksum files, and the SBOM.
- Third-party notices: `crates/slopvac/THIRD-PARTY-NOTICES`, which `scripts/third_party_notices.py` writes. Each archive ships it beside the binary (`include` in `dist-workspace.toml`), and each wheel ships it as `.dist-info/licenses/THIRD-PARTY-NOTICES`. The release build fails when an archive's or a wheel's copy differs from the committed file by one byte: `scripts/ci/check_release_docs_base.py` checks the archives and `release_provenance.py check-dist` the wheels. Before a release, check that they keep the notice of every MPL-2.0 crate in the binary and name its crates.io source, as [MPL-2.0 section 3.2](https://www.mozilla.org/en-US/MPL/2.0/#distribution-of-executable-form) requires; `cargo-deny` does not check this. They also carry the PCRE2 notice.
- The plugin SDK's notices: each `slopvac-plugin` wheel and its sdist ship `packages/slopvac-plugin/LICENSE` and `packages/slopvac-plugin/THIRD-PARTY-NOTICES` as licence files. Before the upload, `publish-plugin-sdk.yml` runs `release_provenance.py check-dist` on them. It fails unless each file matches the commit the SDK was built from byte for byte and the licence fields match `pyproject.toml`. In a wheel, the notices must also name each library that the wheel repair copied into `slopvac_plugin.libs/` ([maintainer setup](maintainer-setup.md#pypi-trusted-publishing)). The MPL-2.0 check before a release covers the SDK notices too.

## Windows

3.0 ships no native Windows build. Windows users run the Linux build under WSL. Inside a WSL distribution, any of these installs work:

- uv, pip or mise.
- Homebrew on Linux.
- a Linux release archive.
- `uvx slopvac`.

Native Windows is a 3.x feature (epic `slopvac-8l4.18.8`). The release builds no Windows target, PowerShell installer or Windows wheel, and the release gate needs no Windows item.

## How a release flows

The flow follows cargo-dist's documented setup: `dispatch-releases = true` and `github-release = "announce"` in `dist-workspace.toml`. Release-please owns the version and the changelog. dist owns the artifacts and the GitHub Release, and the last job of `release-sign.yml` creates the tag:

1. A maintainer merges the stable release PR. In stable mode the root package sets `skip-github-release: true` in `release-please-config.json` ([promotion steps](candidates.md#promote-to-stable)), so the merge creates no tag and no release, and the PR keeps the label `autorelease: pending`.
2. On the push of that merge, the `stable-release` job of `release-stable.yml` compares the root version of `.release-please-manifest.json` with the parent commit. When the pushed commit moved it to a stable `X.Y.Z`, `scripts/release/require_release_pr.py` checks that the commit is the merge commit of exactly one merged release-please PR. The release App opened that PR, as `<app slug>[bot]`. The PR has a head branch `release-please--*` in this repository, the base `main` and the label `autorelease: pending`. Any other push that moves the version fails the job before it creates a branch or dispatches a run. The job then creates the branch `release-verify/vX.Y.Z` at that commit with the release App's token. It then dispatches `release.yml` on that branch with `tag=vX.Y.Z`. It creates no tag. While the release PR is still `autorelease: pending`, a rerun of the job finds the branch at the same commit and dispatches again, and a branch at another commit fails it. Once `release-after.yml` has relabeled the PR `autorelease: tagged`, the check rejects a rerun of this job ([retry downstream instead](#retry-after-the-release-is-published)). A candidate version dispatches nothing. The workflow runs once for each push to `main` and joins no concurrency group, so a later push cannot replace the merge's pending run, as it can in `release-please.yml`'s group.
3. dist's `plan` job checks that the tag names the workspace version. The run builds and tests no archive: the release PR's merge-queue entry already ran the release build on this commit (`release-build.yml`). That build covers the release gate, axe, the TypeScript SDK referee, the heavy tier, the wheels and the archives, and its one verdict fails on any skip. `dist-workspace.toml` sets `build-local-artifacts = false`, and the `custom-release-verified` job (`release-verified.yml`) takes dist's local build job's place. It fetches that build through the ci-workflows `release-verified-run.yml`, which accepts only the first attempt of a successful merge-queue run of `test.yml` for exactly this commit. It checks the archives against dist's plan and the queue's dist manifests (`scripts/release/verified_archives.py`), attests them and hands them to dist. dist's global build then writes the formula, the checksums and the SBOM from those bytes. `host` runs only when the fetch and the global build succeeded. The hand-over first refuses a run that is not on `release-verify/vX.Y.Z`, and a commit that did not itself move the root version to the tag's version. The branch holds the release commit while later merges move `main`, so the run and every rerun of it release that commit's queue build.
4. The `custom-release-sign` job (`release-sign.yml`) signs every artifact that `announce` will publish with the release key, `host`'s `dist-manifest.json` included. It also signs the wheels of the same merge-queue build, the bytes PyPI will receive, and adds their signatures to the release assets. It then verifies every signature and opens a `ciwf/slopvac-<version>` pull request on the tap through the ci-workflows `publish-homebrew` action, with the signed formula. Its last job, `tag`, mints the release App's token and creates the tag `vX.Y.Z` at the dispatched commit (`scripts/release/create_tag.py`). It first lists the jobs of the run. It refuses unless `plan`, the fetch of the verified build and the hand-over of its archives, the global build, `host`, the sign job and the tap job each succeeded, because dist's `host` accepts a skipped fetch. It also refuses when any other finished job failed or was cancelled. A tag that already points at that commit passes, so a rerun is safe, and a tag at any other commit fails the job.
5. dist's `announce` job creates the GitHub Release on that existing tag, with every artifact and signature, and the release notes from `CHANGELOG.md`. Its `gh release create vX.Y.Z --target <commit>` uses the existing tag and ignores `--target`.
6. The `custom-release-after` job (`release-after.yml`) marks the release PR `autorelease: tagged`, so release-please can open a new release PR. It also dispatches `publish-pypi.yml` on the tag, which publishes the wheels to PyPI, and `release-smoke.yml` with the tag. For a stable tag it dispatches `docs-deploy.yml` on `main` with the tag too, which publishes the site built from the tagged commit ([`docs/site.md`](../site.md)). Once those three jobs succeeded, it deletes the branch `release-verify/vX.Y.Z` if it still points at the released commit. A branch already gone counts as deleted, so a rerun after a lost response passes. The repository makes releases immutable, so nothing can attach a file once `announce` has published the release. `publish-pypi.yml` therefore uploads the wheels only when the published release carries a valid signature of each one.

Then land the tap pull request. The job leaves `auto-merge` off and the tap has auto-merge disabled, so nothing merges it by itself:

1. A maintainer lands the tap pull request with `delivery_land`, and only for a release the owner cut.
2. Dispatch `release-smoke-homebrew.yml` by hand (see [Test an installed release](#test-an-installed-release)). The tap does not send its `homebrew-tap-merged` event yet, so no run starts on its own. Once the tap sender is deployed, use the run it starts and dispatch by hand only when no run appears.

If nobody lands the pull request, `brew install slopvac/tap/slopvac` keeps installing the last published version, and no check reports it. If it is landed but nobody dispatches the smoke test, the tap serves the new version and no check has installed it. The formula names release assets, and the tap serves it only after the pull request merges, so the window that dist's configuration reference describes for `github-release = "announce"` (a published formula whose URLs do not exist yet) does not open.

A failure before the `tag` job leaves no tag and no release. A failure of `announce` leaves the tag with no release. In both cases, rerun all jobs of the run, never only the failed jobs and never `announce` alone, and never delete an artifact of a release run. A rerun keeps the run's branch and commit, so it releases the same queue build, and the `tag` job accepts the tag it created before. `announce` checks neither the set it uploads nor its signatures. Rerun alone after the `artifacts-minisign` artifact was deleted, it would publish the release without signatures, and the immutable release would keep it that way (threat-model R29). A rerun of all jobs runs the sign job and the tap job's signature check again, and the `tag` job counts only the jobs of the current attempt. For a failure after `announce`, see [retry after the release is published](#retry-after-the-release-is-published). Until `announce` publishes the release, you can also start a new run of the same release on the same branch:

```sh
gh workflow run release.yml --ref release-verify/vX.Y.Z -f tag=vX.Y.Z
```

Merges after the release PR do not change what is released: the branch stays at the release PR's merge commit until `release-after.yml` deletes it.

### Retry after the release is published

The `tagged` job of `release-after.yml` is the cutoff for the `stable-release` job. After it relabels the release PR `autorelease: tagged`, a rerun of `stable-release` fails at the release PR check and dispatches nothing. `autorelease: tagged` marks a published release, so the check refuses it. Retry only what is left:

- A failed job of `release-after.yml`: rerun only the failed jobs of the `release.yml` run.
- A failed `publish-pypi.yml` run: rerun that run.
- A failed `release-smoke.yml` run: dispatch it again with the tag ([test an installed release](#test-an-installed-release)).

The tag comes from the release App's token because the `v*` creation ruleset admits only the release App ([maintainer setup](maintainer-setup.md#the-release-app-environment)). `announce` holds only `GITHUB_TOKEN`, which GitHub accepts as no ruleset bypass actor, and dist has no setting that gives `announce` another token. Without the `tag` job, `announce` would try to create the tag and the ruleset would stop it. The App's tag push starts workflows, so `publish-pypi.yml` has no stable push trigger: `release-after.yml` dispatches the one stable PyPI run, and the smoke test, after `announce`.

Before it mints the tag token, the `tag` job runs the tag ruleset check described under [protect version tags](#protect-version-tags), so the tag is created only while a pinned ruleset makes it immutable.

To check the flow without publishing, dispatch `release.yml` with its default tag `dry-run`. That run plans, fetches the verified build, writes the global artifacts, and runs no `host`, sign, tap or `announce` job. It needs a commit whose merge-queue entry ran the release build, which is the head of `main` right after such an entry merged:

```sh
gh workflow run release.yml --ref main -f tag=dry-run
```

### Releases before 3.0

`main` carries 3.x only, and the 2.x package is frozen at the `v2.18.1` tag. `release.yml` releases the workspace version, so it has no 2.x path, and `task release` refuses a version below 3.0.0.

### Plugin versions

Each first-party plugin in `plugins/<name>/` has its own version and its own release PR. `scripts/sync_release_please_crates.py` generates one release-please package per directory that holds a `slopvac-plugin.toml`. Name the directory after the manifest `id`, using a name that fits the plugin tag name rule. Each package has:

- Component `plugin-<name>`, tagged `plugin-<name>-vX.Y.Z`.
- Its own `CHANGELOG.md` in the plugin directory.
- A version bump in the manifest `version` key.
- The same `draft` and `force-tag-creation` settings as the root package.

The root package lists all plugin directories under `exclude-paths`. Release-please skips a commit for the root package only when all files the commit changes sit under one of those directories. Release-please 17.6.0 (`src/util/commit-exclude.ts`) matches an `exclude-paths` entry only as a directory prefix, so it cannot exclude `release-please-config.json`. Adding a plugin changes that file, which sits outside every plugin directory. That change alone makes a releasable commit count for the root package and bump the binary. A releasable commit has a `feat`, `fix` or `perf` type, or a breaking change.

Once a plugin exists, the config sets `separate-pull-requests`, so a plugin release never shares a PR with a binary release. A new plugin gets no `.release-please-manifest.json` entry, because release-please reads an entry as a released version and would propose the next one. Instead, the script keeps `initial-version` equal to the plugin manifest `version` until the manifest has an entry for the plugin. Release-please adds that entry with the first release. After that, the script leaves `initial-version` alone. The `generated: regenerate and compare` step of the `Fast checks` job runs the script through the `release-please` entry of `scripts/generated.py`, and it fails when:

- A plugin has no package.
- An unreleased plugin's `initial-version` is stale.
- A plugin manifest `version` is not a SemVer version.

Release-please parses all manifest versions at startup. One version it cannot parse stops all packages, the root included.

The config sets `commit-search-depth` to 1500, so the root release notes reach back to the last binary release. It also sets a top-level `bootstrap-sha` at the v2.18.1 release commit. A package with no release tag yet reads only commits after it. Without it, an older empty commit with a `Release-As: 2.18.0` footer falls inside the search window, and release-please would propose 2.18.0 for a new plugin. A package with a release tag starts from that tag, so the setting needs no change for later plugins.

#### Add a plugin without a binary release

1. In one PR, add `plugins/<name>/`, run `task sync-release-please`, and commit the plugin with the generated config. Give the PR a `chore:` title, because the squash commit takes the title. Before you merge, read the final squash message, both title and body. GitHub copies the branch commit messages into the squash body. Remove all `BREAKING CHANGE:` markers and `Release-As:` footers from it. With either marker, the changelog writer keeps a `chore` commit and release-please releases it. Without them, a `chore` commit releases nothing, so neither the root package nor the plugin gets a release PR from it.
2. In a second PR, cut the first plugin release with a commit that changes only files in `plugins/<name>/`, for example its `CHANGELOG.md`. Give it a `feat(<name>):` title. Release-please proposes the package's `initial-version`, which is the manifest version. Make sure that the commit changes no file outside `plugins/<name>/`. When the commit changes only plugin files, release-please skips it for the root package and opens a release PR for `plugin-<name>` only.

The `Fast checks` job enforces the `chore:` title. `scripts/ci/check_plugin_title.py` fails a pull request that adds or removes a `plugins/<name>/` directory under a title that release-please releases. Such a title has a type whose changelog section `release-please-config.json` shows, or is any `!` title. After you retitle the PR, re-run `Quick checks`, which reads the current title. The merge queue checks the squash commit's title again.

A later plugin change stays out of the root package when its commit changes only files in `plugins/<name>/`. Removing a plugin changes the config and the manifest too, so give that PR a `chore:` title as well.

A plugin tag does not start `release.yml`, which runs only on a dispatch. It starts `plugin-release.yml`. When a plugin release PR merges, release-please creates the `plugin-<name>-vX.Y.Z` tag with the release App token, and that push is a publishing run. Its jobs run in this order:

1. `route` checks the tag against the plugin manifest and the commit, and the commit against `main`.
2. `ruleset` and `build` then run side by side. `ruleset` checks the [plugin tag rulesets](#protect-plugin-tags) against their pins, and `build` checks and builds the plugin. Signing waits for both.
3. `sign-data` or `sign-code`, by the kind of plugin, waits for a maintainer to approve its signing environment, then signs the plugin.
4. `push` pushes it to `ghcr.io/slopvac/plugins/<name>`.
5. `smoke` syncs the pushed version without credentials. On a plugin's first push it fails, because GHCR creates the package as private. The run stops there until a maintainer [makes the package public](maintainer-setup.md#the-ghcr-package-of-each-plugin) and reruns the job.
6. `index-build`, `index-sign` and `index-push` update the first-party plugin index, and `index-sign` asks for a second approval. While no index exists, `index-build` stops, and a maintainer [publishes the first index](maintainer-setup.md#the-first-plugin-index) by hand.

A manual run of `plugin-release.yml` on the tag is a dry run by default: it routes and builds, and signs or pushes nothing. See [plugin releases](maintainer-setup.md#plugin-releases).

#### Pull request checks

The plugin steps of the `Fast checks` job in `test.yml` check each plugin directory that a pull request or merge-queue entry changes. A manual run checks all plugins. The job reports through `ci-gate`, whose `ci-gate / verdict` check the main ruleset requires, and it builds nothing when no plugin changed. `scripts/ci/plugins_check.py` holds the checks:

- `slopvac plugins validate` and `slopvac plugins test` must exit 0 with the binary built from the PR head. Exit 2, incomplete, fails too.
- The same two commands must pass with the latest stable v3 release. The job downloads the archive that matches its runner (`x86_64-unknown-linux-gnu` on the x64 runner of `Quick checks`) and checks its published sha256. It then checks the minisign signature against `keys/slopvac-release.pub`, and the trusted comment must name that archive and release. While GitHub lists no v3 release, the job skips this step with a notice. A release listing that is not well-formed fails the job, and so does an API, download or verification error.
- The manifest `version` must be a SemVer version. When the plugin's `CHANGELOG.md` has a version heading outside a fenced code block, the top one must equal the manifest `version`.
- A change that raises `slopvac_api` above the base manifest needs a breaking-change PR title, such as `feat(<name>)!: ...`, so that release-please bumps the plugin's major version. The job reads the title of the PR through the read-only token. After you fix the title, re-run `Quick checks`; the merge queue reads the title again. A release PR whose manifest major is already above the base passes, and so does a new plugin.

- `slopvac plugins build` must exit 0 twice, and the two OCI layout digests must match. Each build runs in a fresh copy of the plugin directory, so the second cannot reuse the first. The build runs with a fixed `SOURCE_DATE_EPOCH`, a fixed key id and a placeholder target, so it needs no secret and no registry. This check runs with both the HEAD binary and the release binary. The HEAD binary always builds. A release binary that answers `plugins build --help` with an unrecognized-subcommand error predates the command, so the job skips its double-build with a notice. Any other failure of that probe fails the job. Both digests must be sha256 OCI digests. The failure message names the plugin, the binary and both digests.

## The TypeScript plugin SDK on npm

The TypeScript plugin SDK in `packages/slopvac-plugin-ts` ships to npm as five packages: `@slopvac/plugin` and one platform package for each release target, `@slopvac/plugin-darwin-arm64`, `-linux-arm64-gnu`, `-linux-x64-gnu` and `-linux-x64-musl`. Each platform package holds the SDK's Node-API addon for its target. The main package lists the four as optional dependencies, each pinned to its own version, so npm installs the one that fits the machine. The SDK has its own version and its own release PR. Release-please's `slopvac-plugin-ts` component moves the version of all five `package.json` files together, and tags the release `slopvac-plugin-ts-vX.Y.Z`. The root package excludes the directory, so an SDK commit does not bump the binary.

The SDK builds once, in the merge queue, and publishes on the tag:

1. The release PR's merge-queue entry moves the SDK's version in `.release-please-manifest.json`. On such an entry, `ts-sdk.yml` builds the addon of all four targets, packs the five tarballs with `scripts/pack.mjs`, checks them with ci-workflows `package-contents` and runs the referee on every example. Its `contents` job uploads the tarballs as the `ts-sdk-dist` artifact.
2. The queue merges that entry's commit, and release-please tags it with the release App's token. The tag push starts `publish-ts-sdk.yml`.
3. `publish-ts-sdk.yml` builds and packs nothing. Its `verified` job fetches `ts-sdk-dist` through the ci-workflows `release-verified-run.yml`, which accepts only the first attempt of a successful merge-queue run of `ts-sdk.yml` for exactly the tag's commit. A tag on a commit that never went through the queue as a release entry has no such artifact, so the run stops there.
4. The `check` job runs `scripts/publish.mjs check`. It requires exactly the five tarballs of the tag's version. Each names its package at that version with this repository's URL and ships no npm scripts. Each platform tarball holds its addon, and the main package pins the four platform packages to exactly that version. `package-contents` then checks the tarballs again.
5. The `npm` job waits for approval in the `npm` environment, checks that the tag still names the built commit, and runs `scripts/publish.mjs publish`. That script looks up each package on the registry first. Then it publishes the four platform packages, and the main package last, with `npm publish --provenance --access public`. It authenticates through npm trusted publishing, so each version that it uploads carries a provenance statement for the run. A version that it skips, because the registry already holds it, gains none.
6. The `release` job attaches the tarballs and their `SHA256SUMS` to the unpublished release that release-please made, publishes it, and keeps it from becoming the repository's latest release.

npm cannot trust a publisher for a package that does not exist yet ([npm/cli#8544](https://github.com/npm/cli/issues/8544)), and no workflow holds an npm token. So when the registry lacks one of the packages, `scripts/publish.mjs` stops before its first `npm publish`. The owner publishes that package's first version by hand, from the `ts-sdk-dist` tarballs of the tag commit's merge-queue run, and reruns the `npm` job ([a new npm package](maintainer-setup.md#a-new-npm-package)). A version published by hand carries no provenance statement. So 0.1.0, the first release, published by hand from the tarballs that CI built for it, carries none, and every release after it carries one from the run that published it.

A rerun of a failed publish skips each version that the registry already holds with the same bytes, so it finishes a partial release. A version that the registry holds with other bytes stops the run before it publishes anything. npm never lets a version be published twice, so a broken release ships as a new version.

Without a dist-tag, npm publishes a version under `latest`. It refuses to when a higher stable version is published, even after a maintainer moved `latest` back below that version. So a rerun of an earlier release, after a later one has published, uses the `backfill` dist-tag for each version below the package's `latest` or below a version that the registry holds. The `latest` dist-tag stays where it is. A publish writes `latest` with no condition on its current value, so two overlapping publishes could leave `latest` on the older release. The `npm` job of `publish-ts-sdk.yml` therefore runs for one tag at a time: the job of a later tag waits until the earlier job ends, then looks the registry up. GitHub keeps up to 100 waiting jobs and cancels any job beyond that. Rerun a cancelled run to publish its tag.

A manual run of `publish-ts-sdk.yml` is a dry run unless `dry-run` is off and the run starts on the tag. The dry run checks that the tag you name exists and points at the commit it runs on. It then fetches the verified build of that commit, checks the build against the tag, and stops before the `npm` environment. A real run checks the tag again after the approval, right before it publishes.

## Signatures

Releases carry minisign signatures next to the GitHub build attestations. The release key has the id `781110D6C6884D0E` and no password. Its public half is `keys/slopvac-release.pub` in this repository. The plugins key has the id `089DF22CF142CD2B`. Its public half is `keys/slopvac-plugins.pub`, compiled into the binary, and it signs first-party plugins and the first-party plugin index.

Verify a download:

```sh
minisign -Vm slopvac-x86_64-unknown-linux-gnu.tar.gz -p keys/slopvac-release.pub
```

minisign finds `slopvac-x86_64-unknown-linux-gnu.tar.gz.minisig` next to the file. A changed file, or a signature from another key, fails with a non-zero exit. For many files at once, run `python3 scripts/release_signing.py verify <files>`.

Each signature also carries a trusted comment that names the file and the release, for example `slopvac-release file:slopvac-x86_64-unknown-linux-gnu.tar.gz version:3.1.0`. The release version has no `v`, and a candidate keeps its suffix, as in `3.1.0-rc.2`. Minisign prints the comment after it verifies the signature, and the signature covers it. `slopvac self update` requires the comment to match the archive and version it requested, so a signed archive from another release or target does not install. It also installs stable releases only, so a signed candidate does not install either.

When `slopvac self update` refuses or fails, it exits 2, leaves the installed binary unchanged and reports one of these codes. The order of the checks is fixed. An install that no cargo-dist install receipt lists gets `self-update-unmanaged`, then offline mode gets `offline-network-needed`. No 3.0 channel writes that receipt, so on every shipped channel `self update` stops at `self-update-unmanaged` and prints the upgrade command of the channel, or the releases page URL for an archive or `cargo binstall` install. The later checks and the replacement below run only for a binary that a receipt lists. Then a cache variable that is not valid UTF-8 gets `self-update-failed`, and only then does the lookup start. The update notice that `lint`, `doctor` and `prime` print returns before any refresh in that case and shows nothing.

| Code | When |
| --- | --- |
| `self-update-unmanaged` | No cargo-dist install receipt lists the binary. The message names the upgrade command for a known install method. Cargo-style installs and unknown ones get the releases page, because slopvac is not published on crates.io. |
| `offline-network-needed` | Offline mode is on. Self update needs the network. |
| `update-check-failed` | The version lookup failed, or neither GitHub's latest release nor the newest 100 releases hold a stable `vX.Y.Z`. |
| `update-prerelease-refused` | The version found is a candidate (`X.Y.Z-rc.N`). Self update installs stable releases only. The lookup already skips candidates, so this refusal is a second guard. |
| `update-verification-failed` | The signature does not parse, does not verify against the embedded key, or names another file or version. |
| `update-in-progress` | Another `self update` held the update lock for the whole 60-second wait. Run it again when the other update finishes. |
| `update-lock-unsafe` | The lock file `slopvac.update.lock` beside the binary is a symbolic link, has more than one hard link, belongs to another user, or has a mode looser than `0600`. Nothing is written through it. Remove the file after you check why it is there, then run the update again. |
| `update-interrupted` | An earlier update died part-way, and the installed binary matches neither the build it replaced nor the build it was installing, or the update record is unreadable. The update refuses to install over it. The message first tries the update lock. If no update holds it, the message says to remove `slopvac.update.lock` beside the binary after you check the installed `slopvac`, and to run the update again. If another update holds it, the message says to wait for that update to finish, and never to remove the file. |
| `update-version-unknown` | No update record vouches for the installed binary, the binary is not the one that is running the update, and it did not report a version when run with `--offline --version --json` (it failed, printed something else, or took longer than 10 seconds). The update refuses to install over a binary of unknown version. Check that the installed `slopvac` runs, then run the update again. |
| `self-update-failed` | The download of the archive or its `.minisig` failed (a missing signature lands here), or extraction or replacement failed, or the platform has no self-update support. It is also the refusal when `SLOPVAC_CACHE_DIR`, `XDG_CACHE_HOME` or `HOME` names the cache directory and is set but not valid UTF-8. The message names the variable, and nothing is fetched. |

The lookup reads GitHub's latest release first, and uses it only when its tag is a stable app tag, `vX.Y.Z`, and its `draft` and `prerelease` flags are both present as the boolean `false`. GitHub can mark another release as latest, such as an SDK release `slopvac-plugin-vX.Y.Z` or a plugin release `plugin-<name>-vX.Y.Z`. Then the lookup lists the newest 100 releases and takes the highest `vX.Y.Z` whose `draft` and `prerelease` flags are both the boolean `false`. A missing, null or non-boolean flag on either endpoint disqualifies the release. The update notice of `lint`, `doctor` and `prime` uses the same lookup. Installs from a wheel read PyPI instead.

If the release found is not newer than the running binary, `slopvac self update` reports that it is up to date and exits 0.

Before it replaces the binary, the update takes the lock `slopvac.update.lock` beside it and works out which version is installed there. The running version counts only while the file on disk still has the same SHA-256 as the running binary. A file that another installer replaced since the process started therefore cannot be overwritten with an older release. The update uses the highest version that the file's fingerprint vouches for: a matching record in the lock file, or the running version. When nothing vouches for the file, the update runs it with `--offline --version --json` and reads the version from the output. It refuses when that fails.

How the workflows sign:

- `scripts/install_minisign.sh` installs a pinned minisign release and checks its sha256 before it runs anything.
- `scripts/release_signing.py sign` writes the secret from `MINISIGN_SECRET_KEY` to a mode 600 file under `RUNNER_TEMP`. It signs every file in the artifact directory with the trusted comment for the version in `--version`, deletes the key file, and verifies each signature against `keys/slopvac-release.pub`. Only the signing step sees the secret. The step never prompts, so an encrypted key fails the job.
- `release-sign.yml` signs every dist artifact, the formula included, before `announce` uploads them, and `announce` waits for it. It refuses any tag that is not a stable `vX.Y.Z`. dist runs it for a prerelease too (`publish-prereleases = true`), because `announce` accepts a skipped publish job.
- In `publish-pypi.yml` the `sign` job signs a candidate's archives, checksums and wheels before the PyPI upload, and the `prerelease` job attaches the signatures. For a stable tag, `release-sign.yml` signs the wheels before `announce` publishes the release with their `.minisig` files, and the `release-signatures` job of `publish-pypi.yml` verifies every wheel against those release assets before the PyPI upload. A published release holds no unsigned dist asset.
- The step fails closed. Without the public key file or the secret, the job stops before it uploads. `publish-pypi.yml` also checks for the key in `validate`. Candidate wheels on PyPI carry no `.minisig`; the signed copies are on the GitHub prerelease. A stable release has no wheels on GitHub, only their signatures.

To rotate the key, follow [Rotate the key](maintainer-setup.md#rotate-the-key). Releases already published keep verifying against the key that signed them. Keep the old public key under `keys/` with its key id in the file name, and record the change in the release notes.

## Check a change without publishing

```sh
dist plan --tag v<version>
dist generate --check
dist build --artifacts=local --tag v<version>
```

`dist plan` needs a tag whose version equals the version in `Cargo.toml`. `release.yml` runs on no pull request (`pr-run-mode = "skip"`): a pull request commit has no merge-queue release build to fetch. To run the whole workflow, dispatch it with `tag=dry-run`, as [How a release flows](#how-a-release-flows) shows.

## Maintainer setup

A maintainer must do these once. No workflow does them.

- Create the `MINISIGN_SECRET_KEY` secret from the key described in [maintainer setup](maintainer-setup.md#release-signing-key) in the `release`, `candidate-signing` and `revocations` environments. No repository-level copy exists, and a test fails when a job reads a `MINISIGN_*` secret without declaring an environment. Release and candidate jobs stop without the secret or the committed public key.
- Create the `slopvac/homebrew-tap` repository and install the release GitHub App on it (Contents and Pull requests: read and write). The `publish-homebrew` action mints a short-lived token for the tap alone from the App credentials, the `RELEASE_APP_CLIENT_ID` variable and the `RELEASE_APP_PRIVATE_KEY` secret of the `release-app` environment, so no tap token secret exists.
- Configure the release-please GitHub App, as the flow section describes, and set the repository variable `RELEASE_APP_SLUG` to the App's slug. `pin-check.yml` and the ruleset pins read it.
- Give the release GitHub App the repository permission Administration: Read-only, and accept the new permission on the organization installation. The tag ruleset check mints a token from the App with only that permission to read bypass actors. If minting fails, the release stops with a message that names the permission.
- Create the tag ruleset described next.
- Enable GitHub immutable releases in the repository settings. Once a release is published, its tag and assets then cannot change. The flow above fits this: assets attach before the release is published.

Only a user with write access can dispatch `release.yml`, and `release-sign.yml` stops any tag that is not a plain `v<major>.<minor>.<patch>`, so it never publishes a prerelease. `publish-pypi.yml` publishes the binary wheels to PyPI, and what it does with the GitHub release depends on the tag:

- Stable `vX.Y.Z`: it only reads the release. `release-sign.yml` signs the wheels before `announce` publishes the release with their `.minisig` files, and `publish-pypi.yml` verifies each wheel against those files before the upload.
- Candidate `rc/vX.Y.Z-rc.N`: it writes the release. Its `prerelease` job attaches the archives, checksums, wheels and `.minisig` files to the unpublished prerelease that release-please made, or creates one, and publishes it.

`release.yml` never uploads to PyPI, so the two cannot publish the same thing. [Release candidates](candidates.md) run from `publish-pypi.yml` on `rc/vX.Y.Z-rc.N` tags; `release.yml` does not handle them.

### Protect version tags

Create a repository ruleset with these settings:

- Target: tags, matching `refs/tags/v*`.
- Enforcement: active. A ruleset in `evaluate` or `disabled` mode does not count.
- Rules: restrict updates, restrict deletions, and block force pushes. In the API these are `update`, `deletion`, and `non_fast_forward`.
- Bypass list: empty, or only the repository admin role or an organization admin. Any other bypass actor (a write role, a team, an app, a user, or a deploy key) lets that actor move the tag, so the check rejects the ruleset whatever the bypass mode.

The release flow creates only immutable `vX.Y.Z` tags, plus the release candidate and plugin tags, and never creates or moves a major tag such as `v3`. The ruleset would block moving one anyway. Documentation therefore pins the Action to a full commit SHA with the version as a trailing comment, for example `slopvac/slopvac@<SHA> # v3.0.0`. Before the `v3.0.0` tag exists, the docs show a placeholder in place of the SHA, and `tests/test_action_pin_docs.py` checks both forms.

This ruleset does not limit who creates `v*` tags; that takes the separate `v*` creation ruleset described in [maintainer setup](maintainer-setup.md#the-release-app-environment).

Without this ruleset, someone who can write tags could move a tag after the checks pass. The `verify-tag` check narrows that window, and the ruleset closes it.

### Protect plugin tags

Plugin releases use `plugin-<name>-vX.Y.Z` tags, and they need their own ruleset. The `v*` ruleset does not match them. Create a second repository ruleset with the same settings as the `v*` ruleset, except for the target:

- Target: tags, matching `refs/tags/plugin-*`.
- Enforcement: active.
- Rules: `update`, `deletion` and `non_fast_forward`.
- Bypass list: empty, or only the repository admin role or an organization admin.

`scripts/release_ruleset.py` holds one spec for each tag family: the `v*` release tags and the `plugin-*` plugin tags. `check` picks the spec from the tag. A `vX.Y.Z` tag needs a trusted ruleset that covers `refs/tags/v<semver>`, and a `plugin-<name>-vX.Y.Z` tag needs one that covers its own ref. A ruleset on `refs/tags/v*` never counts for a plugin tag, and one on `refs/tags/plugin-*` never counts for a release tag. For a plugin tag the script counts an include only if it is `~ALL`, `refs/tags/*`, `refs/tags/**`, `refs/tags/**/*`, `refs/tags/plugin-*`, or the exact tag ref. The `ruleset` job of `plugin-release.yml` runs the check on the plugin tag before a publishing run builds.

GitHub can restrict who creates a matching tag. The `creation` rule allows only the bypass actors to create it, and a bypass list can hold a GitHub App. Plugin tags use this: only the release App, the one that runs release-please, creates them. Put the limit on a separate ruleset. An App bypass on the immutability ruleset would also let the App move and delete plugin tags. Create a third repository ruleset:

- Target: tags, with exactly one include, `refs/tags/plugin-*`, and no exclude. A wider target such as `~ALL` would also stop maintainers from pushing the `rc/v*` candidate tags.
- Enforcement: active.
- Rules: `creation` and no other rule.
- Bypass list: the release App with the bypass mode "always". You may add the repository admin role or an organization admin. Add no other actor.

Then pin the rulesets again with `--release-app` (see [pin the tag rulesets](maintainer-setup.md#pin-the-tag-rulesets)). `update-pins` reads the bypass lists with your admin token and refuses to pin when:

- a creation ruleset aimed at plugin tags has a target other than exactly `refs/tags/plugin-*`;
- the creation ruleset has any rule besides `creation`;
- its bypass list lacks the release App, or lists an actor other than the App and admins;
- an immutability ruleset lists the App.

It writes the creation ruleset to the pin file under `plugin_tag_creator`, together with the App slug and ID, apart from the immutability pins. `check` on a plugin tag then requires:

- the update, deletion and non-fast-forward rules from pinned immutability rulesets;
- the `creation` rule from a ruleset pinned under `plugin_tag_creator`, unchanged since pinning, with only that rule and exactly the `refs/tags/plugin-*` target.

A `creation` rule on any other ruleset does not count, even an admin-only one. Without a `plugin_tag_creator` pin, all plugin tags fail. When GitHub shows the bypass list of the creation ruleset, it must be the pinned App and, at most, admins. The release App token can bypass the creation ruleset, so `check` accepts a reading token that can bypass a pinned creation ruleset. It still refuses a reading token that can bypass any immutability rule.

The `tag` job of `release-sign.yml` runs `scripts/release_ruleset.py check` before it creates a `vX.Y.Z` tag, and `release-provenance.yml` runs it again on every `vX.Y.Z` tag of major 3 and later. The script is read-only. It lists the tag rulesets (`GET /repos/{owner}/{repo}/rulesets`) and reads each one (`GET /repos/{owner}/{repo}/rulesets/{id}`).

It trusts a ruleset that covers the tag only when all of these hold. The ruleset is active, and `current_user_can_bypass` is `never` for the reading token. Its ID and `updated_at` match an entry in `scripts/release_ruleset_pins.json`.

The active, trusted rulesets that cover the tag must together enforce the update, deletion and non-fast-forward rules. If the ruleset was edited, the check fails until a maintainer reviews it and updates the pin. When GitHub shows `bypass_actors`, the script also requires them to be the repository admin role (role id 5) or organization admins. It fails the release when the ruleset is missing, inactive, too narrow, changed since it was pinned, bypassable, or unreadable.

GitHub matches ref patterns with `fnmatch` under `File::FNM_PATHNAME` and adds the `~ALL` and `~DEFAULT_BRANCH` tokens (see [Creating rulesets for a repository](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/managing-rulesets/creating-rulesets-for-a-repository)). The check does not reimplement that matching. It counts an include only if it is `~ALL`, `refs/tags/*`, `refs/tags/**`, `refs/tags/**/*`, `refs/tags/v*`, or the exact tag ref, so use one of these. It treats an exclude as excluding the tag unless it provably cannot match.

The ruleset endpoints are documented in the GitHub REST reference for [repository rules](https://docs.github.com/en/rest/repos/rules). GitHub returns `bypass_actors` only to a caller that can write the ruleset, which the release token cannot, so the pin stands in for reading them. `updated_at` changes on each edit of a ruleset, and `current_user_can_bypass` tells the reading token whether it can bypass the ruleset. Each workflow that runs the check mints a token from the release App (`actions/create-github-app-token`), scoped to this repository with `permission-administration: read` and nothing else. That token is `GH_TOKEN` for the check step only. GitHub omits `current_user_can_bypass` for a caller it does not identify, so the check fails closed for such a reader. If the first release fails with a 403 or 404 although the ruleset exists, the check failed closed as designed; confirm that the App has Administration: Read-only on the installation.

To test the token and the check without a release, a maintainer dispatches `release-provenance.yml` with a `tag` input (for example `gh workflow run release-provenance.yml -f tag=v2.9.1`). That run mints the token and runs only the ruleset check against the tag. It skips the candidate checks. The workflow must exist on the default branch before it can be dispatched.

## Workflow safety

`release.yml` is dist's template, unedited. It reads the dispatch input `tag` in `run:` scripts as `${{ }}` text, and holds a workflow-level `contents: write` that `announce` uses (an approved departure in [engineering.md](../engineering.md)). Only a user with write access can dispatch it. `.github/zizmor.yml` and `.github/actionlint.yaml` list the template's findings for this one file.

The repository's own jobs keep the earlier rules:

- `release-verified.yml`, `release-sign.yml` and `release-after.yml` read the tag from dist's plan through an environment variable, never as `${{ }}` inside a script.
- dist calls them with `secrets: inherit`. The setting forwards repository and organisation secrets, and this repository keeps every secret in an environment: `release` for the signing key, `release-app` for the release App key. A called job reaches an environment secret only when it names the environment, and only when that environment admits the run's ref. A stable `release.yml` run starts on the branch `release-verify/vX.Y.Z`, so both environments admit the protected `release-verify/v*` branches ([the release-app environment](maintainer-setup.md#the-release-app-environment) lists every pattern).
- The sign job installs and runs no dist and no downloaded file, and edits no built artifact.
- The `tag` job mints the release App's token with Contents write and uses it for the one `POST` that creates the tag. It reads the run's jobs and the tag with the workflow token, which holds `contents: read` and `actions: read`.
- The tap job mints a token for `slopvac/homebrew-tap` alone, with Contents and Pull requests write, through `publish-homebrew`.
- The stable PyPI upload is the `publish` job of `publish-pypi.yml`. It uploads the wheels of the merge queue's release build for the tag's commit, and its `provenance` job runs the passed-candidate check and the tag ruleset check of `release-provenance.yml`.

## Publish order and recovery

Each release of major 3 and later publishes in this order: tests and builds with attestations, signatures, the tap pull request, the tag and the GitHub Release, then PyPI. The tap pull request merges only after the release exists, and a merged tap pull request cannot be undone by the workflow. Retry a failed job by the one rule in [how a release flows](#how-a-release-flows). A failure at or before `announce` reruns all jobs of the `release.yml` run. A failure in `release-after.yml` reruns only its failed jobs. If the `tag` job fails after the tap pull request opened, close that pull request. If `announce` fails, the tag exists: leave the tap pull request open. If PyPI fails, rerun the `publish-pypi.yml` run. If a published release is bad, first handle its tap pull request (`ciwf/slopvac-<version>` in `slopvac/homebrew-tap`). While it is unmerged, remove it from the merge queue if it is queued, then close it and delete its branch, so it can never merge URLs for deleted assets. Once it has merged, revert its commit in the tap by hand. Then delete the GitHub release and the tag. With immutable releases enabled, GitHub keeps a deleted release's tag name reserved, so the fix ships as a new version.

## Test an installed release

`.github/workflows/release-smoke.yml` installs a published release from the archive of each of the four tested targets (Linux x86_64 glibc and musl, Linux arm64, macOS arm64), after checking the published `.sha256` file. It runs `slopvac --version` and compares the output with the tag.

The `smoke` job of `release-after.yml` dispatches it with the tag once `announce` has published the release. To test a stable release again, run the workflow from the Actions tab and give its `vX.Y.Z` tag, or run it with the latest one:

```sh
tag="$(gh release view --repo slopvac/slopvac --json tagName --jq .tagName)"
gh workflow run release-smoke.yml --ref main -f tag="$tag"
```

`scripts/release_smoke.py` accepts `vX.Y.Z` and `rc/vX.Y.Z-rc.N` and rejects anything else, and the tag reaches shell steps only through the environment. Tags of major 2 and earlier are skipped, because dist did not build them.

Do not use this workflow for a candidate. Candidate tags are `rc/vX.Y.Z-rc.N`, and they have their own workflow, which takes the full tag ([fill the evidence file](readiness-gate.md#fill-the-evidence-file)):

```sh
gh workflow run release-candidate-smoke.yml --ref main -f tag=rc/vX.Y.Z-rc.N
```

`.github/workflows/release-smoke-homebrew.yml` runs `brew install slopvac/tap/slopvac` on Linux and macOS and compares `slopvac --version` with the tag, once, with no retry. When `Release` completes, the tap pull request is still open, so `release-smoke.yml` does not check Homebrew. The workflow also accepts a `repository_dispatch` event of type `homebrew-tap-merged` with `client_payload.tag` set to the tag, for the tap to send when a `ciwf/slopvac-*` pull request merges. No sender exists yet: an event in `slopvac/homebrew-tap` starts no workflow here on its own, so the tap needs a workflow and a token that may write to this repository. Until that is deployed, dispatch the check by hand. After the tap pull request lands (step 5 of the release order), run `gh workflow run release-smoke-homebrew.yml -f tag=vX.Y.Z` or start it from the Actions tab. When the sender is deployed and no run appears after the merge, dispatch by hand the same way. The check runs only when the tag is the repository's latest stable release, because the tap serves only that one; for any other tag it logs why it skipped.

Neither workflow has run yet, because both need a published release. The first real release is their first test.
