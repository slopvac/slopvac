# GitHub Action

The action installs slopvac, lints the files you choose, and reports the findings. The exit code of `slopvac lint` is the gate: the job passes or fails on it, whatever the reporters do. The action lives at the repository root, so the examples below need no path inside the repository.

Pin the action to a full commit SHA, with the release tag as a trailing comment. The repository publishes only immutable full-version tags, without a moving major tag. The snippets on this page are templates: replace each placeholder before you run them. `<release tag>` is what `gh release view -R slopvac/slopvac --json tagName -q .tagName` prints, and `<commit SHA of the release tag>` is what `gh api repos/slopvac/slopvac/commits/<release tag> -q .sha` prints. Dependabot and Renovate update a SHA pin and its tag comment together.

```yaml
name: slopvac
on: pull_request
permissions:
  contents: read
jobs:
  slopvac:
    runs-on: ubuntu-24.04
    steps:
      - uses: actions/checkout@<checkout tag> # gh release view -R actions/checkout --json tagName -q .tagName
        with:
          fetch-depth: 0
      - uses: slopvac/slopvac@<commit SHA of the release tag> # <release tag>
        with:
          changed-files-only: true
          reporter: annotations
          sarif: false
```

The permissions of this workflow are read-only. Some delivery modes need a write permission, so add the one for the mode you use:

| Delivery | Inputs | Token permission |
| --- | --- | --- |
| Annotations (above) | `reporter: annotations`, `sarif: false` | none beyond `contents: read` |
| Review with suggestions | `reporter: review` or `auto` | `pull-requests: write` |
| Check run on a push | `reporter: auto` on `push` | `checks: write` |
| Code scanning | `sarif: true`, the default | `security-events: write` |

For review comments, pass a token that holds that permission as `github-token`, as [Report through reviewdog](../guides/reviewdog-setup.md) shows, so the workflow token stays read-only.

`changed-files-only: true` takes its file list from the pull request, so it needs a `pull_request` or `pull_request_target` event. It lints the changed files with these suffixes: `.md`, `.mdx`, `.markdown`, `.txt`, `.rst` and `.html`. When none changed, the job passes with zero documents. To lint other inputs, such as `.docx` files or source comments, name them in `paths` instead. The clone must hold the base commit, the head and their merge base. `fetch-depth: 0` is the simple way to get them.

Protect `.github/workflows/` with code owners, so a code owner reviews every change to `SLOPVAC_TRUST`. Slopvac cannot enforce that review.

## Plugin trust on a fresh runner

A sync installs plugins and records no trust, and a fresh runner holds no trust record. A project with plugins therefore names each hash it approves in `SLOPVAC_TRUST`, on the job or on the action step:

```yaml
      - uses: slopvac/slopvac@<commit SHA of the release tag> # <release tag>
        env:
          SLOPVAC_TRUST: >-
            sha256:<hash of the first plugin>
            sha256:<hash of the second plugin>
```

The value is a list of `sha256:` hashes separated by commas or white space. One malformed entry voids the whole list. Write the values into the workflow by hand, after you review the plugins, and never compute them from files of the pull request. Take each hash from `slopvac plugins status`:

- For a data plugin in a project directory, use the value on the `SLOPVAC_TRUST hash:` line. It covers the id and the path text, not the files, so it also approves whatever a pull request puts in that directory.
- For an installed data plugin, the hash covers the installed content.
- For a code plugin, the hash also covers where it is installed and what it receives, so read it on the same kind of runner.

## Pull requests from forks

For pull requests from forks or other untrusted authors, use the
`pull_request` event with read-only `permissions` and no secrets.

With `pull_request_target`, the default checkout holds only the base branch, so
`changed-files-only: true` stops with an error. For a same-repository pull
request, checking out `github.event.pull_request.head.sha` with
`fetch-depth: 0` fixes that. `actions/checkout` refuses a fork head under this
event by default. With the head checked out, the action reads the pull request's
own config and plugin lockfile while the job holds its secrets and token. Do
that only for trusted contributors, with read-only `permissions` and no secrets
in the job. Setting `changed-files-only: false` on a base-only checkout lints
the base, not the pull request. The action lints only what the checkout step
fetched.

