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
[Upgrade from 2.x](#upgrade-from-2x) · [Reference](https://slopvac.dev/)

`slopvac` lints prose and source comments. Its rules cover AI writing patterns and general prose
quality, including documentation discipline and technical-writing constraints. Use it on
AI-generated documentation, PR descriptions, Markdown, and comments in supported source files.

Coding agents use the CLI to inspect findings and apply fixes. The same checks run in pre-commit
and CI. Editors get the core checks through the language server.

slopvac is one native binary. The core needs no Vale. Markdown, MDX, and HTML need no Python. RST
may need a Python runtime for its bundled docutils adapter. A plugin can need its own runtime.

## Install

Pick a channel from the table. uv is the default.

| Channel | Command |
| --- | --- |
| uv (default) | `uv tool install slopvac` installs the tool. To run it once without installing, use `uvx slopvac` |
| pip | `pip install slopvac` installs it into the active environment |
| Homebrew | `brew install slopvac/tap/slopvac` |
| mise | `mise use pipx:slopvac` |
| Release archive | Downloads on the slopvac [GitHub releases](https://github.com/slopvac/slopvac/releases) page. `cargo binstall` reads these archives too |

slopvac ships no shell installer script. The Homebrew formula is its one installer.

Release archives carry minisign signatures and GitHub attestations, so you can check that a
download came from the slopvac release pipeline before you run it. Download the archive and its
`.minisig` file from the release, and save
[the release public key](https://github.com/slopvac/slopvac/blob/main/keys/slopvac-release.pub) as
`slopvac-release.pub`. Then run both checks, with the file name for your platform in place of
`slopvac-x86_64-unknown-linux-gnu.tar.gz`:

- `minisign -Vm slopvac-x86_64-unknown-linux-gnu.tar.gz -p slopvac-release.pub`
- `gh attestation verify slopvac-x86_64-unknown-linux-gnu.tar.gz -R slopvac/slopvac`

minisign reads the `.minisig` file next to the download and exits non-zero for a changed file or a
signature from another key. It also prints the signed trusted comment, which names the file and the
release, such as `slopvac-release file:slopvac-x86_64-unknown-linux-gnu.tar.gz version:X.Y.Z`.
[Signatures](https://github.com/slopvac/slopvac/blob/main/docs/release/distribution.md#signatures)
describes the key and the trusted comment.

Release builds cover macOS (arm64) and Linux (arm64 and x86_64). Windows needs WSL, because no
native Windows build ships: inside a WSL distribution, install the Linux build through one of these
channels.

- uv, pip, mise, Homebrew on Linux and the Linux release archives work as on any Linux machine.
- `uvx slopvac` works without an install.

To update later, run `slopvac self update`. For an install from a channel in the table, it prints
the upgrade command of that channel, such as uv, pip, Homebrew or mise. It leaves the binary as it
is and exits with status 2. Run that command to upgrade. For a release archive, or an install it
cannot place, it points you to the releases page. The one exception is a binary that a cargo-dist
install receipt lists, which no channel in the table writes. For that binary, `self update`
downloads the newest stable archive, verifies its signature and replaces the binary.

## Quick start

Run the commands below with `slopvac` on your `PATH`, from `uv tool install slopvac`. For
a one-off run, replace `slopvac` with `uvx slopvac`. Run them in your project, and replace
`README.md` and `src/app.py` with a Markdown file and a source file of that project.

```sh
slopvac init
slopvac lint README.md
slopvac lint src/app.py --mode code-comments
```

The last command lints the comments of a source file.

slopvac also reads the prose inside Word, PowerPoint and Excel files, OpenDocument files, and PNG
diagram exports that embed their draw.io, Excalidraw or PlantUML source. Name the file as you would
a Markdown file, for example `slopvac lint report.docx`. These inputs are read-only, and `--fix`
leaves them as they are. [Lint binary inputs](docs/guides/binary-inputs.md) lists the formats and limits.

`init` creates `slopvac.toml` when absent and keeps an existing file unless you pass `--force`. It also writes the steering block and skill for the `agents` harness; pass `--skip-agents` to write the config only. A
passing run exits 0. Findings above a threshold exit 1. An incomplete check exits 2. Treat exit 2 as
a failed check, never as a pass.

```sh
slopvac lint README.md --format json --out slopvac-report.json
slopvac lint README.md --fix
```

`--fix` applies the safe substitutions of the built-in rules, plus the edits that a trusted fixer
plugin returns for the rules that `[[hooks.fixers]]` routes to it. It reports the other findings.
Run `slopvac lint README.md --fix --dry-run` to see the edits before any file changes, and review
the diff before you keep them.

`lint --format` takes `text`, `pretty`, `full`, `json`, `github`, `sarif`, `rdjsonl`,
`codeclimate`, `junit`, `checkstyle`, `markdown`, or `html`. A reporter plugin adds
`plugin:<plugin>:<hook>`, once `[hooks] reporters` lists the hook and you trust the plugin. The [CLI reference](docs/reference/cli.md)
describes each one.

The language server reports the core and data-plugin findings to editors. It runs no code-plugin
hooks, so use `slopvac lint` when a result depends on a hook. SARIF and rdjsonl output link each rule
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
file applies its settings to that file, its `plugins`, `[hooks]` and `[formats]` included. `--config`
gives every file one config. A run with a plugin reporter needs a single config: with several, it
exits 2 with `reporter-config-ambiguous`.

A config that lists plugins takes them from the lockfile under its own directory. One exception: a
nested config that extends the `slopvac.toml` of a directory above it and inherits the list without
redeclaring it uses the lock of that directory. Add a plugin with `slopvac plugins add <id>` in the
config's directory: it writes the `[[plugins]]` entry and the lock entry together.
`slopvac plugins sync` installs what the lock pins and adds no entry. So a config entry with no lock
entry makes lint exit 2 with `plugin-not-locked`.

To repair an entry you wrote by hand, restore the reviewed `slopvac.toml` and
`.slopvac/plugins.lock` pair. Or save the entry, remove it, and run `plugins add` with its
`--source` and `--version` values. `plugins add` writes only the ID, source and version, so copy
any reviewed `env` list of the root config back into the new entry.

Only the run's root config grants environment variables through `plugins[].env`. The root config is
the `--config` file, or else the config nearest the working directory. A nested config's `env` lists
are ignored with the notice `plugin-env-nested-ignored`, so put grants in the root config.

The file can set:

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

It prints the layer of each value, its source location when available, and what the value overrode.
Add `--format json` to print the same data as one JSON document. An unknown key in a user file is
an error. A key that starts with `x-` is an extension field, which slopvac ignores. Under `[rules]`
and `[categories]` such a key is a name, and slopvac checks it.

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

Terms live in `.slopvac/terms.toml`. Each term needs only `term`. A term sets the spelling that the casing rule checks. A term with an uppercase letter or a space, such as `HPE Synergy`, also hides the lexical findings inside text that spells it as declared, so the product name raises no jargon finding. Text that spells the term differently raises a casing finding and hides nothing. A lowercase single word such as `seamless` hides no lexical finding.

### Genre profiles

Some genres set a profile: `reference`, `agent-instructions` and `security` use `strict`,
`informal` uses `relaxed`, and the other built-in genres use `normal`. A `profile` in the project
config ranks above the genre profile, so it applies to every document. To use genre profiles, leave
`profile` out of the project config. An `[[overrides]]` entry or front matter still
ranks above the project config. `slopvac prime configure --level full` prints the same rules.

### Decision records

The `decision-record` genre extends `internal`. Slopvac detects it only from a path under
`adr/`, `adrs/`, `decisions/` or `decision-records/`. Headings and numbered file names never
make a file a record, so a PR write-up or release note with MADR headings keeps its own genre.
A record narrates the past and cites its sources on purpose, so the genre lowers
`docs-discipline.history-narration`, `docs-discipline.no-longer-change`,
`docs-discipline.history-internal-reference` and `prose-scope.implementation-leak` to `suggestion` and turns `docs-discipline.internal-refs` off.
For a record outside those paths, such as `docs/ADR-0003.md`, set the genre in front matter:

```markdown
---
slopvac:
  v: 3
  genre: decision-record
---
```

Or list the file in a `[[genres]]` block.

### Compat styles

`slopvac plugins list` names the compat styles of the core, such as `core:legacy-normal`. They
restore the 2.x levels of a profile for `slopvac migrate --preserve-behavior`, and `styles` accepts
them by name. The core pack has no file for them, so `plugins list --format json` reports them in
`core.compat_styles` and not in `provides.styles`.

## Network use

In core `lint`, the background update check is the only network use. It runs for `lint`, `doctor`
and `prime`, and it caches its result for 24 hours. Plugin commands such as `plugins sync` connect
only when you run them.

These settings stop the background update check and its notice:

- `--offline` or `SLOPVAC_OFFLINE=1`
- `[network] offline = true` in `slopvac.toml`
- `[network] update_check = false` in `slopvac.toml`
- `NO_UPDATE_NOTIFIER=1`, `SLOPVAC_NO_UPDATE_CHECK=1`, or `DO_NOT_TRACK=1`
- The `CI` environment variable

For an install from the channels above, `slopvac self update` prints the upgrade command of your
channel, or the releases page URL for an archive or `cargo binstall` install, and stops before any network step.

The 24-hour cache is the file `update-check.json` in the first of these directories, on macOS,
Linux and WSL:

- `$SLOPVAC_CACHE_DIR`
- `$XDG_CACHE_HOME/slopvac`
- `$HOME/.cache/slopvac`

When the variable that picks the directory is set but is not valid UTF-8, slopvac does not fall back to the next one. The update notice stays silent and reads no cache.

Offline mode is sticky. When any source turns it on, no other source turns it off.

This guarantee covers core lint only. When offline, slopvac does not start a plugin that declares
network use. Any other trusted code plugin is a separate program that runs with your network access,
and `--offline` does not sandbox it. See [the network policy](docs/contract/policies.md#12-inventory-of-network-features).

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

`prime write` prints the documentation contract and the writing rules. `prime configure --level full`
prints the genre table. `prime review` prints the review workflow: lint first, answer the judgment
checklist for the genre, and check factual claims against the source. The workflow asks for a
reviewer other than the author, such as a subagent on a model that differs from the author's.
`[guidance] review_depth = "self"` in `slopvac.toml` is the explicit exception: the author reviews its
own change. `prime` only prints instructions and calls no model. Set `[guidance] level` to change the
detail of each topic. A `.slopvac/PRIME.md` file adds project notes after a topic, labeled as data.

`slopvac review` is a separate command. It plans the review of a revision and, for a type that needs
one, calls the reviewer model through the provider plugin that `[review] provider` names. What the
provider receives depends on `--type` (`auto` picks the least type that covers the change):

- `mechanical` has an empty payload: the claims diff is all that `slopvac review` checks, and it
  prints the plan. It does not run lint, so run `slopvac lint` on the revised file yourself.
- `update` sends each changed passage with its original, each added sentence and each deleted
  sentence.
- `rewrite` sends the original and the revised documents whole.

No provider is called for `mechanical`, for a payload with no items, or under `--dry-run`.
`--reviewer-model` names a model that should differ from the author's. Preview the exact payload
with `--dry-run`:

```sh
slopvac review --original before.md after.md --dry-run
```

## CI integration

### pre-commit

The hook runs the `slopvac` on your `PATH`, so install it first, for example with
`uv tool install slopvac`. The `rev` pins the hook definition and not the tool. See
[Git hooks](docs/hooks.md).

```yaml
repos:
  - repo: https://github.com/slopvac/slopvac
    rev: <release tag> # gh release view -R slopvac/slopvac --json tagName -q .tagName
    hooks:
      - id: slopvac
      - id: slopvac
        alias: slopvac-comments
        args: [--mode, code-comments]
        types_or: [rust, python]
```

The first entry is a prose hook: it checks staged Markdown, reStructuredText, plain-text and HTML
files. The second checks the comments of staged source files. Drop it, or change `types_or` to your
languages.

### GitHub Actions

This snippet is a template. Replace `<release tag>` with what `gh release view -R slopvac/slopvac --json tagName -q .tagName`
prints, and `<commit SHA of the release tag>` with what `gh api repos/slopvac/slopvac/commits/<release tag> -q .sha` prints.

```yaml
- uses: actions/checkout@<checkout tag> # gh release view -R actions/checkout --json tagName -q .tagName
- uses: slopvac/slopvac@<commit SHA of the release tag> # <release tag>
  with:
    paths: README.md docs/
```

The action refuses the `profile` input, which 3.0 removed. Choose styles and thresholds in `slopvac.toml`, and point
the action at the file with the `config` input. The lint exit code covers every finding in the
linted files. reviewdog posts only the findings on lines that the pull request adds, so the job can
fail on a finding that no review comment shows. The SARIF upload to code scanning lists every finding. By default it reports through reviewdog (`reporter: auto`). On a pull request from the same
repository it posts a review, and retries with annotations when the review fails. A run whose actor
is Dependabot or Renovate gets annotations only. Other pull requests get annotations, which need no write token. Outside pull requests it reports a check run,
which needs `checks: write`. Separately, it attempts a SARIF upload to code scanning (`sarif: true`), which
needs `security-events: write`. See the [permissioned example](docs/ci/github-action.md) and [action.yml](action.yml) for the inputs and outputs.

## Plugins

A data plugin holds rules, styles, genres, terms, and declarative taggers. It contains no code. A code
plugin speaks JSON-RPC 2.0 over stdio and can add taggers, extractors, binary extractors,
reporters, fixers, scorers, model providers and recipes. The
[plugin examples](examples/validation-plugins/README.md) show these hooks, and
[publishing plugins](docs/guides/publishing-plugins.md) covers releases.

Plugins are OCI artifacts on GHCR or any registry. Release archives, local folders, and git commits
also work. `.slopvac/plugins.lock` records the version and source of each plugin, and the content
digest of each OCI, release archive and git source. A local folder has no digest in the lock: a run
reads the folder as it stands, so commit the folder's contents together with the lock.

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

slopvac refuses to load a code plugin until it is trusted. The refusal prints the command. It is `slopvac plugins trust <id>`, where `<id>` is the plugin id. The command needs the id.

Only `plugins trust` records trust. What a record covers depends on the plugin:

- A code plugin, and a data plugin from an OCI artifact, archive or git commit, is trusted by its
  content hash. A changed tree needs trust again.
- A data plugin in a project folder that a run reads in place is trusted by the folder's location.
  A later edit to its files needs no new trust, so the record does not vouch for the contents.

In CI, a `SLOPVAC_TRUST` variable that a person wrote into the CI configuration authorizes the run
that reads it and stores no record. What the hash covers depends on the plugin:

- For an in-place **data** plugin in a project folder, the hash names the plugin id and the path. It
  authorizes whatever folder stands at that path in the checkout.
- A **code** plugin gets no path-only pin. Its hash covers its files, its install path and its
  `PATH`, so the run refuses it until a hash for that exact tree and runner matches. On a fresh
  runner no hash matches a code plugin that receives an environment value; see
  [Code plugins](docs/ci/github-action.md#code-plugins).

`plugins sync` and `plugins update`
record no trust, and an agent records none on your behalf. `plugins new`, `validate`, `test`, and
`publish` build and release your own plugins.

## Upgrade from 2.x

3.0 has no 2.x compatibility mode. It rejects a 2.x config with exit 2 and points to
`slopvac migrate`. Removed flags, options, and hooks fail with an error.

Work through the following steps. Run the `uvx` lines if slopvac is not installed. `slopvac@latest`
makes uvx fetch the newest release instead of reusing a cached 2.x tool. Check that
`uvx slopvac@latest --version` prints `slopvac 3.` and a version before you start.

```sh
# 1. Read the guide
uvx slopvac@latest prime migrate

# 2. Preview. This writes nothing.
uvx slopvac@latest migrate

# 3. After you review the diff, apply it
uvx slopvac@latest migrate --write
```

`migrate --write` rewrites the config with comments kept. `migrate --restore` undoes the last write
from its backup. It refuses when a file changed after the write. `--force` overwrites those edits,
so save them first. See the [migration guide](docs/migrate-2-to-3.md).

## Limits

A passing run means the selected checks stayed within the configured thresholds. It does not
establish factual correctness.

A run that exits 2 can show no finding. Read `documents[].unchecked` and `notices` in the JSON
report to see what was not checked and why. The
[configuration guide](docs/guides/configuration.md) lists the run budgets.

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
