# Maintainer setup for candidates

The stable release prerequisites live in [distribution](distribution.md#maintainer-setup): the Homebrew tap and App access, the minisign secret and public key, the release-please App with Administration: Read-only, the `v*` tag ruleset and immutable releases. Candidates also need the signing key. This page lists only what [release candidates](candidates.md) add. A maintainer does these by hand, because no workflow or script in this repository changes repository, PyPI or GitHub settings.

## PyPI Trusted Publishing

PyPI matches the publishing workflow by file name and environment. Candidates and stable 3.x releases both upload from `publish-pypi.yml`, so register it for the `slopvac` project at <https://pypi.org/manage/project/slopvac/settings/publishing/> before the first candidate:

| Field | Value |
| --- | --- |
| Owner | `slopvac` |
| Repository name | `slopvac` |
| Workflow name | `publish-pypi.yml` |
| Environment name | `pypi` |

The PyPI trusted publisher owner is the `slopvac` GitHub organisation. The release GitHub App is installed on the `slopvac` organisation.

The 2.x registration of `publish-lint.yml` is no longer used: the workflow is gone, and 2.x is frozen at the `v2.18.1` tag.

The plugin SDK is a separate PyPI project, `slopvac-plugin`, and `publish-plugin-sdk.yml` uploads it. The project exists on PyPI and holds releases 0.2.0 and 0.2.1. Its trusted publisher is workflow `publish-plugin-sdk.yml`, with the same owner, repository and environment as above. To register it again, for example on a new project, add a publisher at <https://pypi.org/manage/account/publishing/> with those values. Release-please tags the SDK `slopvac-plugin-vX.Y.Z`, and that tag starts the workflow. No other workflow uploads to PyPI.

The SDK's wheels and its sdist each ship `LICENSE` and `THIRD-PARTY-NOTICES`, and declare one `License-Expression` that covers both:

- Only the musllinux wheels bundle `libgcc_s` (GPL-3.0-or-later WITH GCC-exception-3.1), from the build image that `wheels.yml` pins by digest.
- Only the sdist carries `vendor/`, with the PCRE2 (BSD-3-Clause) and sljit (BSD-2-Clause) sources.
- The SDK notices leave out the command-line tool's section for the musl libc that its binary links statically.

Before an upload, `release_provenance.py check-dist` refuses an SDK wheel or sdist when:

- its licence fields differ from `packages/slopvac-plugin/pyproject.toml`, or its licence files differ from the committed ones;
- the notices do not name a library that the wheel bundles;
- the `.comment` section of its `libgcc_s` names a GCC version other than the one that the notices pin.

The last check reads the version that GCC records in each object it compiles. It does not prove which build of that version made the library: another build of GCC 12.4.0 passes too.

`publish-plugin-sdk.yml` compares each file with the commit it was built from. A dry run of an older tag checks out that tag for the comparison, and takes the check itself from the commit the run started on. The tags `slopvac-plugin-v0.2.0` and `slopvac-plugin-v0.2.1` predate these checks: their `pyproject.toml` names no `license-files`, so a dry run of either fails. Both are already on PyPI.

When Renovate bumps the image digest, check the GCC version, its source and musl-cross-make's patches again in `scripts/third_party_notices.py` and `packages/slopvac-plugin/licenses/musl-cross-make/`.

## The `pypi` environment

In Settings, Environments, `pypi`:

- Add required reviewers (at least one maintainer who did not cut the tag).
- Under deployment branches and tags, allow the `rc/v*`, `v*` and `slopvac-plugin-v*` tag patterns.
- Add no secrets. Trusted Publishing needs none.

## The `crates-io` environment

`publish-crates.yml` publishes the `slopvac-plugin` Rust crate, and no other crate, to crates.io. Nothing in a pull request performs these steps: the owner does them by hand, in this order, before the first publish. GitHub creates a missing environment without protection rules the first time a job names it, so finish steps 1 to 4 before any run reaches the `publish` job.

1. Create the `crates-io` environment in Settings, Environments.
2. Set required reviewers to the owner.
3. Turn off "Allow administrators to bypass configured protection rules", and set the self-review option. The owner chose prevent self-review off: the configuration is required reviewer = owner, self-review allowed, admin bypass disabled, and deployments limited to release tags (step 4). Both options keep the owner as required reviewer and admin bypass off:
   - Prevent self-review on: whoever starts a run cannot approve it, so another eligible account dispatches `publish-crates.yml` and the owner approves. Only choose this when a second account that can write to the repository exists, because otherwise nobody can approve the first publish.
   - Prevent self-review off (the configured choice): the owner dispatches the run and approves it, with one click per publish on a release tag. The required reviewer is then a pause, not a second pair of eyes.
4. Under deployment branches and tags, select the selected-refs option and allow only the `rc/v*` and `v*` tag patterns. Allow no branch.
5. Register the trusted publisher for `slopvac-plugin` on crates.io (the crate's Settings, Trusted Publishing): owner `slopvac`, repository `slopvac`, workflow `publish-crates.yml`, environment `crates-io`. crates.io accepts this only for a crate that exists. If the page is not available yet, do step 6 and the first publish first, then come back to this step.
6. Add the one-time bootstrap token: a crates.io token scoped to `publish-new` for the crate name `slopvac-plugin` that expires within one day, stored as the environment secret `CARGO_REGISTRY_TOKEN` in `crates-io`, never as a repository secret. Create it yourself; no agent creates it. The exception is recorded in [engineering standards](../engineering.md#approved-departures).
7. Revoke the token at crates.io after the first publish, and delete the environment secret.

To publish, run `publish-crates.yml` on the release tag (the tag of the exact crate version: `v3.0.0` or `rc/v3.0.0-rc.N`) with `dry-run` off, and approve the deployment. Who dispatches follows step 3: another eligible account when self-review is prevented, the owner otherwise. The first publish also sets `bootstrap-token` on. Every later publish leaves it off, and the job exchanges its OIDC token for a short-lived crates.io token with the pinned `rust-lang/crates-io-auth-action`. Pull requests that touch the crate run `cargo publish --dry-run` with no secret and no OIDC token.

## npm trusted publishing

`publish-ts-sdk.yml` publishes the TypeScript plugin SDK to npm: `@slopvac/plugin`, `@slopvac/plugin-darwin-arm64`, `@slopvac/plugin-linux-arm64-gnu`, `@slopvac/plugin-linux-x64-gnu` and `@slopvac/plugin-linux-x64-musl` ([the TypeScript plugin SDK on npm](distribution.md#the-typescript-plugin-sdk-on-npm)). Its `npm` job runs in the `npm` environment and needs npm 11.5.1 or later, which the pinned node ships. The owner published 0.1.0 of the five packages by hand. The `npm` environment holds no secret (checked 2027-01-02), and no workflow reads an npm token.

The one-time setup of the organisation and the environment is below. GitHub creates a missing environment without protection rules the first time a job names it. When you set the environment up again, finish steps 2 to 4 before any run reaches the `npm` job.

1. Create the npm organisation `slopvac` at <https://www.npmjs.com/org/create>, or confirm that your npm account can publish to the `@slopvac` scope. Turn on two-factor authentication for the account.
2. Create the `npm` environment in Settings, Environments, and set required reviewers to the owner.
3. Turn off "Allow administrators to bypass configured protection rules". Set prevent self-review as for [the `crates-io` environment](#the-crates-io-environment).
4. Under deployment branches and tags, select the selected-refs option and allow only the `slopvac-plugin-ts-v*` tag pattern. Allow no branch. Add no secret to the environment.

Each package has this trusted publisher for GitHub Actions, in its settings on npmjs.com:

| Field | Value |
| --- | --- |
| Organization or user | `slopvac` |
| Repository | `slopvac` |
| Workflow filename | `publish-ts-sdk.yml` |
| Environment name | `npm` |
| Allowed actions | `npm publish` |

npm expires a trusted publisher that makes no successful publish within 2 days of its creation ([trusted publishing](https://docs.npmjs.com/trusted-publishers)). Until a trusted publisher has published once, check it with `npm trust list <package>` when a release PR of the SDK is ready to merge. Revoke an expired one with `npm trust revoke --id <id> <package>`, then add it again.

Repositories created after 2026-07-15 send an immutable OIDC subject claim, and `slopvac/slopvac` does. npm rejected some such publishes with `package not found` in [npm/cli#9969](https://github.com/npm/cli/issues/9969), still open when this setup was written. If a publish through the trusted publisher fails that way, the run stops at that package, before the packages that follow it in the order. Check the trusted publisher fields against the table, then rerun the `npm` job, which skips the versions already published.

### A new npm package

npm trusted publishing cannot make a package's first publish ([npm/cli#8544](https://github.com/npm/cli/issues/8544)): npm configures a trusted publisher in the settings of a package that exists. So the owner makes a new package's first publish by hand, with a one-time password, from the tarballs that the merge queue built. The exception is recorded in [engineering standards](../engineering.md#approved-departures). Create no npm token for it. No agent does these steps.

1. Merge the SDK's release PR and approve the `npm` deployment of the `publish-ts-sdk.yml` run that its tag starts. The `npm` job names each package that the registry does not have, and publishes nothing.
2. Find the build that the run fetched: the `ts-sdk-dist` artifact of the first attempt of the successful `merge_group` run of `ts-sdk.yml` at the tag's commit. The run's `Fetch the verified build` job names that run and artifact in a notice. In a checkout of the release tag, check both against the API. `<commit>` is what `git rev-parse 'slopvac-plugin-ts-vX.Y.Z^{commit}'` prints:

   ```sh
   gh run list --repo slopvac/slopvac --workflow ts-sdk.yml --event merge_group --status success --commit <commit> --json databaseId,attempt,headSha
   gh api repos/slopvac/slopvac/actions/runs/<queue-run-id>/artifacts --jq '.artifacts[] | select(.name == "ts-sdk-dist") | "\(.id) \(.digest)"'
   ```

   The first command must list one run, `<queue-run-id>`: the one that the notice names, with `attempt` 1. The second command prints the id of the artifact, which must be the one that the notice names, and the SHA-256 digest that GitHub recorded when the merge-queue run uploaded it.
3. Make an empty directory with `mktemp -d` and work in it, so no other file can stand in for a tarball. Download the artifact, check its digest before you extract it, then check the tarballs. Paste the four commands as one block:

   ```sh
   gh api repos/slopvac/slopvac/actions/artifacts/<artifact-id>/zip > ts-sdk-dist.zip &&
   echo '<digest>  ts-sdk-dist.zip' | shasum -a 256 -c - &&
   unzip -q ts-sdk-dist.zip -d ts-sdk-dist &&
   node <checkout>/packages/slopvac-plugin-ts/scripts/publish.mjs check --version X.Y.Z --dir ts-sdk-dist
   ```

   `<digest>` is the digest without its `sha256:` prefix. The `&&` chain ends at the first command that fails, so a failed download, digest check, extraction or package check prints no tarball path. On success, `shasum` prints `ts-sdk-dist.zip: OK` and `check` prints the five tarball paths in publish order. Stop unless you see both, and start again in a new directory.
4. In that directory, check the registry that npm sends `@slopvac` packages to. npm sends a scoped package to the registry that an npmrc names for its scope, even when `--registry` names another:

   ```sh
   npm config get registry
   npm config get @slopvac:registry
   ```

   The first must print `https://registry.npmjs.org/`, and the second `undefined` or `https://registry.npmjs.org/`. Otherwise remove the other registry from your npmrc before you go on.
5. Log in with `npm login --registry https://registry.npmjs.org/`. For each new package, and in the order that `check` printed them, run this command, and enter the one-time password when npm asks for it:

   ```sh
   npm publish <path> --access public --registry https://registry.npmjs.org/ --@slopvac:registry=https://registry.npmjs.org/
   ```

   Publish no package that the registry already has. A version published by hand carries no provenance statement.
6. Rerun the failed jobs of the `publish-ts-sdk.yml` run (`gh run rerun <publish-run-id> --failed`), and approve the deployment again. The `npm` job compares each version published by hand with the verified tarball, stops if one differs, and publishes the rest through trusted publishing.
7. With npm 11.15.0 or later, add the trusted publisher of each new package, and in the package's settings select "Require two-factor authentication and disallow tokens":

   ```sh
   npm trust github <package> --repo slopvac/slopvac --file publish-ts-sdk.yml --env npm --allow-publish
   ```

   The new package's version is already on the registry, so its trusted publisher first publishes at the next release. Because of the 2-day expiry, run this step when that release PR is ready to merge.

## The `candidate-signing` environment

The `sign` job of `publish-pypi.yml` runs in the `candidate-signing` environment and is the only candidate job that reads `MINISIGN_SECRET_KEY`. The job runs only for a publishing run: a push of an `rc/v*` tag, or a manual run on that tag with `dry-run` off. A dry run never signs. In Settings, Environments, `candidate-signing`:

- Under deployment branches and tags, allow only the `rc/v*` tag pattern. Allow no branch and no `v*` tag.
- Add the `MINISIGN_SECRET_KEY` environment secret.
- Add required reviewers only if you want a second approval before signing. The `pypi` environment already gates the upload.

The environment is separate from `release` so that adding `rc/v*` never lets a candidate tag reach the environment that signs stable releases.

## The `release-app` environment

Every job that mints a token from the release GitHub App runs in the `release-app` environment, which holds the App's private key. The stable release jobs are `release-please` in `release-please.yml`, `stable-release` in `release-stable.yml`, `homebrew` and `tag` in `release-sign.yml`, and `tagged` and `branch` in `release-after.yml`. The other jobs are `pin-check` in `pin-check.yml`, `ruleset` in `plugin-release.yml`, `prerelease` in `publish-pypi.yml`, `release` in `publish-plugin-sdk.yml`, `release` in `publish-ts-sdk.yml`, and `provenance` in `release-provenance.yml`. The `provenance` job joins the environment only on a tag or a manual run, the runs that mint a token. In Settings, Environments, `release-app`:

- Under deployment branches and tags, select the selected-refs option and allow the branch `main` and the tags `v*` and `rc/v*`. A tag push runs the workflow file at that tag with the key, so the environment admits a tag pattern only while a creation ruleset covers it. Create these two before you allow the patterns, and make the shared `tags: release tags immutable` ruleset active first: it has the update, deletion and non-fast-forward rules, no bypass, and covers `v*`, `rc/v*` and `plugin-*`. A creation rule alone leaves an existing tag movable, and a moved tag would run another commit's workflow with the key:
  - `tags: v* created by the release app only`: the `creation` rule on `refs/tags/v*`, with the release App as its only bypass actor.
  - `tags: rc/v* created by admins or the release app`: the `creation` rule on `refs/tags/rc/v*`, with the repository admin role and the release App as bypass actors (see [protect candidate tags](#protect-candidate-tags)).

  The [protect version tags](distribution.md#protect-version-tags) setup covers only updates and deletion, so it does not replace the `v*` creation ruleset. The immutable ruleset already covers `plugin-*`. Add `plugin-*` only in this order:
  1. Create the plugin tag creation ruleset from [protect plugin tags](distribution.md#protect-plugin-tags): the `creation` rule, with the release App as its bypass actor.
  2. Pin the rulesets (see [pin the tag rulesets](#pin-the-tag-rulesets)).
  3. Add `plugin-*` to the environment.

  Until then a plugin release fails at the `ruleset` job, and the plugin ruleset check fails closed without the pin anyway.

  The environment also admits `slopvac-plugin-v*` tags, which the `release` job of `publish-plugin-sdk.yml` needs. A creation ruleset limits who creates those tags. The immutable ruleset `tags: release tags immutable` covers `refs/tags/slopvac-plugin-v*` and `refs/tags/slopvac-plugin-ts-v*`, so those tags cannot be updated or deleted.

  The `release` job of `publish-ts-sdk.yml` needs the `slopvac-plugin-ts-v*` tags. The ruleset of step 1 and the environment entry of step 2 exist (checked 2027-01-02). The order to set them up is:
  1. Create the ruleset `tags: slopvac-plugin-ts-v* created by the release app only`: the `creation` rule on `refs/tags/slopvac-plugin-ts-v*`, with the release App as its only bypass actor.
  2. Add `slopvac-plugin-ts-v*` to the environment.
- Also allow the branches `release-verify/v*` in this environment and in the `release` environment, which holds the release signing key. A stable `release.yml` run starts on the branch `release-verify/vX.Y.Z`, which the `stable-release` job creates at the release PR's merge commit, so its sign, tap and tag jobs deploy from that branch. The branch runs its own workflow files with both keys, so the environments admit the pattern only while a ruleset covers it. Set it up in this order:
  1. Create the ruleset `branches: release-verify/v* written by the release app only`: the `creation`, `update`, `deletion` and `non_fast_forward` rules on `refs/heads/release-verify/v*`, with the release App as its only bypass actor. The App creates the branch in `release-stable.yml` and deletes it in `release-after.yml`.
  2. Check that no `release-verify/v*` branch exists: `gh api repos/slopvac/slopvac/git/matching-refs/heads/release-verify/ --jq length` prints `0`. Anyone with write access could create such a branch before the ruleset existed. The ruleset lets only the release App delete one, so your own `gh` login is refused. List them with `gh api repos/slopvac/slopvac/git/matching-refs/heads/release-verify/ --jq '.[].ref'`, and delete each one as the App. To do that, save the script below as `delete-release-branch.sh` and run `bash delete-release-branch.sh <private-key-file> <ref>`, with a ref that the list printed. The key file is a private key of the release App, from the Private keys section of the App's settings. If you generate a key for this, delete it in those settings and delete the file afterwards.

     ```sh
     #!/usr/bin/env bash
     set -euo pipefail
     key_file="$1" ref="$2" repo=slopvac/slopvac
     case "$ref" in refs/heads/release-verify/*) ;; *) echo "not a release-verify ref: $ref" >&2; exit 2 ;; esac
     b64() { openssl base64 -A | tr '+/' '-_' | tr -d '='; }
     client="$(gh variable get RELEASE_APP_CLIENT_ID --repo "$repo")"
     now="$(date +%s)"
     claims="$(printf '{"iat":%s,"exp":%s,"iss":"%s"}' "$((now - 60))" "$((now + 540))" "$client" | b64)"
     unsigned="$(printf '{"alg":"RS256","typ":"JWT"}' | b64).$claims"
     jwt="$unsigned.$(printf %s "$unsigned" | openssl dgst -sha256 -sign "$key_file" | b64)"
     id="$(curl -fsS -H "Authorization: Bearer $jwt" "https://api.github.com/repos/$repo/installation" | jq -r .id)"
     token="$(curl -fsS -H "Authorization: Bearer $jwt" -X POST "https://api.github.com/app/installations/$id/access_tokens" \
       -d '{"repositories":["slopvac"],"permissions":{"contents":"write"}}' | jq -r .token)"
     GH_TOKEN="$token" gh api -X DELETE "repos/$repo/git/$ref"
     ```

  3. Run the check of step 2 again, after any deletion and immediately before the next step. Go on only when it prints `0`, because an environment that admits the pattern gives its key to any `release-verify/v*` branch.
  4. Add the branch policy `release-verify/v*` to the `release-app` environment.
  5. Add the same branch policy to the `release` environment.
- Add no required reviewers. Release-please and the pin check run unattended, and a reviewer would stop them.
- Leave admin bypass as the other environments have it.
- Add the `RELEASE_APP_PRIVATE_KEY` environment secret: the private key of the release App. `RELEASE_APP_CLIENT_ID` and `RELEASE_APP_SLUG` stay repository variables.

A reusable workflow cannot receive an environment secret from its caller, so `release-provenance.yml` declares the environment itself and no caller passes the key. A repository-level copy of `RELEASE_APP_PRIVATE_KEY` remains only until one release-please run succeeds with the environment. Then delete it with `gh secret delete RELEASE_APP_PRIVATE_KEY -R slopvac/slopvac`, and the environment is the key's only home. Never keep a repository-level copy: a job in an environment without the secret would read it.

## Protect candidate tags

Two rulesets cover `refs/tags/rc/v*`. The first is a creation-only ruleset named `tags: rc/v* created by admins or the release app`: active, with the `creation` rule, and the repository admin role and the release App as bypass actors, so only they can create a candidate tag. Immutability comes from the `tags: release tags immutable` ruleset, which has the update, deletion and non-fast-forward rules, no bypass, and also covers `v*` and `plugin-*`. Leave the update rule out of the creation ruleset: a bypass on update would let the App move a tag. Release-please creates the tag with the App token when the candidate release PR merges, and an admin can push one by hand as a fallback.

No workflow checks the `rc/v*` creation ruleset, its name or its bypass list. The shared `tags: release tags immutable` ruleset is different: it is pinned, so any edit to it, even one made for candidate tags, needs a re-pin (see [pin the tag rulesets](#pin-the-tag-rulesets)), or the next stable release fails its ruleset check. `scripts/release_ruleset.py` accepts release `vX.Y.Z` tags and plugin tags, and it does not accept `rc/v*` candidate tags. Stable publication checks for a tested candidate: `publish-pypi.yml` calls `release-provenance.yml` with `require-candidate: true`. It also requires the merge queue's build of the tagged commit and the pinned `v*` tag ruleset. The candidate check does not rely on the creation ruleset. It needs a passed `publish-pypi.yml` push run for the candidate tag at its current commit, so a moved tag has no passed run until its run passes. It also needs a passed `release-candidate-smoke.yml` run for the tag whose evidence job names the candidate's commit, so a smoke run of the tag at another commit does not count. The immutability ruleset keeps the tag that testers installed from fixed. The full gate that the maintainer runs during [promotion](candidates.md#promote-to-stable) is separate evidence, and no workflow checks it.

## Pin the tag rulesets

`scripts/release_ruleset.py check` trusts a tag ruleset only while its ID and `updated_at` match `scripts/release_ruleset_pins.json`. The pins cover two tag families: the `v*` release tags and the `plugin-*` plugin tags, each with its own ruleset (see [protect version tags](distribution.md#protect-version-tags) and [protect plugin tags](distribution.md#protect-plugin-tags)). After you create or edit a tag ruleset, review it, then run this as a repository admin and commit the result:

```sh
python3 scripts/release_ruleset.py update-pins --repo slopvac/slopvac --release-app <slug>
```

`<slug>` is the release App slug, the value of the `RELEASE_APP_SLUG` repository variable. `update-pins` looks up its numeric ID, which bypass lists use.

Without `--spec`, `update-pins` pins both families and refuses to write unless each has a covering ruleset with all three rules. The plugin family also needs the creation-only ruleset from [protect plugin tags](distribution.md#protect-plugin-tags) and `--release-app`. To pin one family, pass `--spec release` or `--spec plugin`. The file then holds only that family's rulesets, so pin both families together unless you mean to drop the other's pins.

`update-pins` is the only writer of the pin file. It reads the rulesets with your token and refuses to write unless it can see each ruleset's `bypass_actors`. They must be empty or admin-only, except on the plugin creation ruleset, which lists the release App. A token without admin rights therefore cannot update the pins. Review the pin file change like a change to the ruleset itself.

## Check the setup

Dispatch `publish-pypi.yml` with `dry-run` on, against a commit and a version that qualify, as [check without publishing](candidates.md#check-without-publishing) shows. The run fetches the merge queue's build and checks the wheel versions. It builds and tests nothing, and it does not test the PyPI trusted publisher, the signing key, the environments or the tag rulesets.

A real upload starts in one of two ways, and both wait for approval in the `pypi` environment:

- Candidate: release-please pushes an `rc/vX.Y.Z-rc.N` tag, and the push starts the workflow.
- Stable: the `release-after.yml` job of `release.yml` dispatches the workflow on `vX.Y.Z` with `dry-run` off, after the GitHub Release exists. A push of a `vX.Y.Z` tag starts nothing.

## Release signing key

Release artifacts are signed with minisign. The public key is committed at `keys/slopvac-release.pub`.

- Key id: `781110D6C6884D0E`
- Public key:

  ```text
  untrusted comment: minisign public key 781110D6C6884D0E
  RWQOTYjG1hAReJUv0SdwuogOrqvWC4JyAes6svSHCS4tZG2NMELV8bIL
  ```

- The secret key lives in the GitHub Actions secret `MINISIGN_SECRET_KEY`, stored on the `release`, `candidate-signing` and `revocations` environments. A repository-level copy remains only until the first candidate signs in `candidate-signing`. Then delete it with `gh secret delete MINISIGN_SECRET_KEY -R slopvac/slopvac`, and the environments are its only home. A backup is in the 1Password vault `proj-slopvac`, items `slopvac release minisign key 2026-12` (secret) and `slopvac release minisign public key 2026-12` (public).

  Replaced on 2026-12-05 because the old secret key (`D9914BDB4570AC6D`) was unreadable. No published release pinned the old key: releases before 3.0.0 ship no pinned key, and the `rc/v3.0.0-rc.1` and `rc/v3.0.0-rc.2` tags have no GitHub release or PyPI version. A binary built from either tag still embeds the old key, so it rejects the new revocation list and cannot self-update; reinstall it from `rc/v3.0.0-rc.3` or later.

  The old key signed the published revocation list, so a build with the new key rejects that list. Online `slopvac plugins sync` fails until a new list replaces it. A normal run of the `Revocation list` workflow does not replace a list that fails verification. So after this change merges, and before the first candidate with the new key publishes, run the workflow by hand on `main` with `first_publication` set to true, as [the signed revocation list](#the-signed-revocation-list) describes.

To verify a release file against the committed key:

```sh
minisign -Vm <file> -p keys/slopvac-release.pub
```

The release and candidate workflows sign with this key and check each signature against the committed public key, as [distribution](distribution.md#signatures) describes. The key has no password: create the secret from a key made with `minisign -G -W`. Both workflows stop before they upload when `keys/slopvac-release.pub` or the secret is missing.

### Where the binary uses the key

The release key signs release archives and the revocation list. It signs no plugin. The `slopvac-plugins` crate compiles `keys/slopvac-release.pub` in with `include_str!`, and `Revocations::with_compiled_root` in `revoke.rs` makes it the only root key that verifies the revocation list. That function returns an error if the compiled key does not parse, and then no revocation list verifies.

The `slopvac-update` crate includes the same file in `verify.rs`, plus the optional `NEXT_RELEASE_KEY_FILE` constant in `verify.rs`. `ReleaseVerifier` checks the `.minisig` of the archive that `slopvac self update` downloads against both keys. It accepts prehashed signatures only. It refuses a missing, tampered, legacy or foreign-key signature before it replaces the binary. It also requires the signed trusted comment to name the requested archive and version, so an older or foreign-target archive that the key signed does not install. `scripts/release_signing.py` writes that comment.

Tests inject other keys through the public fields of `KeyPolicy`, through `Revocations::new` and through `Runtime::verifier`, so no test needs the secret key.

### How the release key signs

Release CI signs release artifacts with `MINISIGN_SECRET_KEY` in minisign's default prehashed mode. The `Revocation list` workflow signs the revocation list the same way, as [the last section](#the-signed-revocation-list) describes. No one signs by hand and no one reads the secret key.

### Rotate the key

The trusted release keys are compiled in, so they change only with a slopvac release. `slopvac self update` trusts a list of up to two keys: the current key in `keys/slopvac-release.pub` and an optional next key in the `NEXT_RELEASE_KEY_FILE` constant in `crates/slopvac-update/src/verify.rs`. A signature from either key verifies, and the trusted comment must still match. The constant is `None` when no rotation is under way.

A binary trusts only the keys it was built with. If a rotation skipped the next-key step, a client could never verify a release signed with the new key, and it would need a manual reinstall. The next key therefore ships in a release before anything is signed with it.

A publisher-key rotation statement (signed by the old and new key) applies to pinned user keys, not to this key.

1. Generate the next minisign key pair with `minisign -G -W`. Keep the secret key out of the repository and the transcript. Store a backup in 1Password. Do not touch the `MINISIGN_SECRET_KEY` environment secrets yet.
2. Set `NEXT_RELEASE_KEY_FILE` to the text of the new public key, in a pull request that updates the key ids on this page and in [distribution](distribution.md#signatures).
3. Release. This rotation release is signed with the current key, still in the `MINISIGN_SECRET_KEY` secret of each of the three signing environments, and embeds both public keys. Clients that update to it now trust the next key.
4. Wait until enough clients have updated to the rotation release. Clients that skip it cannot verify a release signed with the next key.
5. Promote the next key in one pull request: move the key text from `NEXT_RELEASE_KEY_FILE` into `keys/slopvac-release.pub` and set the constant back to `None`. After it merges and before the release workflow runs, replace `MINISIGN_SECRET_KEY` with the new secret in each of the three signing environments. The release workflow checks each signature against `keys/slopvac-release.pub`, so the secret and that file must change together. The release is signed with the new key. Clients on the rotation release accept it through their next key, and it embeds only the new key.
6. Publish a new revocation list with the new key.

A release-key rotation changes trust for binaries and the revocation list, not plugins. The plugins key, described in [Plugins signing key](#plugins-signing-key), is separate and stays in place.

#### After a key compromise

If the signing key leaked, rotation does not repair existing installs. Anyone with the old secret can sign an update that a client with the old key accepts, so a client that updates through `self update` cannot recover. Users must reinstall from a source they verify themselves: a release checked against the key id published in this repository, or a package manager. Publish the new key id and the reinstall instruction, then publish a revocation list that names the old key id, signed while the old key is still a root. Binaries that embed the old key keep trusting it until the user reinstalls, which is residual risk R8 in the threat model.

## Plugins signing key

The plugins key is a separate minisign key. Its public half is committed at `keys/slopvac-plugins.pub`.

- Key id: `089DF22CF142CD2B`
- It signs first-party plugins and the first-party plugin index and nothing else.

The secret half is held in a protected release environment, and the release key and its secret never sign a plugin. Because the release key is the revocation root, a revocation list that names `089DF22CF142CD2B` stops every plugin the plugins key signed.

The `slopvac-plugins` crate compiles `keys/slopvac-plugins.pub` in with `include_str!`. `KeyPolicy::compiled()` in `sign.rs` makes it the only key for the first-party namespace `slopvac`, and the release key does not verify that namespace. It returns an error if the compiled key does not parse, so first-party verification refuses. The `sign-data` and `sign-code` jobs of `plugin-release.yml` sign first-party plugins, as [plugin releases](#plugin-releases) describes. A first-party plugin carries a signed statement and its `.minisig` as the two signature layers described in [the threat model](../contract/threat-model.md#53-rotation-and-revocation). The statement names the namespace `slopvac` and the key id `089DF22CF142CD2B`.

Replacing the compiled plugins key requires a slopvac release.

## Plugin releases

`plugin-release.yml` releases a first-party plugin from `plugins/<name>/` when release-please creates its `plugin-<name>-vX.Y.Z` tag. [The plugins contract](../contract/plugins.md#11-first-party-plugins) describes the jobs. Set up the following before the first release.

### The `plugins-signing` environment

The `sign-data` job signs data plugins in this environment, and the `index-sign` job signs the first-party plugin index in it, so a release asks for two approvals. They are the only jobs that read the plugins key outside `plugins-signing-code`. In Settings, Environments, `plugins-signing`:

- Add the maintainer as the required reviewer. Leave `prevent_self_review` and admin bypass off, as the approved departure in [engineering standards](../engineering.md#approved-departures) records.
- Under deployment branches and tags, allow only the `plugin-*` tag pattern.
- Add the `MINISIGN_PLUGINS_SECRET_KEY` environment secret: the secret key file of `089DF22CF142CD2B`, without a password.

### The `plugins-signing-code` environment

The `sign-code` job signs code plugins in this environment. In Settings, Environments, `plugins-signing-code`:

- Add the maintainer as the one required reviewer.
- Under deployment branches and tags, allow only the `plugin-*` tag pattern. The workflow starts on `plugin-*-v*` tags, and the plugin tag rulesets restrict who can create them.
- Leave admin bypass off.
- Add the `MINISIGN_PLUGINS_SECRET_KEY` environment secret: the secret key file of `089DF22CF142CD2B`, without a password.

Never add `MINISIGN_PLUGINS_SECRET_KEY` as a repository secret: a job in an environment without the secret would read the repository copy instead. GitHub creates a missing environment without protection rules the first time a job names it, so provision this one before the first code plugin tag.

### Before you approve a signing deployment

The workflow checks that the tagged commit is on `main`, but that check runs inside the tagged commit's own workflow file. A forged tag whose commit also edits the workflow skips it. So the reviewer checks this independently of the workflow log: open the tag's commit in the GitHub UI and confirm that it appears on `main`, or run `git merge-base --is-ancestor <sha> origin/main` locally after a fetch. Reject the deployment if the commit is not on `main`. The reviewer is the gate.

`prevent_self_review` and a second reviewer on `plugins-signing` and `plugins-signing-code` are environment settings too, so turning them on when a second maintainer joins needs no workflow change.

### Tag rulesets and the release App

The `ruleset` job fails closed until the `plugin-*` rulesets exist and are pinned. Create the immutability ruleset and the creation-only ruleset from [protect plugin tags](distribution.md#protect-plugin-tags), then pin them as [pin the tag rulesets](#pin-the-tag-rulesets) describes. The job reads them with the release App, which needs Administration: Read-only on the `slopvac/slopvac` installation, as for `release.yml`.

### The GHCR package of each plugin

The `push` job publishes to `ghcr.io/slopvac/plugins/<name>` with the workflow's `GITHUB_TOKEN`, because GHCR does not accept App installation tokens. The first push of a plugin creates its package as private, and the `smoke` job pulls without credentials, so it fails on that first release. Open the new package under the `slopvac` organisation's packages, set its visibility to public and check under "Manage Actions access" that `slopvac/slopvac` has write access. Then rerun the failed `smoke` job. The push itself does not need a rerun, because the version is already published.

### The first plugin index

The index jobs read the index under `ghcr.io/slopvac/plugin-index:latest` first, and stop when there is none. So the first release that reaches them fails in `index-build`, once. Publish the first index by hand on that release's tag:

```sh
gh workflow run plugin-release.yml --ref plugin-<name>-vX.Y.Z \
  -f tag=plugin-<name>-vX.Y.Z -f dry-run=false -f first_index_publication=true
```

Set `first_index_publication` for this one run only. On any later run, a missing index means a registry, token or visibility problem, and an index built from nothing would drop every other plugin. The first push creates the `plugin-index` package as private. Set it to public and give `slopvac/slopvac` write access, as for a plugin package.

When `index-push` stops because another run published the index first, or because its version tag names another index, rerun all jobs of the stopped run. Do not rerun only the failed job: `index-build` must read the registry again and pick a new version.

The `plugin-index` group holds one running and one pending `index-push`. When a third run reaches the group, GitHub cancels the pending job with the message "Canceling since a higher priority waiting request for 'plugin-index' exists". The run of that job has published its plugin, and the Actions list shows that run and its `index-push` as canceled. To add the plugin to the index, open that run once the group is free, choose "Re-run all jobs" and approve `plugins-signing` again. The push job exits 0 for a version that it already published. Do not re-run `index-push` alone, because its compare and swap refuses the old snapshot once another run has published the index.

`index-build` lists every tag of `ghcr.io/slopvac/plugin-index` to pick the index version. The listing stops at 10,000 tags or after 120 seconds. When the registry holds more tags, or the listing does not finish in time, the job stops before it publishes. An incomplete listing could miss a version tag.

GHCR can answer `DENIED` instead of `name unknown` for a `plugin-index` package that does not exist yet. The first publication then refuses, because only `name unknown` counts as an empty repository. To recover, push any artifact to `ghcr.io/slopvac/plugin-index` once by hand, under a tag that is not `latest` and not of the form `1.0.<n>`. That push creates the package. Then run the first publication again, or ask the release lead.

Prune old index versions before the package nears 10,000 tags. On GHCR, deleting a package version deletes every tag on it. Delete only versions whose `1.0.<n>` tag is below the one that `latest` names, because readers fetch only `latest`. Never delete `latest` or the version that carries it. Keep any `1.0.<n>` tag above it too: a stopped run pushed it, and a later index version must pass it.

## The signed revocation list

Every online `slopvac plugins sync` fetches a signed revocation list from `ghcr.io/slopvac/slopvac-revocations:latest`. The list names publisher keys and artifact digests that must not run. The list this workflow publishes is empty, because nothing is revoked yet. Its signature must verify with `keys/slopvac-release.pub`.

A list is valid for 30 days. The `Revocation list` workflow (`revocations.yml`) signs a new one every Monday and pushes it, so one is always in force. If the weekly runs stop and the list lapses, every online sync fails with exit 2 until someone pushes a new list (K6 in [the threat model](../contract/threat-model.md)). Offline runs keep using the cached list and print a notice.

The workflow has two jobs:

- `build-sign` runs in the `revocations` environment with `contents: read`. It is the only job that reads `MINISIGN_SECRET_KEY`. It runs `scripts/revocation_list.py build`, which writes the canonical list, signs it in prehashed mode and checks the result against the committed public key.
- `push` has `packages: write` and no secret. It checks the signature again, pushes the two files with a pinned `oras` and then pulls the result back to check it.

The `revocations` environment is separate from `release` on purpose. This scheduled job only ever needs `main`, so the environment deploys from `main` alone, with no admin bypass. The `release` environment allows `main`, `v*` tags and `release-verify/v*` branches, and `candidate-signing` allows `rc/v*` tags only. With a separate environment, a tag can never reach the key through this workflow. The job also has an `if` guard for `main`, as an extra layer, and so does `push`.

The workflow has no `pull_request` trigger. Before `push` replaces the list, it resolves the published manifest and pulls the list. It refuses to continue unless the new `issued` time is strictly later, so a retried older run cannot roll clients back. Only a clear "manifest not found" counts as nothing published, and a scheduled run treats even that as a failure. Any other error, such as an authentication or network error, a server error or a layer that cannot be fetched, also fails the run.

### First run

1. Run the `Revocation list` workflow by hand on `main` (`workflow_dispatch`) with `first_publication` set to true, and approve the `revocations` environment if it asks. Such a run is the only kind that may find nothing published, and the only one that may replace a published list that fails verification (see [Recovery and key rotation](#recovery-and-key-rotation)). It fails if the published list verifies. Leave the option off for every later manual run.
2. Open the new `slopvac-revocations` package under the `slopvac` organisation's packages. Packages in an organisation start private. Change its visibility to public, and link it to the `slopvac/slopvac` repository so the workflow keeps write access. While it is private, users cannot pull the list anonymously and every online sync fails.
3. Check the result without a login: `oras manifest fetch ghcr.io/slopvac/slopvac-revocations:latest` must show the artifact type `application/vnd.slopvac.revocations.v1` and two layers, the list and then its signature.

Rerun the workflow, without `first_publication`, whenever the list has lapsed. A rerun issues a newer list, which replaces the old one. The CLI rejects a list with an older `issued` time than the one it cached.

## The OCI client test package

The `OCI client live test` workflow (`oci-live.yml`) checks the OCI client against a real registry. It pushes scratch artifacts to `ghcr.io/slopvac/oci-client-ci`, pulls them back by tag and by digest, reads the referrers through the tag-schema fallback that GHCR needs, lists the tags and pulls once without credentials. The package holds test artifacts only. It serves no user, and nothing trusts it.

- Only this workflow pushes, from a nightly run on `main` and from a manual run. A push to `main`, a pull request, a fork or a tag never pushes. The workflow has no `push` or `pull_request` trigger and each job checks for `main`.
- Each run pushes under `ci-<run id>-<attempt>-<name>`, plus the `sha256-<hex>` tag that the referrers fallback reads. Nothing uses `latest`, so runs never share a tag.
- The `live` and `cleanup` jobs use the workflow's `GITHUB_TOKEN` with `packages: write`, because GHCR does not accept App installation tokens. The departure is recorded in [engineering standards](../engineering.md#approved-departures).
- Each scheduled run deletes every version older than 14 days, through the Packages REST API and `scripts/ci/oci_live_cleanup.py`. It skips any version tagged by its own run. Deleting a version from a workflow is a public preview at GitHub, and it needs the repository to hold the admin role on the package. A package that this workflow published gives the repository that role.
- The first push creates the package as private. Only an organisation owner can make it public, and the anonymous pull test needs that.

### First run of the live test

1. Run the `OCI client live test` workflow by hand on `main` (`workflow_dispatch`) with `first_publication` set to true. The run skips only the anonymous pull and says so in its log.
2. After the first run, open the new `oci-client-ci` package under the `slopvac` organisation's packages and set its visibility to public. Check under "Manage Actions access" that `slopvac/slopvac` has the admin role.
3. Run the workflow again without `first_publication`. Every scheduled run and every run on `main` fails when the anonymous pull fails.

### Recovery and key rotation

The candidate list is always signed with the current key, `keys/slopvac-release.pub`. The published list must verify before a run replaces it. It may verify with the current key or with a key kept in `keys/` as `slopvac-release-<KEYID>.pub` (the previous or next key of a rotation, see [Rotate the key](#rotate-the-key)). Delete that file to stop trusting the key. Clients verify only against the key compiled into the binary, so a list from another key cannot be used and the next run replaces it.

If the published list fails verification (a bad signature, an unlisted key, or a malformed or non-canonical list), a normal run stops and leaves it in place. To replace it, run the workflow by hand on `main` with `first_publication` set to true. That run logs a `::warning::` that names the reason, and then replaces the list. The same option refuses to replace a list that verifies.
