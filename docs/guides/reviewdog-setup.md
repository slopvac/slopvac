# Set up reviewdog review comments

The slopvac Action can post findings as pull request review comments. A same-repository pull request needs one workflow. A fork pull request has a read-only token, so it needs two: one lints without write access, and one posts. This guide gives both. The input and report reference is [github-action.md](../ci/github-action.md).

## Choose a setup

| Pull requests from | Workflow | Result |
| --- | --- | --- |
| The same repository | One, with an App token for the comments | A review with suggestions. |
| Forks | Two, linked by `workflow_run` | The same review, posted from the default branch. |
| Anyone, without write access | One, `reporter: annotations` | Annotations on the changed lines. |

The exit code of `slopvac lint` is the gate in every setup. A reporter failure only warns.

## One workflow

```yaml
name: slopvac
on: pull_request
permissions:
  contents: read # the workflow token stays read-only
jobs:
  slopvac:
    runs-on: ubuntu-24.04
    steps:
      - uses: actions/checkout@v7
        with:
          fetch-depth: 0
      - name: Mint the review comment token
        id: comment-token
        # Fork and Dependabot runs cannot read the App key, so skip them.
        if: ${{ github.event.pull_request.head.repo.full_name == github.repository && github.actor != 'dependabot[bot]' }}
        uses: actions/create-github-app-token@64ab729a6294000f5aa4a4bc0b73d1f32bc45510 # v3.3.0
        with:
          client-id: ${{ vars.REVIEW_APP_CLIENT_ID }}
          private-key: ${{ secrets.REVIEW_APP_PRIVATE_KEY }}
          repositories: ${{ github.event.repository.name }}
          permission-pull-requests: write
      - uses: slopvac/slopvac@<full commit SHA of the v3.0.0 tag> # v3.0.0
        with:
          version: "3.0.0" # the CLI version to install
          changed-files-only: true
          github-token: ${{ steps.comment-token.outputs.token || github.token }}
          sarif: false # the SARIF upload needs security-events: write
```

These examples need the stable 3.0 release: an empty `version` installs a 2.x package, so set the `version:` input to the CLI version to use, as both snippets do. The gate lints the files that the pull request changed, because `changed-files-only: true` overrides `paths`. The token step runs only for pull requests from the same repository that Dependabot did not open. Any other pull request falls back to the read-only `github.token` and gets annotations. The Action's `github-token` defaults to `github.token`, so pass the App token when it exists; a workflow token with `pull-requests: write` would break the [engineering.md](../engineering.md) rule that `GITHUB_TOKEN` only reads. Create the App as described under "Two workflows for forks". Pin the action to a full commit SHA. With `reporter: auto`, a pull request from the same repository that Dependabot or Renovate did not open gets a review with suggestions. Any other pull request gets annotations. If posting the review fails, the action warns and falls back to annotations.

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
      - uses: slopvac/slopvac@<full commit SHA of the v3.0.0 tag> # v3.0.0
        with:
          version: "3.0.0" # the CLI version to install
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
env:
  # A pinned release and the sha256 from its checksums.txt, copied here so a
  # replaced release asset cannot vouch for itself.
  REVIEWDOG_VERSION: "0.21.3"
  REVIEWDOG_SHA256: "7029c2faf54e1237454cae8f1adf876c965b3d13d054f1a392206459091af4a1"
