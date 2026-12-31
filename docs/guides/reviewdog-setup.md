---
section: guides
order: 50
label: Report through reviewdog
---

# Set up reviewdog review comments

The slopvac action can post its findings as review comments on a pull request, with suggested changes for the author to apply. The setup depends on where pull requests come from. A pull request from the same repository needs one workflow. A pull request from a fork gets a read-only token, so it needs two workflows: one lints without write access, and one posts the comments. This guide gives both setups. The reference for the inputs and the reports is [github-action.md](../ci/github-action.md).

## Choose a setup

Pick the row that matches where your pull requests come from:

| Pull requests from | Workflow | Result |
| --- | --- | --- |
| The same repository | One, with an App token for the comments | A review with suggestions. |
| Forks | Two, linked by `workflow_run` | The same review, posted from the default branch. |
| Anyone, without write access | One, `reporter: annotations` | Annotations on the changed lines. |

In every setup, posting the findings does not decide the job result. The job fails on exit 1 of `slopvac lint` unless you set `fail-on-findings: false`, and it fails on exit 2 either way. A failure to post only adds a warning, so a review that cannot be posted does not turn a failing job into a passing one. A report that cannot be written fails the job. So does a `reporter` value that the action does not know, except on a run with no file to lint, which passes without checking the value.

## One workflow

When all pull requests come from the same repository, one workflow lints and posts the review:
<!-- embed: file/workflow-reviewdog -->

Both workflows on this page are templates: replace the SHA placeholder with the commit SHA of the `v3.0.0` tag, which `gh api repos/slopvac/slopvac/commits/v3.0.0 --jq .sha` prints. [github-action.md](../ci/github-action.md) gives the `git ls-remote` form. They set the `version` input to the CLI version to install. An empty `version` installs the latest stable release, and the action refuses one older than 3.0.

The gate lints only the changed prose files (`.md`, `.mdx`, `.markdown`, `.txt`, `.rst` and `.html`), because `changed-files-only: true` overrides `paths`. When none changed, the job passes with zero documents. Pin the action to a full commit SHA, so that a moved tag cannot change the code your workflow runs.

The token step runs only for a pull request from the same repository that Dependabot or Renovate did not open, which is when the action posts a review. For every other pull request, the workflow passes the read-only `github.token` instead. The action's `github-token` input defaults to `github.token`, so pass the App token when it exists. Do not give the workflow token `pull-requests: write` instead: that would break the [engineering.md](../engineering.md) rule that `GITHUB_TOKEN` only reads. Create the App as described under "Two workflows for forks".

The action picks the reporter from the pull request, and the token it receives does not change that choice. With `reporter: auto`, a pull request from the same repository that Dependabot or Renovate did not open gets a review with suggestions. Any other pull request gets annotations. If posting the review fails, for example because the token is read-only, the action warns and falls back to annotations.

## Two workflows for forks

A fork pull request needs two workflows, because the code that lints it must not hold a token that can write. The first workflow runs on `pull_request` with read-only permissions. It lints, turns off the action's own reporting, and uploads the findings as an artifact. It checks out and runs the code of the pull request, so it must hold no secret.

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

The second workflow runs from the default branch with write access. It checks out only the default branch, never the pull request. Treat the artifact as input from an attacker: validate it, post it, and run nothing from it.

The validation lives in a script. Copy [`scripts/fork_review.py`](../../scripts/fork_review.py) into your repository; it uses only the Python standard library. `python3 scripts/fork_review.py extract ARCHIVE OUT_DIR` reads `EXPECTED_PR` and `EXPECTED_SHA` from the environment. When the archive fails a check, it prints a `::error` line and exits 1, which stops the job before anything is posted. The checks are:

- The archive holds exactly `findings.rdjsonl`, `pr-number` and `head-sha`, within size caps.
- `pr-number` and `head-sha` equal the values you pass in.
- Every report line is a reviewdog diagnostic with a relative path, and the report holds at most 2,000 of them.

The second workflow, [`examples/github-workflow-fork-comment.yml`](../../examples/github-workflow-fork-comment.yml), downloads the artifact, runs the script on it and posts the review:

<!-- embed: file/workflow-fork-comment -->

This second workflow is an adaptation of the `comment-v3` job of the `reviewdog.yml` that this repository used to run. It has not been run as written, so test it on a pull request before you rely on it. The original job also checked that the pull request was ready for review before it downloaded anything.

The write token is a GitHub App installation token with only `pull-requests: write`. The workflow mints it in its own step after the artifact is handled (see [engineering.md](../engineering.md)), so the steps that unpack and validate the archive run without it. The posting step holds it and reads the validated report, which is still data that the pull request author wrote. The pinned reviewdog binary consumes that report.

To set it up, create an App with that permission and install it on the repository. Store its client id as the variable `REVIEW_APP_CLIENT_ID` and its private key as the secret `REVIEW_APP_PRIVATE_KEY`. Do not use `github.token` for the comments. Without the App, the comment job does not post, and the lint job still gates the pull request.

Three more properties of the second workflow matter:

- The default-branch workflow runs the copy of `fork_review.py` on your default branch. A pull request cannot change it.
- Comments land only on lines that the pull request adds (`-filter-mode=added`).
- GitHub runs a `workflow_run` workflow from the default branch, so a change to it takes effect only after it merges.

## Troubleshooting

When the comments do not appear as expected, find the symptom in the table:

| Symptom | Cause |
| --- | --- |
| No comments, annotations instead | The token is read-only, as on a fork, or the pull request is from a bot. Use two workflows. |
| `changed-files-only` fails under `pull_request_target` | The checkout holds only the base branch. See "Pull requests from forks" in github-action.md. |
| The comment job finds no artifact | The lint job wrote no report: no prose file changed, or the lint step never ran. The artifact can also have expired. |
| The comment job runs and posts nothing | The report is empty, because the lint found nothing on the files it checked. |
| The job fails and there is no lint output | `plugins sync` failed, so lint never ran. Run `slopvac plugins sync` outside CI and commit `.slopvac/plugins.lock`. |
