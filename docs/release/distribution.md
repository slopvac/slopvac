# Distribution

The `slopvac` binary ships through cargo-dist (`dist`). The configuration lives in `dist-workspace.toml`, and `dist generate` writes `.github/workflows/release.yml` from it. Do not edit the workflow by hand. Regenerate it with `scripts/dist_generate.sh`, never with a bare `dist generate`.

## What a release contains

- Archives for four targets:
  - macOS arm64.
  - Linux arm64 and x86_64 (glibc).
  - Linux x86_64 (musl).
- A Homebrew formula, opened as a pull request on `slopvac/homebrew-tap`. The release ships no shell installer.
- GitHub build attestations, checksums, a CycloneDX SBOM, and binaries built with `cargo-auditable`.
- A minisign signature (`<file>.minisig`) for every published file: archives, the Homebrew formula, checksum files, and the SBOM.
- Third-party notices. Before a release, check that they keep the notice of every MPL-2.0 crate in the binary and name its crates.io source, as [MPL-2.0 section 3.2](https://www.mozilla.org/en-US/MPL/2.0/#distribution-of-executable-form) requires; `cargo-deny` does not check this. They also carry the PCRE2 notice.

## Windows

3.0 ships no native Windows build. Windows users run the Linux build under WSL. Inside a WSL distribution, any of these installs work:

- uv, pip or mise.
- Homebrew on Linux.
- a Linux release archive.
- `uvx slopvac`.

Native Windows is a 3.x feature (epic `slopvac-8l4.18.8`). The release builds no Windows target, PowerShell installer or Windows wheel, and the release gate needs no Windows item.

## How a release flows

Release-please owns the version, the tag, and the release notes. dist owns the artifacts. Neither creates the other's objects:

1. A maintainer merges the release PR. Release-please creates the `vX.Y.Z` tag and an unpublished GitHub release for it (`"draft": true` and `"force-tag-creation": true` in `release-please-config.json`). Without `force-tag-creation`, GitHub creates no tag until a release is published.
2. The tag push starts `release.yml`. The `route` job reads the major version. From major 3 on, the dist pipeline runs; earlier tags take the 2.x path below.
3. The pipeline runs the provenance gate and the tag ruleset check (`release-provenance.yml`), and builds the artifacts only after both pass.
4. The `host` job checks every signature against the committed key. It then mints the release token and uploads the verified artifacts and signatures to the unpublished release. It runs no dist. Before it publishes, it waits until the `Attach the stable wheel signatures` job of the `publish-pypi.yml` run for the same tag and commit has succeeded (`release_provenance.py check-peer-gate --job-suffix`), because a published release is immutable and refuses later assets. The wait fails closed: no such run, two runs, a failed or skipped job, or two hours without a result stops the job and leaves the release unpublished. Right before it publishes, it checks again that the tag still points at the workflow commit. Then it publishes the release (`create-release = false` in `dist-workspace.toml`, so the release stays the one release-please made).
5. Last, the Homebrew job opens a `ciwf/slopvac-<version>` pull request on the tap through the ci-workflows `publish-homebrew` action. The release ends with that pull request open. The job leaves `auto-merge` off and the tap has auto-merge disabled, so nothing merges it by itself:

   1. A maintainer lands the tap pull request with `delivery_land`, and only for a release the owner cut.
   2. Dispatch `release-smoke-homebrew.yml` by hand (see [Test an installed release](#test-an-installed-release)). The tap does not send its `homebrew-tap-merged` event yet, so no run starts on its own. Once the tap sender is deployed, use the run it starts and dispatch by hand only when no run appears.

   The job runs for a prerelease only when dist's `publish_prereleases` is true. The config does not set `publish-prereleases`, so a candidate opens no tap pull request. If one opens anyway, close it instead of landing it. The [promotion steps](candidates.md#promote-to-stable) list the smoke dispatch as the step before the announcement.

   If nobody lands the pull request, `brew install slopvac/tap/slopvac` keeps installing the last published version, and no check reports it. If it is landed but nobody dispatches the smoke test, the tap serves the new version and no check has installed it.

The release-please token matters. A tag that the default `GITHUB_TOKEN` creates does not start `release.yml`, because GitHub runs no workflow for events that token causes. The release-please workflow mints the GitHub App token from the `RELEASE_APP_CLIENT_ID` variable and the `RELEASE_APP_PRIVATE_KEY` secret of the `release-app` environment. A failed mint fails the job, so the workflow never falls back to `GITHUB_TOKEN`, whose tags would leave the release unpublished. Configure the App before relying on this flow.

### Releases before 3.0

A tag with major version below 3 does not go through dist. The `publish-legacy-release` job publishes the release that release-please made, so a 2.x release ends as it did when release-please published it directly. Right before it publishes, the job runs the same tag protection as the dist path: the ruleset check, then `verify-tag` (the remote tag must still equal the workflow commit). It also runs `release_provenance.py check-draft`, which reads the release read-only and fails unless it is unpublished and its author is `github-actions[bot]` or `<slug>[bot]`, where the repository variable `RELEASE_APP_SLUG` holds the release-please App's slug. When release-please runs with the App token, its releases are authored by `<slug>[bot]`, so `RELEASE_APP_SLUG` is required: without it the legacy publish job stops at `check-draft` and the 2.x release stays unpublished. The candidate gate does not apply to 2.x. There is no 2.x PyPI flow any more: `publish-lint.yml` is gone and `task release` refuses a version below 3.0.0. The `route` job fails on a tag it cannot parse instead of skipping the checks.

### Plugin versions

Each first-party plugin in `plugins/<name>/` has its own version and its own release PR. `scripts/sync_release_please_crates.py` generates one release-please package per directory that holds a `slopvac-plugin.toml`. Name the directory after the manifest `id`, using a name that fits the plugin tag name rule. Each package has:

- Component `plugin-<name>`, tagged `plugin-<name>-vX.Y.Z`.
- Its own `CHANGELOG.md` in the plugin directory.
- A version bump in the manifest `version` key.
- The same `draft` and `force-tag-creation` settings as the root package.

The root package lists every plugin directory under `exclude-paths`. Release-please skips a commit for the root package only when every file the commit changes sits under one of those directories. Release-please 17.6.0 (`src/util/commit-exclude.ts`) matches an `exclude-paths` entry only as a directory prefix, so it cannot exclude `release-please-config.json`. Adding a plugin changes that file, which sits outside every plugin directory. That change alone makes a releasable commit count for the root package and bump the binary. A releasable commit has a `feat`, `fix` or `perf` type, or a breaking change.

Once a plugin exists, the config sets `separate-pull-requests`, so a plugin release never shares a PR with a binary release. A new plugin gets no `.release-please-manifest.json` entry, because release-please reads an entry as a released version and would propose the next one. Instead, the script keeps `initial-version` equal to the plugin manifest `version` until the manifest has an entry for the plugin. Release-please adds that entry with the first release. After that, the script leaves `initial-version` alone. The `generated: regenerate and compare` step of the `Fast checks` job runs the script through the `release-please` entry of `scripts/generated.py`, and it fails when:

- A plugin has no package.
- An unreleased plugin's `initial-version` is stale.
- A plugin manifest `version` is not a SemVer version.

Release-please parses every manifest version at startup. One version it cannot parse stops every package, the root included.

The config sets `commit-search-depth` to 1500, so the root release notes reach back to the last binary release. It also sets a top-level `bootstrap-sha` at the v2.18.1 release commit. A package with no release tag yet reads only commits after it. Without it, an older empty commit with a `Release-As: 2.18.0` footer falls inside the search window, and release-please would propose 2.18.0 for a new plugin. A package with a release tag starts from that tag, so the setting needs no change for later plugins.

#### Add a plugin without a binary release

1. In one PR, add `plugins/<name>/`, run `task sync-release-please`, and commit the plugin with the generated config. Give the PR a `chore:` title, because the squash commit takes the title. Before you merge, read the final squash message, both title and body. GitHub copies the branch commit messages into the squash body. Remove every `BREAKING CHANGE:` marker and every `Release-As:` footer from it. With either marker, the changelog writer keeps a `chore` commit and release-please releases it. Without them, a `chore` commit releases nothing, so neither the root package nor the plugin gets a release PR from it.
2. In a second PR, cut the first plugin release with a commit that changes only files in `plugins/<name>/`, for example its `CHANGELOG.md`. Give it a `feat(<name>):` title. Release-please proposes the package's `initial-version`, which is the manifest version. Make sure that the commit changes no file outside `plugins/<name>/`. When the commit changes only plugin files, release-please skips it for the root package and opens a release PR for `plugin-<name>` only.

The `Fast checks` job enforces the `chore:` title. `scripts/ci/check_plugin_title.py` fails a pull request that adds or removes a `plugins/<name>/` directory under a title that release-please releases. Such a title has a type whose changelog section `release-please-config.json` shows, or is any `!` title. After you retitle the PR, re-run `Quick checks`, which reads the current title. The merge queue checks the squash commit's title again.

A later plugin change stays out of the root package when its commit changes only files in `plugins/<name>/`. Removing a plugin changes the config and the manifest too, so give that PR a `chore:` title as well.

A plugin tag does not start `release.yml`, because `plugin-*` does not match `v*`. The plugin release workflow that signs and pushes plugins is not on main yet. Until it lands, a merged plugin release PR leaves an unpublished GitHub release and its tag.

#### Pull request checks

The plugin steps of the `Fast checks` job in `test.yml` check each plugin directory that a pull request or merge-queue entry changes. A manual run checks every plugin. The job reports through `ci-gate`, whose `ci-gate / verdict` check the main ruleset requires, and it builds nothing when no plugin changed. `scripts/ci/plugins_check.py` holds the checks:

- `slopvac plugins validate` and `slopvac plugins test` must exit 0 with the binary built from the PR head. Exit 2, incomplete, fails too.
- The same two commands must pass with the latest stable v3 release. The job downloads the archive that matches its runner (`x86_64-unknown-linux-gnu` on the x64 runner of `Quick checks`) and checks its published sha256. It then checks the minisign signature against `keys/slopvac-release.pub`, and the trusted comment must name that archive and release. While GitHub lists no v3 release, the job skips this step with a notice. A release listing that is not well-formed fails the job, and so does an API, download or verification error.
- The manifest `version` must be a SemVer version. When the plugin's `CHANGELOG.md` has a version heading outside a fenced code block, the top one must equal the manifest `version`.
- A change that raises `slopvac_api` above the base manifest needs a breaking-change PR title, such as `feat(<name>)!: ...`, so that release-please bumps the plugin's major version. The job reads the title of the PR through the read-only token. After you fix the title, re-run `Quick checks`; the merge queue reads the title again. A release PR whose manifest major is already above the base passes, and so does a new plugin.

- `slopvac plugins build` must exit 0 twice, and the two OCI layout digests must match. Each build runs in a fresh copy of the plugin directory, so the second cannot reuse the first. The build runs with a fixed `SOURCE_DATE_EPOCH`, a fixed key id and a placeholder target, so it needs no secret and no registry. This check runs with both the HEAD binary and the release binary. The HEAD binary always builds. A release binary that answers `plugins build --help` with an unrecognized-subcommand error predates the command, so the job skips its double-build with a notice. Any other failure of that probe fails the job. Both digests must be sha256 OCI digests. The failure message names the plugin, the binary and both digests.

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
- Both workflows pass the version from the validated tag through an environment variable. The `sign` job signs in `release.yml`, before the `host` job uploads to the unpublished release. In `publish-pypi.yml` the `sign` job signs the archives, checksums and wheels before the PyPI upload, and the `prerelease` job attaches the signatures. A published release holds no unsigned asset.
- The step fails closed. Without the public key file or the secret, the job stops before it uploads. `publish-pypi.yml` also checks for the key in `validate`. Candidate wheels on PyPI carry no `.minisig`; the signed copies are on the GitHub prerelease. A stable release has no wheels on GitHub. The `sign-stable` job signs the stable wheels before the PyPI upload, and the `stable-signatures` job attaches the `.minisig` files to the stable GitHub release as release assets. It uploads only to the unpublished release that `release.yml` later publishes, so it fails when that release is already published. `release.yml` does not publish until this job has succeeded. Candidate signatures have no such race: the `prerelease` job of `publish-pypi.yml` creates the release and attaches them, and `release.yml` never runs for a candidate tag.

To rotate the key, follow [Rotate the key](maintainer-setup.md#rotate-the-key). Releases already published keep verifying against the key that signed them. Keep the old public key under `keys/` with its key id in the file name, and record the change in the release notes.

## Check a change without publishing

```sh
dist plan --tag v<version>
dist generate --check
dist build --artifacts=local --tag v<version>
```

`dist plan` needs a tag whose version equals the version in `Cargo.toml`. On pull requests the `plan` job in `release.yml` runs the same check (`pr-run-mode = "plan"`), so nothing builds or publishes from a branch.

The dry run starts only when a pull request changes a file it reads: `dist-workspace.toml`, `Cargo.toml`, `Cargo.lock`, any `crates/*/Cargo.toml`, `release.yml`, `release-provenance.yml`, or the install and provenance scripts (`scripts/install_cargo_dist.sh`, `scripts/release_provenance.py`, `scripts/release_ruleset.py`). `dist plan` reads the whole Cargo workspace, so every workspace manifest counts: a manifest edit that turns dist on for another binary starts it. Source-only and documentation-only changes skip it. The filter lives in `scripts/patch_release_workflow.py`; change it there and update the `on` pin.

## Maintainer setup

A maintainer must do these once. No workflow does them.

- Create the `MINISIGN_SECRET_KEY` secret from the key described in [maintainer setup](maintainer-setup.md#release-signing-key) in the `release`, `candidate-signing` and `revocations` environments. No repository-level copy exists, and a test fails when a job reads a `MINISIGN_*` secret without declaring an environment. Release and candidate jobs stop without the secret or the committed public key.
- Create the `slopvac/homebrew-tap` repository and install the release GitHub App on it (Contents and Pull requests: read and write). The `publish-homebrew` action mints a short-lived token for the tap alone from the App credentials, the `RELEASE_APP_CLIENT_ID` variable and the `RELEASE_APP_PRIVATE_KEY` secret of the `release-app` environment, so no tap token secret exists.
- Configure the release-please GitHub App, as the flow section describes, and set the repository variable `RELEASE_APP_SLUG` to the App's slug. It is required: the 2.x publish job accepts only releases authored by `github-actions[bot]` or `<slug>[bot]`, and stops otherwise.
- Give the release GitHub App the repository permission Administration: Read-only, and accept the new permission on the organization installation. The tag ruleset check mints a token from the App with only that permission to read bypass actors. If minting fails, the release stops with a message that names the permission.
- Create the tag ruleset described next.
- Enable GitHub immutable releases in the repository settings. Once a release is published, its tag and assets then cannot change. The flow above fits this: assets attach before the release is published.

A pushed version tag starts the workflow, so only maintainers tag. The workflow starts only on plain `v<major>.<minor>.<patch>` tags, so it never publishes a prerelease. `publish-pypi.yml` also starts on the same tag. It publishes the binary wheels to PyPI, behind the same provenance gate. It touches the GitHub release only to attach the wheel signatures to the unpublished release. This workflow never uploads to PyPI, so the two cannot publish the same thing. [Release candidates](candidates.md) run from `publish-pypi.yml` on `rc/vX.Y.Z-rc.N` tags; this workflow does not handle them.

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

`scripts/release_ruleset.py` holds one spec for each tag family: the `v*` release tags and the `plugin-*` plugin tags. `check` picks the spec from the tag. A `vX.Y.Z` tag needs a trusted ruleset that covers `refs/tags/v<semver>`, and a `plugin-<name>-vX.Y.Z` tag needs one that covers its own ref. A ruleset on `refs/tags/v*` never counts for a plugin tag, and one on `refs/tags/plugin-*` never counts for a release tag. For a plugin tag the script counts an include only if it is `~ALL`, `refs/tags/*`, `refs/tags/**`, `refs/tags/**/*`, `refs/tags/plugin-*`, or the exact tag ref. No workflow calls the check for plugin tags yet; the plugin release workflow will.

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

A `creation` rule on any other ruleset does not count, even an admin-only one. Without a `plugin_tag_creator` pin, every plugin tag fails. When GitHub shows the bypass list of the creation ruleset, it must be the pinned App and, at most, admins. The release App token can bypass the creation ruleset, so `check` accepts a reading token that can bypass a pinned creation ruleset. It still refuses a reading token that can bypass any immutability rule.

`release-provenance.yml` runs `scripts/release_ruleset.py check` on every `vX.Y.Z` tag of major 3 and later, and the 2.x publish job runs it too. The script is read-only. It lists the tag rulesets (`GET /repos/{owner}/{repo}/rulesets`) and reads each one (`GET /repos/{owner}/{repo}/rulesets/{id}`).

It trusts a ruleset that covers the tag only when all of these hold. The ruleset is active, and `current_user_can_bypass` is `never` for the reading token. Its ID and `updated_at` match an entry in `scripts/release_ruleset_pins.json`.

The active, trusted rulesets that cover the tag must together enforce the update, deletion and non-fast-forward rules. If the ruleset was edited, the check fails until a maintainer reviews it and updates the pin. When GitHub shows `bypass_actors`, the script also requires them to be the repository admin role (role id 5) or organization admins. It fails the release when the ruleset is missing, inactive, too narrow, changed since it was pinned, bypassable, or unreadable.

GitHub matches ref patterns with `fnmatch` under `File::FNM_PATHNAME` and adds the `~ALL` and `~DEFAULT_BRANCH` tokens (see [Creating rulesets for a repository](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/managing-rulesets/creating-rulesets-for-a-repository)). The check does not reimplement that matching. It counts an include only if it is `~ALL`, `refs/tags/*`, `refs/tags/**`, `refs/tags/**/*`, `refs/tags/v*`, or the exact tag ref, so use one of these. It treats an exclude as excluding the tag unless it provably cannot match.

The ruleset endpoints are documented in the GitHub REST reference for [repository rules](https://docs.github.com/en/rest/repos/rules). GitHub returns `bypass_actors` only to a caller that can write the ruleset, which the release token cannot, so the pin stands in for reading them. `updated_at` changes on every edit of a ruleset, and `current_user_can_bypass` tells the reading token whether it can bypass the ruleset. The workflow mints a token from the release App (`actions/create-github-app-token`), scoped to this repository with `permission-administration: read` and nothing else. That token is `GH_TOKEN` for this one step only. If the first release fails with a 403 or 404 although the ruleset exists, the check failed closed as designed; confirm that the App has Administration: Read-only on the installation.

To test the token and the check without a release, a maintainer dispatches `release-provenance.yml` with a `tag` input (for example `gh workflow run release-provenance.yml -f tag=v2.9.1`). That run mints the token and runs only the ruleset check against the tag. It skips the candidate checks and publishes nothing. The workflow must exist on the default branch before it can be dispatched.

## Tag safety

A git tag name can hold `$(...)` or backticks, and the generated workflow pastes the tag into shell commands. `scripts/patch_release_workflow.py` rewrites the generated file after `dist generate`:

- Only tags that match `v<digits>.<digits>.<digits>` start the workflow.
- The first step of the plan job rejects any tag that is not exactly `vX.Y.Z`, before dist runs.
- The tag reaches every shell step through an environment variable, never through `${{ }}` inside the script.
- The `custom-release-provenance` plan job runs `release-provenance.yml` and passes it no secrets, and never `secrets: inherit`. The called workflow reads `RELEASE_APP_PRIVATE_KEY` from its own `release-app` environment on a tag or a manual run, and mints nothing on a pull request. The `host` job needs it, so a failed gate cannot let a release through when dist skips the build jobs. The gate runs on every `vX.Y.Z` tag of major 3 and later. It can pass only when a passed [candidate](candidates.md) run exists.
- The gate binds to the commit. `release_provenance.py check-stable` takes the commit the workflow runs on (`$GITHUB_SHA`) and fails when the tag points anywhere else. It reads the candidate runs page by page, up to 1000 runs, and fails closed beyond that. A stable tag inherits the candidate's heavy tier: a passed run counts only when its latest attempt lists one `heavy / heavy-gate` job and one "Heavy tier suites" job, and both concluded success. A skipped, failed, cancelled or missing job, or a job list that cannot be read in full, does not prove the tag.
- The host job re-resolves the tag on the remote (`release_provenance.py verify-tag`, peeled for annotated tags) before it downloads any artifact and again right before it publishes the release. It fails unless the tag still equals `$GITHUB_SHA`. The host job installs and runs no dist and no downloaded file. It verifies every signature against the committed key, then mints the release token and uploads only the verified files. The tag and commit reach the script through environment variables only.
- The build step runs under bash, and the dist flags reach it through environment variables.
- The CycloneDX step output is read as `outputs.paths`, so the SBOM reaches the upload. dist 0.34.0 writes `output`, which is a typo.
- The stable PyPI upload of 3.0.0 and later is the `publish` job in `publish-pypi.yml`. Its `provenance` job calls the same `release-provenance.yml`, and the upload needs it to pass. The wheels are built from the tagged commit that the gate checked, and the upload job runs `verify-tag` first. Both PyPI publishers also run `release_provenance.py check-dist` before each upload. The files must be exactly the expected set, and the project name and version in each file's metadata must match. A build step therefore cannot add a file that the version check never saw.
- Every job in `release.yml` runs with a read-only workflow token (`contents: read`). Two jobs mint a release App token with Contents write: the `host` job (this repository, after it verifies the signatures) and the `publish-legacy-release` job (this repository, for 2.x). The `publish-homebrew-formula` job holds no write permission here: its `publish-homebrew` action mints a token for the `slopvac/homebrew-tap` repository only, with Contents and Pull requests write.

`dist-workspace.toml` sets `allow-dirty = ["ci"]` so dist accepts the hardened file. The script fails if a dist upgrade changes the template, and `tests/test_patch_release_workflow.py` hardens dist's raw output, `tests/fixtures/release.generated.yml`, and requires the result to equal the committed workflow byte for byte. After changing `dist-workspace.toml` or upgrading dist, run `scripts/dist_generate.sh --save-raw tests/fixtures/release.generated.yml` and commit both files.

The `release-workflow: regenerate and compare` step of the Fast checks job in `test.yml` runs `scripts/dist_generate.sh` with dist at its pin and fails on any diff to `release.yml`, `release_workflow_pins.json` or `dist-workspace.toml`. It catches a hand edit to `release.yml` and a patcher change that was not applied to the committed file. The `release-workflow` class in `.github/ci-paths.yml` scopes it to the generator's inputs on a pull request, and it runs on a merge group and on a manual dispatch. Fast checks skips `push`, so those two events are the backstops after a pull request. The step also fails when HEAD lacks `release.yml`, `release_workflow_pins.json` or `dist-workspace.toml`, because the generator would recreate a deleted file as an untracked one that `git diff` ignores. The job holds read-only permissions and no secret.

### Pinned jobs

`scripts/release_workflow_pins.json` holds a sha256 for every job in `release.yml` and for each workflow-level block (`name`, `on` and `permissions`). Generation fails when a job changes, appears, disappears or gets a new name. It also fails when one of those blocks changes. The error names the job or block. The pins exist because no pattern list can recognize every way a shell step hides a command, so every change to the workflow needs a person to read it.

When a pin fails:

1. Run `git diff .github/workflows/release.yml`. The generator writes the hardened file before it checks the pins, so the diff shows the change.
2. Read the diff for each job the error names. Treat it as you would any change to a release workflow.
3. Run `scripts/dist_generate.sh --update-pins`. This rewrites the pin file. No other command writes it.
4. Commit the workflow and the pin file together. After a dist upgrade, add the raw fixture.

## Publish order and recovery

Each release of major 3 and later publishes in this order: build, upload to the unpublished release, provenance and tag checks, publish with attestations, then the Homebrew formula. The formula points at the release assets, so it must come last, and a merged tap pull request cannot be undone by the workflow. If the formula job fails, rerun that job. If a published release is bad, first handle its tap pull request (`ciwf/slopvac-<version>` in `slopvac/homebrew-tap`). While it is unmerged, remove it from the merge queue if it is queued, then close it and delete its branch, so it can never merge URLs for deleted assets. Once it has merged, revert its commit in the tap by hand. Then delete the GitHub release and the tag. With immutable releases enabled, GitHub keeps a deleted release's tag name reserved, so the fix ships as a new version.

## Test an installed release

`.github/workflows/release-smoke.yml` installs a published release from the archive of each of the four tested targets (Linux x86_64 glibc and musl, Linux arm64, macOS arm64), after checking the published `.sha256` file. It runs `slopvac --version` and compares the output with the tag.

It starts after the `Release` workflow succeeds on a tag push. The workflow has no `release: published` trigger: the host job publishes the release with the release App token, and a `release: published` trigger could start before the assets exist. To test any release again, run the workflow from the Actions tab and give a `tag` such as `v3.0.0`. The tag must be `vX.Y.Z` or `vX.Y.Z-rc.N`; `scripts/release_smoke.py` rejects anything else, and the tag reaches shell steps only through the environment. Tags of major 2 and earlier are skipped, because dist did not build them.

`.github/workflows/release-smoke-homebrew.yml` runs `brew install slopvac/tap/slopvac` on Linux and macOS and compares `slopvac --version` with the tag, once, with no retry. When `Release` completes, the tap pull request is still open, so `release-smoke.yml` does not check Homebrew. The workflow also accepts a `repository_dispatch` event of type `homebrew-tap-merged` with `client_payload.tag` set to the tag, for the tap to send when a `ciwf/slopvac-*` pull request merges. No sender exists yet: an event in `slopvac/homebrew-tap` starts no workflow here on its own, so the tap needs a workflow and a token that may write to this repository. Until that is deployed, dispatch the check by hand. After the tap pull request lands (step 5 of the release order), run `gh workflow run release-smoke-homebrew.yml -f tag=vX.Y.Z` or start it from the Actions tab. When the sender is deployed and no run appears after the merge, dispatch by hand the same way. The check runs only when the tag is the repository's latest stable release, because the tap serves only that one; for any other tag it logs why it skipped.

Neither workflow has run yet, because both need a published release. The first real release is their first test.