jobs:
  comment:
    if: ${{ github.event.workflow_run.event == 'pull_request' }}
    runs-on: ubuntu-24.04
    timeout-minutes: 10
    permissions:
      actions: read # download the artifact
      contents: read # check out the default branch
      pull-requests: read # find the pull request; the App token writes
    steps:
      - uses: actions/checkout@v7 # the default branch, never the pull request
        with:
          persist-credentials: false
          sparse-checkout: scripts/fork_review.py
          sparse-checkout-cone-mode: false
      - name: Install reviewdog
        run: |
          set -euo pipefail
          name="reviewdog_${REVIEWDOG_VERSION}_Linux_x86_64.tar.gz"
          mkdir -p "$RUNNER_TEMP/bin"
          curl -sSfL --retry 3 --retry-all-errors --max-time 120 -o "$RUNNER_TEMP/$name" \
            "https://github.com/reviewdog/reviewdog/releases/download/v${REVIEWDOG_VERSION}/${name}"
          echo "${REVIEWDOG_SHA256}  $RUNNER_TEMP/$name" | sha256sum --check --strict -
          tar -xzf "$RUNNER_TEMP/$name" -C "$RUNNER_TEMP/bin" reviewdog
      - name: Validate the findings
        id: findings
        env:
          GH_TOKEN: ${{ github.token }}
          REPO: ${{ github.repository }}
          RUN_ID: ${{ github.event.workflow_run.id }}
          HEAD_SHA: ${{ github.event.workflow_run.head_sha }}
          HEAD_REPO: ${{ github.event.workflow_run.head_repository.full_name }}
          HEAD_OWNER: ${{ github.event.workflow_run.head_repository.owner.login }}
          HEAD_BRANCH: ${{ github.event.workflow_run.head_branch }}
        run: |
          set -euo pipefail
          # The pull request comes from the event and the API, never from the artifact.
          # It must be open, from the run's head branch, and match the run's head
          # commit and head repository. Capture first so an API failure stops the job.
          matches="$(gh api -X GET "repos/$REPO/pulls" --paginate \
            -f state=open -f head="$HEAD_OWNER:$HEAD_BRANCH" -f per_page=100 \
            --jq '.[] | select(.head.sha == env.HEAD_SHA and .head.repo.full_name == env.HEAD_REPO) | .number')"
          [[ "$matches" =~ ^[1-9][0-9]{0,8}$ ]] || { echo "No single matching open pull request."; exit 0; }
          export EXPECTED_PR="$matches" EXPECTED_SHA="$HEAD_SHA"
          # Judge by metadata first so nothing oversized is downloaded.
          meta="$(gh api "repos/$REPO/actions/runs/$RUN_ID/artifacts?per_page=100" \
            --jq '[.artifacts[] | select(.name == "slopvac-findings" and (.expired | not))] | if length == 1 then [.[0].id, .[0].size_in_bytes] | @tsv else empty end')"
          [[ -n "$meta" ]] || { echo "No single findings artifact."; exit 0; }
          IFS=$'\t' read -r id size <<< "$meta"
          [[ "$id" =~ ^[0-9]+$ && "$size" =~ ^[0-9]+$ ]] || { echo "::error::malformed artifact metadata"; exit 1; }
          if (( size < 1 || size > 1000000 )); then
            echo "::error::artifact size $size is outside 1..1000000"
            exit 1
          fi
          timeout 120 gh api "repos/$REPO/actions/artifacts/$id/zip" > "$RUNNER_TEMP/findings.zip"
          python3 scripts/fork_review.py extract "$RUNNER_TEMP/findings.zip" "$RUNNER_TEMP/findings"
          echo "pr=$EXPECTED_PR" >> "$GITHUB_OUTPUT"
      # Minted after the artifact is handled, so no step that reads untrusted content
      # runs with it in scope. The App needs only pull requests: write.
      - name: Mint the review comment token
        id: comment-token
        if: ${{ steps.findings.outputs.pr != '' }}
        uses: actions/create-github-app-token@64ab729a6294000f5aa4a4bc0b73d1f32bc45510 # v3.3.0
        with:
          client-id: ${{ vars.REVIEW_APP_CLIENT_ID }}
          private-key: ${{ secrets.REVIEW_APP_PRIVATE_KEY }}
          repositories: ${{ github.event.repository.name }}
          permission-pull-requests: write
      - name: Post the review
        if: ${{ steps.findings.outputs.pr != '' }}
        env:
          GH_TOKEN: ${{ steps.comment-token.outputs.token }}
          REPO: ${{ github.repository }}
          REVIEWDOG_GITHUB_API_TOKEN: ${{ steps.comment-token.outputs.token }}
          CI_REPO_OWNER: ${{ github.repository_owner }}
          CI_REPO_NAME: ${{ github.event.repository.name }}
          CI_COMMIT: ${{ github.event.workflow_run.head_sha }}
          HEAD_REPO: ${{ github.event.workflow_run.head_repository.full_name }}
          CI_PULL_REQUEST: ${{ steps.findings.outputs.pr }}
        run: |
          set -uo pipefail
          report="$RUNNER_TEMP/findings/findings.rdjsonl"
          [[ -f "$report" ]] || { echo "Nothing to post."; exit 0; }
          git init -q "$RUNNER_TEMP/rd" && cd "$RUNNER_TEMP/rd"
          # Re-check right before posting: still open, not a draft, same head commit
          # and head repository. A failure here or in reviewdog only warns.
          state="$(gh api "repos/$REPO/pulls/$CI_PULL_REQUEST" \
            --jq '[.state, .draft, .head.sha, .head.repo.full_name] | @tsv')" \
            || { echo "::warning::could not re-check the pull request"; exit 0; }
          [[ "$state" == "open"$'\tfalse\t'"$CI_COMMIT"$'\t'"$HEAD_REPO" ]] \
            || { echo "PR $CI_PULL_REQUEST changed since the check; skipping."; exit 0; }
          env -u GITHUB_ACTIONS "$RUNNER_TEMP/bin/reviewdog" -f=rdjsonl -name=slopvac \
            -reporter=github-pr-review -filter-mode=added -fail-level=none < "$report" \
            || echo "::warning::reviewdog could not post the review"
```

This second workflow is an adaptation of the `comment-v3` job in [`reviewdog.yml`](../../.github/workflows/reviewdog.yml), which this repository runs. It has not been run as written. The original also checks that the pull request is ready for review before it downloads anything. Start from that file when you want that check.

The write token is a GitHub App installation token with only `pull-requests: write`, minted in its own step after the artifact is handled (see [engineering.md](../engineering.md)). Create an App with that permission, install it on the repository, and store its client id as the variable `REVIEW_APP_CLIENT_ID` and its private key as the secret `REVIEW_APP_PRIVATE_KEY`. Do not use `github.token` for the comments. Without the App the comment job does not post, and the lint job still gates.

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
