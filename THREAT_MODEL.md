# Slopvac threat model

This file is the single source for slopvac's security posture and scope. [SECURITY.md](SECURITY.md) points here. The threat register, the controls and the tests that prove them are in [docs/contract/threat-model.md](docs/contract/threat-model.md) (the register). When the two disagree about scope or posture, this file wins. Fix the register in the same change.

Last reviewed: 2026-12-24. This model describes slopvac 3.0, a native Rust binary. Slopvac 3.0 replaced the 2.x Python linter that an earlier version of this file described.

## What slopvac is

Slopvac lints prose and source comments. It ships as one native binary (wheel, release archive and Homebrew formula), a composite GitHub Action ([action.yml](action.yml)) and pre-commit hooks ([.pre-commit-hooks.yaml](.pre-commit-hooks.yaml)). It runs on a developer machine or in CI, under the invoking user's rights. Slopvac has no server, account system or inbound network listener. `slopvac lsp` speaks the language-server protocol over standard input and output.

What the binary does, and so what can go wrong:

- reads project files and Git metadata, including Markdown, MDX, HTML, RST and source comments, and the binary containers OOXML, ODF and PNG;
- loads `slopvac.toml`, `.slopvac/plugins.lock`, rule packs and plugins;
- fetches, verifies, extracts and runs plugins (OCI registries, release archives, git pins, local folders), and spawns plugin processes and helper programs (`gh`, credential helpers, the managed Python runtime);
- optionally writes: `--fix`, `migrate`, `init`, `setup`, reports and the per-user cache;
- serves editors over `slopvac lsp`;
- updates itself (`slopvac self update`) and checks a minisign signature against a compiled-in release key;
- sends document text to a provider plugin for a review, and files issues through `gh` on request.

## Security objectives

1. Linting an untrusted checkout must not run code that the user did not authorize. Code runs only from a trusted plugin hash, an explicit operator choice or the installed binary.
2. Reads and writes stay inside the paths the caller authorized. Write operations refuse a symbolic link out of the project. `--fix`, `migrate` and strict confined reads also refuse a file with more than one hard link. `init` guards against symbolic links only. Lint resolves the symbolic links that the caller names.
3. Incomplete analysis fails closed. A lint run that cannot finish exits 2. A part of a readable container that no extractor supports gives an info notice and exit 0 (R16), so CI must read the report, not only the exit code.
4. A hostile document, filename or plugin output must not inject terminal, log, HTML, SARIF, workflow-command or Markdown structure. The register rows O1 to O3 track the controls, and some are still pending.
5. What slopvac installs is the bytes that it expected. Signed OCI plugins, update archives and the revocation list carry a signature that names the publisher (a minisign signature). First-party OCI plugins verify against the compiled-in plugins key. A third-party registry host and namespace verify against a key that the user pinned. Update archives and the revocation list verify against the compiled-in release key. The plugin index can display a key, but it is not a signing authority. Git and local plugins carry no signature (K11): a full commit hash or a content hash pins them. Archive plugins are pinned by the lockfile digest (N9). Extra plugin indexes (R18) and the latest-release metadata (R11) are unsigned.
6. Hostile input should not cause unbounded CPU, memory, disk or descriptor use. Budgets, deadlines and archive and container limits apply on a best-effort basis (R2): there is no process-count cap, and the plugin memory cap exists on Linux only.
7. Jobs that run untrusted pull-request code get read-only permissions and no release credentials, no identity to publish with and no writable token. The workflows set this. Slopvac does not enforce it.

## Actors

