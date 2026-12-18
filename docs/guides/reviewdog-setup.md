# Set up reviewdog review comments

The slopvac Action can post findings as pull request review comments. A same-repository pull request needs one workflow. A fork pull request has a read-only token, so it needs two: one lints without write access, and one posts. This guide gives both. The input and report reference is [github-action.md](../ci/github-action.md).

## Choose a setup

| Pull requests from | Workflow | Result |
| --- | --- | --- |
| The same repository | One, with `pull-requests: write` | A review with suggestions. |
| Forks | Two, linked by `workflow_run` | The same review, posted from the default branch. |
| Anyone, without write access | One, `reporter: annotations` | Annotations on the changed lines. |

The exit code of `slopvac lint` is the gate in every setup. A reporter failure only warns.

## One workflow

```yaml
name: slopvac
on: pull_request
permissions:
  contents: read
  pull-requests: write # review comments
  security-events: write # code scanning upload
jobs:
  slopvac:
    runs-on: ubuntu-24.04
    steps:
      - uses: actions/checkout@v7
        with:
          fetch-depth: 0
      - uses: slopvac/slopvac@<full commit SHA of a release tag> # v3.x.y
        with:
          paths: README.md docs/
          changed-files-only: true
```

Pin the action to a full commit SHA. With `reporter: auto`, a pull request from the same repository that Dependabot or Renovate did not open gets a review with suggestions. Any other pull request gets annotations. If posting the review fails, the action warns and falls back to annotations.

## Two workflows for forks

The first workflow runs on `pull_request` with read-only permissions. It lints, turns the Action's own reporting off, and uploads the findings as an artifact. It checks out and runs the pull request, so it must hold no secret.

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
      - uses: actions/checkout@v7
      - uses: slopvac/slopvac@<full commit SHA of a release tag> # v3.x.y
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
        uses: actions/upload-artifact@v7
        with:
          name: slopvac-findings
          path: findings
```

The second workflow runs from the default branch with write access. It checks out only the default branch. Treat the artifact as input from an attacker: validate it, post it, and run nothing from it.

Copy [`scripts/fork_review.py`](../../scripts/fork_review.py) into your repository. It uses only the standard library. `python3 scripts/fork_review.py extract ARCHIVE OUT_DIR` reads `EXPECTED_PR` and `EXPECTED_SHA` from the environment and exits 1 with a `::error` line when the archive fails a check. The checks are:

- The archive holds exactly `findings.rdjsonl`, `pr-number` and `head-sha`, within size caps.
- `pr-number` and `head-sha` equal the values you pass in.
- Every report line is a reviewdog diagnostic with a relative path, and the report holds at most 2,000 of them.

```yaml
# .github/workflows/slopvac-comment.yml
name: slopvac-comment
on:
  workflow_run:
    workflows: [slopvac]
    types: [completed]
permissions: {}
jobs:
  comment:
    if: ${{ github.event.workflow_run.event == 'pull_request' }}
    runs-on: ubuntu-24.04
    timeout-minutes: 10
    permissions:
      actions: read # download the artifact
      contents: read # check out the default branch
      pull-requests: write # post the review
    steps:
      - uses: actions/checkout@v7 # the default branch, never the pull request
        with:
          persist-credentials: false
          sparse-checkout: scripts/fork_review.py
          sparse-checkout-cone-mode: false
      - name: Install reviewdog
        run: |
          # Download a pinned reviewdog release and check its published sha256.
          # reviewdog.yml in this repository shows the pattern.
          echo "install reviewdog to $RUNNER_TEMP/bin"
      - name: Validate the findings
        env:
          GH_TOKEN: ${{ github.token }}
          REPO: ${{ github.repository }}
          RUN_ID: ${{ github.event.workflow_run.id }}
          EXPECTED_SHA: ${{ github.event.workflow_run.head_sha }}
        run: |
          set -euo pipefail
          # The pull request comes from the API, never from the artifact.
          EXPECTED_PR="$(gh api "repos/$REPO/commits/$EXPECTED_SHA/pulls" \
            --jq '[.[] | select(.state == "open")] | if length == 1 then .[0].number else empty end')"
          [[ "$EXPECTED_PR" =~ ^[0-9]+$ ]] || { echo "No single open pull request."; exit 0; }
          echo "EXPECTED_PR=$EXPECTED_PR" >> "$GITHUB_ENV"
          export EXPECTED_PR
          id="$(gh api "repos/$REPO/actions/runs/$RUN_ID/artifacts" \
            --jq '[.artifacts[] | select(.name == "slopvac-findings" and (.expired | not))] | if length == 1 then .[0].id else empty end')"
          [[ "$id" =~ ^[0-9]+$ ]] || { echo "No findings artifact."; exit 0; }
          gh api "repos/$REPO/actions/artifacts/$id/zip" > "$RUNNER_TEMP/findings.zip"
          python3 scripts/fork_review.py extract "$RUNNER_TEMP/findings.zip" "$RUNNER_TEMP/findings"
      - name: Post the review
        env:
          REVIEWDOG_GITHUB_API_TOKEN: ${{ github.token }}
          CI_REPO_OWNER: ${{ github.repository_owner }}
          CI_REPO_NAME: ${{ github.event.repository.name }}
          CI_COMMIT: ${{ github.event.workflow_run.head_sha }}
        run: |
          set -euo pipefail
          report="$RUNNER_TEMP/findings/findings.rdjsonl"
          [[ -f "$report" ]] || { echo "Nothing to post."; exit 0; }
          git init -q "$RUNNER_TEMP/rd" && cd "$RUNNER_TEMP/rd"
          CI_PULL_REQUEST="$EXPECTED_PR" env -u GITHUB_ACTIONS "$RUNNER_TEMP/bin/reviewdog" \
            -f=rdjsonl -name=slopvac -reporter=github-pr-review \
            -filter-mode=added -fail-level=none < "$report"
```

This second workflow is a shortened adaptation of the `comment-v3` job in [`reviewdog.yml`](../../.github/workflows/reviewdog.yml), which this repository runs. It has not been run as written. The original adds a check that the pull request is ready for review, a re-check of the pull request right before posting, a size check on the artifact metadata before download, and a GitHub App token for the comments. Start from that file when your repository allows an App token.

Three details matter:

- The default-branch workflow runs the copy of `fork_review.py` on your default branch. A pull request cannot change it.
- Comments land only on lines that the pull request adds (`-filter-mode=added`).
- GitHub runs a `workflow_run` workflow from the default branch, so a change to it takes effect after merge.

## Troubleshooting

| Symptom | Cause |
| --- | --- |
| No comments, annotations instead | The token is read-only, as on a fork, or the pull request is from a bot. Use two workflows. |
| `changed-files-only` fails under `pull_request_target` | The checkout holds only the base branch. See "Pull requests from forks" in github-action.md. |
| The comment job finds no artifact | The lint job found no findings and wrote no report, or the artifact expired. |
| Lint passes but the job fails | `plugins sync` failed. Run `slopvac plugins sync` outside CI and commit `.slopvac/plugins.lock`. |