On a partial clone (`filter` set on `actions/checkout`), `changed-files-only`
needs Git 2.45 or later; otherwise use a full clone. On Git older than 2.45, any
partial-clone or promisor setting refuses it, including a promisor set to
`false`.

## Reports

| Report | Where it goes |
| --- | --- |
| reviewdog diagnostics (`rdjsonl`) | A pull request review with suggestions, annotations, or a check run, as the `reporter` input selects. |
| SARIF | Code scanning, with the category set by `sarif-category` (default `slopvac`). Set `sarif: false` to skip it. |
| Code Climate | The `slopvac-codeclimate` workflow artifact. Set `codeclimate: false` to skip it. |

The `reporter` input takes `auto`, `review`, `annotations` or `none`. With `auto`, the action tries a review with suggestions on a pull request from the same repository that Dependabot or Renovate did not open. The action cannot see the token's permissions. If reviewdog fails to post the review, for example on a read-only token, the action logs a warning and posts annotations instead. In every other pull request it uses annotations, which need no write permission. On pushes it uses a check run. A failed reviewdog install or post logs a warning, and so does a failed SARIF or artifact upload, so the slopvac exit code stays the gate. Writing the reports is different: the lint step runs `slopvac lint` once per format, and it fails when any of those runs ends abnormally. A `reporter` value outside the four fails the report step. A run with no file to lint skips that step, so it passes without checking the value.

A separate `Sync plugins` step runs before the lint. When the working directory has a `.slopvac/plugins.lock` lockfile, the step runs `slopvac plugins sync`, which installs what the lockfile pins and checks each digest. Without a lockfile, the step prints a notice and passes. The notice does not show that the project needs no plugins. A project that depends on plugins must commit `.slopvac/plugins.lock`, so the step syncs them before the lint, which runs with `--offline`.

The sync is incomplete, and fails the action, on any nonzero exit or a crash from a signal. The binary exits 2 in these cases:

- It cannot read or accept the lockfile.
- A download fails.
- A digest does not match.
- The config and the lockfile list different plugin ids (`lock-mismatch`). A configured plugin has no lock entry, or a lock entry is no longer needed.

To fix a `lock-mismatch`, run `slopvac plugins sync` outside CI. It updates `.slopvac/plugins.lock`. Commit the updated file.

The `config` input applies to the lint only. It does not move the sync, which works on the project of the working directory: the nearest `slopvac.toml`, or else the working directory. A nested project with its own lock needs its own sync before the action runs:

```yaml
      # <setup-uv tag>: gh release view -R astral-sh/setup-uv --json tagName -q .tagName
      # <setup-uv SHA>: gh api repos/astral-sh/setup-uv/commits/<setup-uv tag> -q .sha
      - uses: astral-sh/setup-uv@<setup-uv SHA> # <setup-uv tag>
      - run: uvx slopvac plugins sync
        working-directory: docs
```

The step prints the binary's error line, then `plugins sync failed (status <n>)`. The lint step does not run after a failed sync, and `fail-on-findings: false` does not soften it.

The lint steps always run with `--offline`. The flag is a launch policy: slopvac itself makes no network request, and the commands that need one refuse with `offline-network-needed`. It is not a sandbox. A trusted plugin has the user's rights and can still open a connection, and the host cannot detect that in 3.0 (see the [plugin protocol](../contract/plugin-protocol.md) and the assumptions of the [threat model](../../THREAT_MODEL.md)). Installing slopvac and syncing plugins use the network too.

Set `fail-on-findings: false` to report without failing the job. That softens only exit 1. An incomplete check (exit 2), any other exit status and a crash from a signal always fail the job.

<a id="pull-requests-from-forks-1"></a>

## Review comments on fork pull requests

On a fork pull request the token is read-only, so the action falls back to annotations. To get review comments on forks, split the job in two. The first workflow lints with no write access and uploads the findings. The second runs from the default branch with write access, and never checks out the pull request.

