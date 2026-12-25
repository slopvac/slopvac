# slopvac

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/slopvac-dark-1200-q85.webp">
    <source media="(prefers-color-scheme: light)" srcset="assets/slopvac-light-1200-q85.webp">
    <img alt="Slopvac robot vacuum cleaning prose" src="assets/slopvac-light-1200-q85.webp" width="480">
  </picture>
</p>

[![CI](https://github.com/slopvac/slopvac/actions/workflows/test.yml/badge.svg?branch=main&event=push)](https://github.com/slopvac/slopvac/actions/workflows/test.yml)
[![Security](https://github.com/slopvac/slopvac/actions/workflows/nightly.yml/badge.svg?branch=main&event=schedule)](https://github.com/slopvac/slopvac/actions/workflows/nightly.yml)
[![PyPI version](https://img.shields.io/pypi/v/slopvac)](https://pypi.org/project/slopvac/)

[Install](#install) · [Quick start](#quick-start) · [What it checks](#what-it-checks) ·
[Agent setup](#agent-setup) · [CI](#ci-integration) · [Plugins](#plugins) ·
[Upgrade from 2.x](#upgrade-from-2x) · [Reference](https://slopvac.github.io/slopvac/)

`slopvac` lints prose and source comments. Its rules cover AI writing patterns and general prose
quality, including documentation discipline and technical-writing constraints. Use it on
AI-generated documentation, PR descriptions, Markdown, and comments in supported source files.

Coding agents use the CLI to inspect findings and apply fixes. The same checks run in pre-commit,
CI, and editors.

slopvac is one native binary. The core needs no Vale. Markdown, MDX, and HTML need no Python. RST
may need a Python runtime for its bundled docutils adapter. A plugin can need its own runtime.

## Install

slopvac 3.0 is still a release candidate, so every example here pins the newest published
candidate, `3.0.0rc9`. The pin moves with each new candidate. Once 3.0.0 ships, drop
the pin and install the plain package name.

The pin matters because, until 3.0.0 ships, the stable release on PyPI is still 2.x. A plain
`uv tool install slopvac` without a version therefore installs 2.18.1, not the 3.0 tool that the
documentation describes.

Pick a channel from the table. uv is the default, and until 3.0.0 ships it is the only channel in the table that
installs 3.0.

| Channel | Command |
| --- | --- |
| uv (default) | `uv tool install 'slopvac==3.0.0rc9'` installs the tool. To run it once without installing, use `uvx --from 'slopvac==3.0.0rc9' slopvac` |
| Homebrew | Not available yet. The `slopvac/tap` repository gets its formula at the 3.0.0 release, and from then on `brew install slopvac/tap/slopvac` works |
| Release archive or installer | Available from 3.0.0, as downloads on the slopvac [GitHub releases](https://github.com/slopvac/slopvac/releases) page. The rc9 release assets are source snapshots only, so use the pinned wheel until then |

Release archives carry minisign signatures and GitHub attestations, so you can check that a
download came from the slopvac release pipeline before you run it.

Release builds cover macOS (arm64) and Linux (arm64 and x86_64). Windows is supported through
WSL: inside a WSL distribution, install the Linux build through one of these channels.

- The shell installer works from 3.0.0. Until then, use the pinned wheel.
- Homebrew on Linux works from the 3.0.0 release.
- `uvx --from 'slopvac==3.0.0rc9' slopvac` works with the pinned candidate.

Native Windows, outside WSL, is a 3.x feature and is not supported yet.

To update later, run `slopvac self update`. It updates an install that the slopvac installer
made. For an install from a known channel, such as pip, uv, Homebrew or mise, it does not update anything itself. It prints
the upgrade command of that channel instead, so you run the update with the tool that owns the
install. For an unmanaged or unknown install, it exits with status 2 and points you to the
releases page, where you can download the new version yourself.

## Quick start

Run the commands below with `slopvac` on your `PATH`, from `uv tool install 'slopvac==3.0.0rc9'`. For
a one-off run, replace `slopvac` with `uvx --from 'slopvac==3.0.0rc9' slopvac`.

```sh
slopvac init
slopvac lint README.md
```

`init` creates `slopvac.toml` when absent and keeps an existing file unless you pass `--force`. It also writes the steering block and skill for the `agents` harness; pass `--skip-agents` to write the config only. A
passing run exits 0. Findings above a threshold exit 1. An incomplete check exits 2. Treat exit 2 as
a failed check, never as a pass.

```sh
slopvac lint README.md --format json --out slopvac-report.json
slopvac lint README.md --fix
```

`--fix` applies safe substitutions only and reports the other findings. Review the diff before you
keep the edits.

`lint --format` takes `text`, `pretty`, `full`, `json`, `github`, `sarif`, `rdjsonl`,
`codeclimate`, `junit`, `checkstyle`, `markdown`, or `html`. The [CLI reference](docs/reference/cli.md)
describes each one.

The language server reports the same findings to editors. SARIF and rdjsonl output link each rule
of the built-in `core` plugin to its documentation page. A rule of another plugin has no
page and no link. The [page layout of the documentation site](docs/site.md) is listed there.

## What it checks

| Coverage | Examples |
| --- | --- |
| AI writing patterns | Repeated structures, inflated register, formatting tells, and generated residue |
| General prose | Agency, word choice, scope, consistency, and promotional language |
| Documentation discipline | Internal references, status language, and project history in user documentation |
| Simplified Technical English, off by default; the `core:ste` style turns it on | Sentence length, noun groups, procedural writing, and safety text |
| Orwell-derived checks | Stale figures of speech, excess words, and unclear agency |

Some rules are judgment rules. They run in review, not in lint. The writing guidance and the semantic
review apply them.

Inspect rules from the CLI:

```sh
slopvac rules
slopvac explain core:prose-craft.wordiness
```

Pass any id from the `slopvac rules` list to `explain`.

## Configure a project

Settings live in `slopvac.toml`, which starts with `schema_version = 3`. The nearest config to each
file applies its settings to that file. Plugin selection is run-wide: lint loads plugins only from
the config at the run root, so a nested `plugins` list has no effect when lint runs from a parent
directory. The file can set:

- `styles` and `extends`, which choose the rule presets and base configs
- `plugins`, which adds data plugins and code plugins
- `[thresholds]`, which set the gates that fail a run
- `[[overrides]]`, which change settings for matching paths
- `[guidance]`, which sets how much detail `prime` prints
- `[network]`, which sets offline mode and the update check

Run this to see where each value comes from:

```sh
slopvac lint --explain-config README.md
```

It prints the layer, the file, and the line for each value, and what the value overrode. Add `--format json` to print the same data as one JSON document. An unknown
key in a user file is an error. Keys that start with `x-` are ignored.

### Which config applies

A document uses its nearest `slopvac.toml`, found by walking up from the document, plus the files
that config lists in `extends`. A parent config does not merge in, and a config has no `root` key: the
nearest config is the root for its files. To inherit settings from a parent, list it in `extends`.
The project terms file `.slopvac/terms.toml` is read from the directory of the nearest config,
unless a `terms.files` list replaces that default, including a list inherited through `extends`
(`files = []` reads no file). A document with no project config uses the core defaults and reads no
terms file, whatever directory the run starts in. Document settings also come from styles, genre, overrides, front
matter and CLI flags, not only from config files.

A directory that holds `.git` ends the walk up, so ordinarily a nested repository's documents use its
own config or the core defaults, and the outer `exclude` does not reach them. The exceptions: a
directory walk such as `slopvac lint .` still enters a nested repository, so choose targets whose
walks do not reach it, and `--config` skips discovery. A config in a nested repository that fails
to load gets no fallback from the outer `exclude`, so its failure is reported.

Terms live in `.slopvac/terms.toml`. Each term needs only `term`. A term sets the spelling that the casing rule checks. A term with an uppercase letter or a space, such as `HPE Synergy`, also hides the lexical findings inside it. A product name then raises no jargon finding. A lowercase single word such as `seamless` hides no lexical finding, but `slopvac lint` stops flagging it under the spelling rule unless the term is `case_sensitive`.

### Genre profiles

Some genres set a profile: `reference`, `agent-instructions` and `security` use `strict`,
`informal` uses `relaxed`, and the other built-in genres use `normal`. A `profile` in the project
config ranks above the genre profile, so it applies to every document. To use genre profiles, leave
`profile` out of the project config. An `[[overrides]]` entry, front matter or `--profile` still
ranks above the project config. `slopvac prime configure --level full` prints the same rules.

### Decision records

The `decision-record` genre extends `internal`. Slopvac detects it from a path under `adr/`,
`adrs/`, `decisions/` or `decision-records/`. Outside those paths a record needs a numbered file
name, such as `0001-use-postgres.md` or `20201010-choice.md`, and a MADR or log4brains heading:
`Context and Problem Statement`, `Decision Outcome`, `Decision Drivers`, `Considered Options`,
`Pros and Cons of the Options`, `Positive Consequences` or `Negative Consequences`. Headings
alone never make a page a record, so a PR write-up with them stays a change communication.
A record narrates the past and cites its sources on purpose, so the genre lowers
`docs-discipline.history-narration`, `docs-discipline.history-internal-reference` and
`prose-scope.implementation-leak` to `suggestion` and turns `docs-discipline.internal-refs` off.
Set `genre: decision-record` in front matter, or list the file in a `[[genres]]` block, for a
record that matches none of these.

### Compat styles

`slopvac plugins list` names the compat styles of the core, such as `core:legacy-normal`. They
restore the 2.x levels of a profile for `slopvac migrate --preserve-behavior`, and `styles` accepts
them by name. The core pack has no file for them, so `plugins list --format json` reports them in
`core.compat_styles` and not in `provides.styles`.

## Network use

In core `lint`, the update check is the only network use. It runs only for `lint`, `doctor`, `prime`, and
`self update`, and it caches its result for 24 hours. Plugin commands such as `plugins sync` connect
only when you run them.

These settings stop the update check:

- `--offline` or `SLOPVAC_OFFLINE=1`
- `[network] offline = true` in `slopvac.toml`
- `[network] update_check = false` in `slopvac.toml`
- `NO_UPDATE_NOTIFIER=1`, `SLOPVAC_NO_UPDATE_CHECK=1`, or `DO_NOT_TRACK=1`
- The `CI` environment variable

The 24-hour cache is the file `update-check.json` in the first of these directories:

- `$SLOPVAC_CACHE_DIR`
- `$XDG_CACHE_HOME/slopvac`
- `$HOME/.cache/slopvac`
- `%LOCALAPPDATA%\slopvac` on Windows

When the variable that picks the directory is set but is not valid UTF-8, slopvac does not fall back to the next one. The update notice stays silent and reads no cache. An online `slopvac self update` on an installer-managed install refuses with `self-update-failed` before it sends any request. With `--offline` it still refuses with `offline-network-needed` first, and a copy that the installer does not manage still gets `self-update-unmanaged`.

Offline mode is sticky. When any source turns it on, no other source turns it off.

This guarantee covers core lint only. A trusted code plugin is a separate program that runs with your network access, and `--offline` does not sandbox it. See [the network policy](docs/contract/policies.md#12-inventory-of-network-features).

## Agent setup

```sh
slopvac setup opencode
```

`setup <harness>` writes, checks, or removes the steering block and the skill for one harness.
`slopvac setup --list` prints the supported harnesses and their paths.

Agents get guidance on demand:

```sh
slopvac prime          # commands and topics
slopvac prime write    # before drafting prose
slopvac prime review   # at hand-off
```

`prime write` prints the genre table and the documentation contract. `prime review` prints the review
workflow. The agent lints first, answers the judgment checklist for the genre, and checks factual
claims against the source. The agent's own model runs the review. slopvac prints the workflow and
does not call a model. Set `[guidance] level` in `slopvac.toml` to change the detail of each topic. A
`.slopvac/PRIME.md` file adds project notes after a topic, labeled as data.

## CI integration

The pre-commit and GitHub Actions examples need the `v3.0.0` tag, so they are available from 3.0.0.

### pre-commit

```yaml
repos:
  - repo: https://github.com/slopvac/slopvac
    rev: v3.0.0 # x-release-please-version
    hooks:
      - id: slopvac
```

### GitHub Actions

```yaml
- uses: actions/checkout@v7
- uses: slopvac/slopvac@<full commit SHA of the v3.0.0 tag> # v3.0.0
  with:
    paths: README.md docs/
```

The action has no `profile` input in 3.0. Choose styles and thresholds in `slopvac.toml`, and point
the action at the file with the `config` input. By default it reports through reviewdog (`reporter: auto`). On a pull request from the same
repository it posts a review, and retries with annotations when the review fails. Other pull
requests get annotations, which need no write token. Outside pull requests it reports a check run,
which needs `checks: write`. Separately, it attempts a SARIF upload to code scanning (`sarif: true`), which
needs `security-events: write`. See the [permissioned example](docs/ci/github-action.md) and [action.yml](action.yml) for the inputs and outputs.

## Plugins

A data plugin holds rules, styles, genres, terms, and declarative taggers. It contains no code. A code
plugin speaks JSON-RPC 2.0 over stdio and can add taggers, extractors, reporters, fixers, scorers,
and model providers.

Plugins are OCI artifacts on GHCR or any registry. Release archives, local folders, and git commits
also work. `.slopvac/plugins.lock` records the version, source, and digest of each plugin.

### Registry logins

For a private registry, slopvac takes the first login it finds, in this order: environment
variables, Docker config logins, then container auth files, then credential helpers.

1. `SLOPVAC_OCI_TOKEN_<key>`, for the one registry that `<key>` names. To build `<key>`, lowercase the
   host and write `.` as `_`, `-` as `__` and the port's `:` as `___`, so `registry.example.com`
   gives `SLOPVAC_OCI_TOKEN_registry_example_com` and `localhost:5000` gives
   `SLOPVAC_OCI_TOKEN_localhost___5000`. The token goes with the username `slopvac`, or with
   `SLOPVAC_OCI_USER_<key>` when you set it.
2. `SLOPVAC_OCI_USER` plus `SLOPVAC_OCI_TOKEN`.
3. `GITHUB_TOKEN`, for `ghcr.io` only.
4. A static `auths` entry in `$DOCKER_CONFIG/config.json`, or `~/.docker/config.json` when
   `DOCKER_CONFIG` is unset.
5. A static `auths` entry in the first of these files that exists: `$REGISTRY_AUTH_FILE`,
   `$XDG_RUNTIME_DIR/containers/auth.json`, `$XDG_CONFIG_HOME/containers/auth.json`
   (`~/.config` when unset).
6. The credential helper that the Docker config names, through `credHelpers` for the registry or
   else `credsStore`.

go-containerregistry, the library behind crane, reads the container auth files only when no Docker
config exists. Slopvac also reads them when the Docker config has no entry for the registry. It
still prefers a static login over running a helper.

With none of these, access is anonymous. Slopvac reads logins from your environment and home
directory, not from the project. Slopvac asks for a login only when the registry demands one.

Slopvac looks for `docker-credential-<name>` on `PATH`, but only in safe directories. It skips
relative and empty entries, entries inside the project, and directories that others can write.
Root or you must own the helper and every directory above it. A directory that a group can write
is refused, with one exception: the `admin` group, when you belong to it. Slopvac refuses every
other group, even when you look like its only member.

If the helper exists only in an unsafe directory, slopvac does not start it. It tries the registry
without a login and continues when the registry allows that. `slopvac plugins` then prints one
notice with the code `credential-helper-anonymous` on stderr for that registry. The notice appears
with or without `SLOPVAC_LOG`, and the exit status stays 0. When the registry demands a login, the run stops with exit 2 and the code `credential-helper-untrusted`. The message names the
directory, relative to the project or as `<external>/<name>`. Tighten the permissions of that
directory, or sign in with a static `auths` login, `SLOPVAC_OCI_TOKEN_<key>` for that registry,
`SLOPVAC_OCI_USER` plus `SLOPVAC_OCI_TOKEN`, or `GITHUB_TOKEN` for `ghcr.io`.

#### Docker Desktop on macOS

Docker Desktop keeps `docker-credential-desktop` under `/Applications`, which the `admin` group
can write. That directory passes the check for a member of `admin`. A registry that `docker login`
set up then works with no extra setup. The `docker-credential-desktop` link that Docker Desktop
installs must sit in a `PATH` directory that you or root own.

A minisign signature covers each published OCI plugin, and `plugins sync` fails with exit 2 when the
signature is missing or invalid. Local folders and git commits carry no signature. A git pin names a
commit, and the trust hash covers the content.

slopvac refuses to load a code plugin until it is trusted. The refusal prints the command. It is `slopvac plugins trust` followed by the plugin name.

Trust is recorded per content hash. Only these record trust: `plugins trust`, and a `SLOPVAC_TRUST`
variable that a person wrote into the CI configuration. `plugins sync` and `plugins update` never
record trust. Agents never trust on your behalf. `plugins new`, `validate`, `test`, and `publish` build
and release your own plugins.

## Upgrade from 2.x

3.0 has no 2.x compatibility mode. It rejects a 2.x config with exit 2 and points to
`slopvac migrate`. Removed flags, options, and hooks fail with an error.

Work through the following steps. Run the `uvx` lines until 3.0.0, then drop the pin.

```sh
# 1. Read the guide
uvx --from 'slopvac==3.0.0rc9' slopvac prime migrate

# 2. Preview. This writes nothing.
uvx --from 'slopvac==3.0.0rc9' slopvac migrate

# 3. After you review the diff, apply it
uvx --from 'slopvac==3.0.0rc9' slopvac migrate --write
```

`migrate --write` rewrites the config with comments kept. `migrate --restore` undoes the last write
from its backup. See the [migration guide](docs/migrate-2-to-3.md).

## Limits

A passing run means the selected checks stayed within the configured thresholds. It does not
establish factual correctness.

## Inspired by Vale

slopvac began as a set of Vale styles, and its rule test format and style-and-package model come
from [Vale](https://vale.sh). Thanks to the Vale authors and contributors. slopvac 3.0 runs without
Vale.

For Markdown hygiene, use [rumdl](https://github.com/rvben/rumdl) next to slopvac.

## Contributing and security

See [CONTRIBUTING.md](CONTRIBUTING.md) for development and pull request guidance. Use
[SECURITY.md](SECURITY.md) to report vulnerabilities in private. File bugs, rule findings, and
proposals with an [issue form](https://github.com/slopvac/slopvac/issues/new/choose). Do not post
security reports as issues.

## License

Apache-2.0. Includes rules derived from [hardikpandya/stop-slop](https://github.com/hardikpandya/stop-slop)
(MIT). The embedded part-of-speech model is licensed CC BY-SA 4.0, and that license covers the
model file only.
