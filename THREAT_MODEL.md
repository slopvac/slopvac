# Slopvac threat model

This is the single source for slopvac's security posture and scope. [SECURITY.md](SECURITY.md) points here. The threat register, the controls and the tests that prove them are in [docs/contract/threat-model.md](docs/contract/threat-model.md) (the register). When the two disagree about scope or posture, this file wins. Fix the register in the same change.

Last reviewed: 2026-12-21. This model describes slopvac 3.0, a native Rust binary. The 2.x Python linter that an earlier version of this file described is gone.

## What slopvac is

Slopvac lints prose and source comments. It ships as one native binary (wheel, release archive and installer), a composite GitHub Action ([action.yml](action.yml)) and pre-commit hooks ([.pre-commit-hooks.yaml](.pre-commit-hooks.yaml)). It runs on a developer machine or in CI, under the invoking user's rights. There is no server, account system or inbound network endpoint.

What the binary does, and so what can go wrong:

- reads project files and Git metadata, including Markdown, MDX, HTML, RST and source comments, and the binary containers OOXML, ODF and PNG;
- loads `slopvac.toml`, `.slopvac/plugins.lock`, rule packs and plugins;
- fetches, verifies, extracts and runs plugins (OCI registries, release archives, git pins, local folders), and spawns plugin processes and helper programs (`gh`, credential helpers, the managed Python runtime);
- optionally writes: `--fix`, `migrate`, `init`, `setup`, reports and the per-user cache;
- updates itself (`slopvac self update`), checking a minisign signature against a compiled-in release key;
- sends document text to a provider plugin for a review, and files issues through `gh` on request.

## Security objectives

1. Linting an untrusted checkout must not run code that the user did not authorize. Code runs only from a trusted plugin hash, an explicit operator choice or the installed binary.
2. Reads and writes stay inside the paths the caller authorized. Slopvac follows no symbolic link out of the project and refuses a file with more than one hard link.
3. Incomplete analysis fails closed. An error, a timeout or a skipped part never looks like a clean result (exit 2, or a visible notice).
4. A hostile document, filename or plugin output cannot inject terminal, log, HTML, SARIF, workflow-command or Markdown structure.
5. Plugins, updates and the revocation list are authentic: a signature or digest binds each one to the expected publisher and version.
6. Hostile input cannot cause unbounded CPU, memory, disk, process or descriptor use (budgets, deadlines, archive and container limits).
7. A pull request cannot reach release credentials, the publishing identity or a writable token.

## Actors

| Actor | In scope | Notes |
|---|---|---|
| Hostile pull-request author or document author | Yes | Controls documents, `slopvac.toml`, the lockfile and workflows in a project. Primary attacker. |
| Malicious or compromised plugin publisher; registry or network attacker | Yes | Mitigated by signatures, digests, the trust store and the revocation list. Residual risk R1 applies once a plugin is trusted. |
| Confused or hostile provider output (model text) | Yes | The host cuts the paths from provider output to edits and verdicts. |
| **Same-user process, honest mistake or crash** | **Yes** | See the next section. |
| **Same-user process, deliberate attacker** | **No** | See the next section. |
| Root, or an attacker with the user's full rights | No | Slopvac is not a sandbox. |
| Registry operator security; model behavior; Sigstore; native Windows | No | Out of scope for 3.0. |

## The same-user swap-race clauses (T6, R6)

The register's actor T6 is a local process that runs as the same user. Residual risk R6 records what slopvac does not defend. This section is the posture those entries follow.

In scope, and covered by tests:

- **Honest mistakes and bugs.** A second slopvac run, an editor, a formatter, a build tool or a sync agent that touches the project, the cache or a destination while slopvac works.
- **Crashes and interrupted runs.** A kill or a power loss between a check and a write must leave the original file or a complete new one, never a torn file. A stale lock, a leftover temporary file or a half-extracted cache entry must fail closed or be rebuilt.
- **Ordinary concurrent edits.** Two writers racing to create the same cache entry or temporary name must not corrupt it. A change between check and use that happens by accident is detected where a compare is cheap (`slopvac-fs` compares the staged file with its name before the rename) and fails the write.

Out of scope:

- **A deliberate same-user attacker** who swaps a destination, its parent, a temporary file, a file between check and use, or a directory during a `slopvac-fs` write, a confined read, a migrate run or a spawn check. That process already has the user's files and credentials and can do the same work without slopvac. Slopvac narrows the window where that is cheap. It does not close it, and no test needs to prove that it does.
- Writes by the same user to the trust store, the cache, managed environments, the lockfile's floor record or the install directory.

What this means for tests: a test of a swap race stays when it models an accident, a crash or ordinary concurrency, or when it checks the cheap compare that fails closed. A test that scripts a precise adversarial interleaving by a deliberate same-user attacker has no requirement behind it. Delete it, or reduce it to one case that records the residual risk (TM-7 for the spawn check). R6, R13, R14, R17 and R26 in the register follow this rule.

## Untrusted input and operator capabilities

Untrusted: file contents, Unicode, sizes and filenames; Git-derived paths; project configuration and the lockfile from a checkout; custom rule and vocabulary data; plugin output; provider output; registry, index and release responses; Action inputs when a workflow derives them from pull-request data.

Operator-authorized, so not attacks: explicit CLI targets and globs, `--config`, `--out`, `--fix`, a chosen plugin source, `SLOPVAC_TRUST`, and the Action inputs `source` and `version`. A workflow must not fill these from attacker-controlled data (R5).

## Trust boundaries

| Boundary | Trust |
|---|---|
| Registry, plugin index, release hosts, git remotes | Hostile. Every download is checked against a digest, a signature or a pinned commit. |
| Credential helpers and `gh` | A program chosen by a file in the user's home directory. Run from a trusted `PATH` directory (R13). |
| The slopvac process | Trusted. |
| A trusted plugin process | Trusted only as far as its author. It runs with the user's rights and there is no sandbox (R1). |
| Project files | Hostile. A project is data from whoever can open a pull request. |

The data flows (F1 to F12) are drawn in section 4 of the register.

## Where the details live

| Topic | Place |
|---|---|
| Threat register, controls, tests, residual risks R1 to R26 | [docs/contract/threat-model.md](docs/contract/threat-model.md) |
| Plugin protocol and host limits | [docs/contract/plugin-protocol.md](docs/contract/plugin-protocol.md) |
| CI, release and publishing permissions | [docs/release](docs/release) and the workflow files |
| Reporting a vulnerability | [SECURITY.md](SECURITY.md) |

## Assumptions and non-goals

- Slopvac is a developer tool, not a sandbox for plugins, configuration or documents from a source the user chose to trust.
- A trusted plugin has the user's rights (R1). A user who trusts a hash accepts that.
- GitHub-hosted runners are the intended CI environment. Self-hosted runners raise the impact of every CI-side risk.
- Style or prose correctness is not a security property, unless it bypasses a gate or triggers a privileged side effect.

## Update this model when

Slopvac gains a network integration, a credential, a sandbox, a new executable or plugin discovery path, a new file-writing command, a new Action permission or input, a release credential, a report upload or a new cache trust assumption. Change the same-user clauses only with the owner's agreement.