```yaml
# .github/workflows/slopvac.yml
name: slopvac
on: pull_request
permissions:
  contents: read
jobs:
  lint:
    runs-on: ubuntu-24.04
    steps:
      - uses: actions/checkout@<checkout tag> # gh release view -R actions/checkout --json tagName -q .tagName
      - uses: slopvac/slopvac@<commit SHA of the release tag> # <release tag>
        with:
          reporter: none
          sarif: false
          rdjsonl-file: findings/findings.rdjsonl
      # A finding fails the action, so the steps below need !cancelled().
      - if: ${{ !cancelled() }}
        env:
          PR_NUMBER: ${{ github.event.pull_request.number }}
          HEAD_SHA: ${{ github.event.pull_request.head.sha }}
        run: |
          mkdir -p findings
          printf '%s\n' "$PR_NUMBER" > findings/pr-number
          printf '%s\n' "$HEAD_SHA" > findings/head-sha
      - if: ${{ !cancelled() && hashFiles('findings/findings.rdjsonl') != '' }}
        uses: actions/upload-artifact@<upload-artifact tag> # gh release view -R actions/upload-artifact --json tagName -q .tagName
        with:
          name: slopvac-findings
          path: findings
```

The second workflow runs on `workflow_run` of the first. Treat the artifact as untrusted input. Download the second workflow, [`examples/github-workflow-fork-comment.yml`](../../examples/github-workflow-fork-comment.yml). It listens for the workflow named `slopvac`, so keep the `name` of the first one. [Report through reviewdog](../guides/reviewdog-setup.md#two-workflows-for-forks) explains both.

The second workflow itself must do two things:

- Find the pull request from the `workflow_run` event and the API, never from the artifact. Require one open pull request whose head repository and commit are the ones the event names, and pass its number and that commit to the script as `EXPECTED_PR` and `EXPECTED_SHA`.
- Check out nothing from the pull request, and run nothing from the artifact. Pipe only the validated report to `reviewdog -f=rdjsonl -reporter=github-pr-review`.

`scripts/fork_review.py` then checks the archive against those two values:

- Require the artifact's `pr-number` and `head-sha` to equal them. A mismatch rejects the artifact.
- Accept exactly three files: `findings.rdjsonl`, `pr-number` and `head-sha`. Reject any other name, a path with `..` or a separator, a symlink and a duplicate. Reject a size over the caps: 1 MB for the archive, 2 MB for the report and 64 bytes for each other file. Allow only stored and deflate compression, and read each file in chunks under its own byte cap instead of trusting header sizes.
- Parse every line of the report as a reviewdog Diagnostic. Reject unknown fields, an absolute or `..` file path, and more than 2,000 diagnostics.

The action itself refuses `rdjsonl-file`, `sarif-file` and the Code Climate path when they resolve outside `$GITHUB_WORKSPACE` or go through a symlink.

## Inputs and outputs

See `action.yml` at the repository root for every input and output. The action has no 2.x compatibility mode. It gets the binary in one of two ways.

With the `binary` input, the action runs the CLI at that path as it is, without an install step or a version check. You must supply a 3.0 or later CLI at that path and verify it yourself.

With an empty `binary`, the action installs from PyPI and then refuses a version older than 3.0. The `version` input decides how much it verifies:

- An explicit `version` is installed with `uv tool install slopvac==<version>`, with no hash check and no restriction to wheels. It fixes the version number, not the bytes.
- An empty value resolves the latest stable release on PyPI when the step runs, pins that exact version and installs it with `--require-hashes`, `--only-binary :all:` and `--no-deps`. So uv installs only a wheel whose sha256 matches and never builds a source distribution.
- The lookup address is `https://pypi.org/pypi/slopvac/json`, and no environment variable changes it. If the lookup fails, the step fails before the install. When the latest stable release is older than 3.0, the step stops with an error that says so before it installs anything.
- The hashes come from PyPI's metadata. They tie the installed bytes to what PyPI published, not to a signed release.

`scripts/action_v3.py` holds the action's messages as literals in the script, outside the Rust message registry that covers the binary.