| Actor | In scope | Notes |
|---|---|---|
| Hostile pull-request author or document author | Yes | Controls documents, `slopvac.toml`, the lockfile and workflows in a project. Primary attacker. |
| Malicious or compromised plugin publisher; registry or network attacker | Yes | Mitigated by signatures, digests, the trust store and the revocation list. Residual risk R1 applies once a plugin is trusted. |
| Confused or hostile provider output (model text) | Yes | The host cuts the paths from provider output to edits and verdicts. |
| **Same-user process, honest mistake or crash** | **Yes** | See [the same-user swap-race clauses](#the-same-user-swap-race-clauses-t6-r6). |
| **Same-user process, deliberate attacker** | **No** | See [the same-user swap-race clauses](#the-same-user-swap-race-clauses-t6-r6). |
| Root, or an attacker with the user's full rights | No | Slopvac is not a sandbox. |
| Registry operator security; model behavior; Sigstore; native Windows | No | Out of scope for 3.0. |

## The same-user swap-race clauses (T6, R6)

The register's actor T6 is a local process that runs as the same user. Residual risk R6 records what slopvac does not defend. Those entries follow the posture set out here.

In scope, and covered by tests:

- **Honest mistakes and bugs.** A second slopvac run, an editor, a formatter, a build tool or a sync agent that touches the project, the cache or a destination while slopvac works.
- **Crashes and interrupted runs.** A kill or a power loss during an atomic replacement leaves the old file or a complete new one. A record that slopvac writes in place, such as the update lock record, can stay partial. Slopvac refuses a malformed record and does not read it as valid. A stale lock, a leftover temporary file or a half-extracted cache entry fails closed or is rebuilt.
- **Ordinary concurrent writes.** Two writers that race to create the same cache entry or temporary name, or two concurrent `self update` runs, must not corrupt the result. The update lock guards that case (R14).
- **The cheap checks that already exist.** `slopvac-fs` checks, before the rename, that the temporary name still identifies the staged file, and fails the write when it does not. That check does not see an edit to the destination, or a move of its parent. The gap before the rename exists whoever causes it.

Out of scope:

- **Deliberate tampering by a same-user attacker:** swapping a destination, its parent, a temporary file, a file between check and use, or a directory. The swap happens during a `slopvac-fs` write, a confined read, a migrate run or a spawn check. That process already has the user's files and credentials and can do the same work without slopvac. Slopvac narrows the window where that is cheap. It does not close it.
- Deliberate writes by the same user to the trust store, the cache, managed environments, the provenance floor record or the install directory.

What this means for tests:

- Keep a test that proves a control the register names, whatever the actor. TM-7 is one: it changes the original plugin tree after the trust check and proves that the verified private copy runs (P10, P11). The register's R6 accepts a change to the private copy or its ancestors.
- Keep a test that models an accident, a crash or ordinary concurrency.
- A test that scripts a precise adversarial interleaving of the same user, beyond a named control, has no requirement behind it. Delete it, or reduce it to one case that records the residual risk.

R6, R13, R14, R17, R26 and R27 in the register follow these clauses.

## Untrusted input and operator capabilities

Untrusted:

- file contents, Unicode, sizes and filenames
- Git-derived paths
- project configuration and the lockfile from a checkout
- custom rule and vocabulary data
- plugin output and provider output
- registry, index and release responses
- Action inputs when a workflow derives them from pull-request data

Operator-authorized, so not attacks: explicit CLI targets and globs, `--config`, `--out`, `--fix`, a chosen plugin source, `SLOPVAC_TRUST`, and the Action inputs `binary` and `version`. A workflow must not fill these from attacker-controlled data (R5).

## Trust boundaries

| Boundary | Trust |
|---|---|
| Registry, plugin index, release hosts, git remotes | Hostile. Each installable artifact is checked against a digest, a signature or a pinned commit. Extra plugin indexes and latest-release metadata are unsigned (R18, R11). Objective 5 lists which source gets which check. |
| Docker credential helpers | A program that `$DOCKER_CONFIG/config.json`, or `~/.docker/config.json` without it, names. It runs as `docker-credential-<name>` with a checked name (N6). |
| `gh` | Slopvac looks up the fixed name `gh` in trusted `PATH` directories only (I7, R13). |
| The slopvac process | Trusted. |
| A trusted plugin process | Trusted only as far as its author. It runs with the user's rights and there is no sandbox (R1). |
| The runtime inside a plugin executable | Trusted with the plugin. A TypeScript plugin is one executable from `bun build --compile` that holds the Bun runtime, the script and the SDK's Node-API addon. The trust hash covers that whole file, so trusting the plugin trusts the Bun release its author built with. What the runtime reads and writes outside the plugin tree is residual risk R27. |
| Project files | Hostile. A project is data from whoever can open a pull request. |

The table in section 4 of the register lists the data flows F1 to F12.

## Where the details live

| Topic | Place |
|---|---|
| Threat register and controls (section 6), tests (section 7), residual risks (section 8) | [docs/contract/threat-model.md](docs/contract/threat-model.md) |
| Plugin protocol and host limits | [docs/contract/plugin-protocol.md](docs/contract/plugin-protocol.md) |
| CI, release and publishing permissions | [docs/release](docs/release) and the workflow files |
| Reporting a vulnerability | [SECURITY.md](SECURITY.md) |

## Assumptions and non-goals

- Slopvac is a developer tool, not a sandbox for plugins, configuration or documents from a source the user chose to trust.
- A trusted plugin has the user's rights (R1). A user who trusts a hash accepts that.
- GitHub-hosted runners are the intended CI environment. This repository also routes trusted CI work to a self-hosted pool on a best-effort basis. Self-hosted runners raise the impact of every CI-side risk, so keep untrusted pull-request code off them.
- One trusted CI job holds an Actions-write `GITHUB_TOKEN`: the `rerun` job of `nightly-rerun.yml` has `actions: write` to re-run one Nightly leg that GitHub never started. It checks out the default branch and gets only the Nightly run's id, conclusion and attempt from the event, and reads the first attempt's job records and the run's live status before it sends one job re-run request. Residual risk R28 in the register covers it.
- The TypeScript SDK publisher, `publish-ts-sdk.yml`, uses three release credentials, each in one job. The `npm` job runs in the `npm` environment, whose reviewer approves each run. It gets `id-token: write` for npm trusted publishing and the `NPM_TOKEN` environment secret. That token is the one exception to trusted publishing: npm cannot trust a publisher for a package that does not exist yet, so the first publish of each package needs it. `scripts/publish.mjs` passes it only to that `npm publish`, and the owner revokes it after the first publishes. The `release` job, in the `release-app` environment, mints the release App token to publish the GitHub release. Residual risk R30 in the register covers the token.
- Style or prose correctness is not a security property, unless it bypasses a gate or triggers a privileged side effect.

## Update this model when

Slopvac gains any of these:

- a network integration, a credential or a sandbox
- a new executable or plugin discovery path, or a new file-writing command
- a new Action permission or input, or a release credential
- a report upload or a new cache trust assumption

Change the same-user clauses only with the owner's agreement.
