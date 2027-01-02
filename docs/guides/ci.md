---
section: get-started
order: 40
---

# Lint in CI

Running slopvac in CI checks each pull request that the workflow runs on with the same settings. The GitHub Action installs slopvac, lints the files you choose and reports the findings on the pull request. The job result comes from the exit code of `slopvac lint` and the `fail-on-findings` input. A reporter that cannot post logs a warning and keeps the job result, but a report that cannot be written fails the job. Exit 1 fails the job unless you set `fail-on-findings: false`, and exit 2 fails it either way (see [Exit codes](#exit-codes)). A failing job blocks a merge only when you make it a required status check in your branch protection, which this example does not set up. The full reference for the Action is [github-action.md](../ci/github-action.md). For commit hooks, see [Git hooks](../hooks.md). For other CI tools, see [MegaLinter and Trunk](../ci/megalinter-trunk.md).

## A minimal workflow

The workflow below lints only the files that a pull request changes, and it reports the findings as annotations. It sets `changed-files-only` to true and does not set `paths`. In that mode the action still parses `paths`, and an unclosed quote fails the step, but the value selects no file.

That mode needs a pull request event, and it lints the changed `.md`, `.mdx`, `.markdown`, `.txt`, `.rst` and `.html` files. When none changed, the lint step passes with zero documents, but a failed install or plugin sync before it still fails the job. To lint other inputs, turn that mode off and name them in `paths`. The clone must hold the base commit, the head and their merge base, and `fetch-depth: 0` is the simple way to get them. A workflow that checks out the pull request head also needs the event's merge commit, which the action fetches from `origin`.

Pin the action to a full commit SHA, with the release tag as a trailing comment, so that a moved tag cannot change the code your CI runs. The workflow is a template: replace each placeholder with what the command in its header comment prints.

<!-- embed: file/workflow-lint -->

The file is a template. Copy it into `.github/workflows/`, replace the placeholders, and adjust the inputs to your project. [Report through reviewdog](reviewdog-setup.md), [github-action.md](../ci/github-action.md), [MegaLinter and Trunk](../ci/megalinter-trunk.md) and [pre-commit hooks](../hooks.md) cover the other integrations.

## Plugins need trust

The Action syncs the plugins of a committed `.slopvac/plugins.lock`, but a sync records no trust, and a fresh runner holds no trust record. Name each reviewed hash in `SLOPVAC_TRUST`, as [Plugin trust on a fresh runner](../ci/github-action.md#plugin-trust-on-a-fresh-runner) shows. A data plugin's hash does not depend on the machine. A code plugin's hash is not: it covers the install path, the `PATH` and the interpreter, and on a fresh runner no hash matches a code plugin that receives an environment value. That page says which runners can approve a code plugin.

## Inputs

The Action accepts the inputs in the following table, which comes from its `action.yml` file. Every input has a default, so you only set the ones you want to change.

<!-- embed: action-inputs -->

## Forks and permissions

A pull request from a fork gets a read-only token, so the Action cannot post review comments on it and falls back to annotations. If you want review comments on fork pull requests too, use two workflows, as [Report through reviewdog](reviewdog-setup.md) describes. The lint job runs on text, config and plugin files that the pull request author controls, so give it read-only permissions and no secrets. The one-workflow reviewdog template breaks that rule on purpose: it mints an App token in the lint job for pull requests from the same repository. Use it only when everyone who can push a branch is trusted. Otherwise use annotations, or the two workflows.

## What offline lint does not do

The Action runs its lint steps with `--offline`. Offline mode is a launch policy: Slopvac opens no network connection of its own, and it refuses to start a plugin that declares network use. It does not confine a trusted plugin that does start, so such a plugin can still reach the network. The threat model states this limit as "Trust is not containment" in [threat-model.md](../contract/threat-model.md). Review a plugin before you trust it.

## Python plugins need uv in a trusted directory

A plugin that runs on Python needs `uv` when `plugins add` or `plugins sync` builds its environment. An environment that a sync built earlier and that still passes its checks is reused without `uv`. To build, Slopvac takes `uv` only from an absolute `PATH` directory. Once links are resolved, both that directory and the file `uv` resolves to must lie outside the project. The directory, that file, and their ancestors must belong to root or the current user and must not be writable by others. A root-owned sticky ancestor such as `/tmp` is the one exception. Group write is refused, except for the `admin` group when the current process belongs to it, which covers a typical Homebrew `/usr/local/bin`. Once the interpreter directory passes its own check, a build with no such `uv` is refused with `plugins-pyenv-uv-not-found`. The full rule is the `runtime` entry in [the plugin contract](../contract/plugins.md). Slopvac does not relax that rule for CI.

On a GitHub-hosted runner, `astral-sh/setup-uv` can put `uv` below `/opt/hostedtoolcache`, which any user can write to, so the lookup skips it. A link to that file from another directory is skipped too, because the lookup checks the file the link resolves to. Install the `uv` executable itself outside the checkout, in a directory such as `$HOME/.local/bin` that only the runner user and root can write to along its whole path. Add that directory to `PATH` before the step that runs `plugins sync`.

## Exit codes

The job result follows the exit code of `slopvac lint`. Exit 0 means that every document passed, so the job succeeds. Exit 1 means that a gate failed, so the job fails, unless you set `fail-on-findings: false`. Exit 2 means that the run was incomplete, for example because a file could not be read. The job fails on exit 2 even with `fail-on-findings: false`, because an incomplete run proves nothing about the files it skipped.
