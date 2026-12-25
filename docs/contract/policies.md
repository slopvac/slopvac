# Slopvac 3.0 policies: network, accessibility and API lifecycle

Status: contract for 3.0. Plan: [slopvac-3.md](../design/slopvac-3.md).

This document sets three policies that the 3.0 binary, its schemas, and its plugin protocol must follow.

Paragraphs and bullets labeled **2.x behavior** describe `packages/slopvac-lint`, and each names the source file. Every other statement is a 3.0 requirement. The release-readiness gate lists this document and blocks on its conformance tests (section 4).

"Must" is a requirement on the 3.0 binary. "Network" means any connection outside the local machine, including DNS lookups and registry or API calls.

## 1. Network and privacy

### 1.1 Principles

1. `lint`, `validate`, `rules`, `explain`, `prime`, `reference`, and `claims` read local files only. The one exception is the background update check (section 1.2), which the opt-outs in section 1.3 disable.
2. Every network feature is a named command or hook in the table in section 1.2. No other code path opens a connection.
3. Document text, finding text, file paths, and rule hit counts stay local. The update-check request is the only usage-like traffic, and it carries no document data. Slopvac has no telemetry.
4. A failed or refused connection never changes a lint verdict. It prints an error, and it exits 2 (incomplete) only when the user asked for the network operation.
5. Slopvac has no prompts, so consent is an explicit command or flag. A flag such as `--yes` binds a command and cannot tell who ran it. The prime text therefore tells agents to get the user's approval of the previewed output first.

### 1.2 Inventory of network features

| Feature | 2.x behavior | 3.0 requirement |
|---|---|---|
| Update check | A detached process asks `https://pypi.org/pypi/slopvac/json` for the latest version and caches the result for 24 hours (`update_notice.py`). Any command except `prime` may start it. Machine-readable output or a report file prevents it (`cli.py`). It runs only when stderr is a TTY. | Check the registry that matches the install method (`update-informer`). Only `lint`, `doctor`, `prime`, and `self update` may start it. Cache the result for 24 hours. Show it in `prime`, in JSON `notices`, and in `--version --json`, so agents see it. |
| `self update` | None. | Runs only for installs from the slopvac installer. It downloads the release archive, verifies the minisign signature, and then replaces the binary. |
| OCI plugin fetch | None. 2.x has no plugins. | `plugins sync`, `plugins update`, and `plugins publish` pull or push OCI artifacts. The client is hand-written on `ureq`. Initial support covers the documented GHCR flows (anonymous and basic tokens). `docker_credential` helpers extend this to other registries within the tested scope of the owning bead. |
| Release-archive plugins | None. | `plugins sync` downloads a plugin archive over HTTPS and checks the digest that the lockfile pins. |
| Git plugins | None. | A plugin pinned to a git commit clones during `plugins sync` only. |
| Outdated check | None. | `plugins outdated` lists newer digests and versions from the pinned sources. |
| Plugin index search | None. | `plugins search` fetches the signed first-party index from `oci://ghcr.io/slopvac/plugin-index` and each extra index that the project config names (`https://` or `oci://`), and verifies only the first-party one. Each index is cached in the per-user cache. A failed fetch shows the cache and exits 2, and offline reads the cache only ([plugin-index.md](plugin-index.md), sections 5 to 9). |
| Issue submission | `prime report` prints a workflow that tells an agent to run `gh issue create` after the user approves the exact post (`guidance.py`). The `gh` program connects. | `slopvac report` posts nothing itself. It prints the exact `gh issue create` command, and `--gh --yes` runs it through the GitHub CLI, which holds the login. Slopvac never reads a token. Without `gh`, the user opens a prefilled issue-form URL. Both paths need the consent step in section 1.5. `--gh --unattended` files without the preview step, only on a release candidate with the user's recorded consent (section 1.5). Before it files, `--unattended` runs one `gh issue list` search for an open issue with the same title. |
| Model-provider hooks | None. | A plugin that implements the model-provider hook may contact a model service. Slopvac core does not. Consent rules apply (section 1.5). |
| LSP server | None. | `slopvac lsp` talks to the editor over stdio and opens no connection. |
| Code plugins in general | None. | A plugin process is a separate program, and 3.0 leaves its network access unsandboxed. The trust command (section 1.6) is the control. The threat model records the residual risk. |

Downloads at install time sit outside the binary, so the binary cannot check them. Section 1.2.1 sets what each install channel must verify in its place. In this repository, `scripts/install_vale.py` downloads Vale for development, and 3.0 removes Vale.

### 1.2.1 Install channels

Each channel below must tie the slopvac it installs to the release before the user runs it. The release key is `keys/slopvac-release.pub`. Threat-model rows K16 to K19 track the state of each requirement on `main`.

| Channel | 3.0 requirement |
|---|---|
| Shell installer (`slopvac-installer.sh`) | The installer is a release asset with its own minisign signature, so a user who checks that signature can trust the sha256 values it embeds. It embeds the sha256 of every archive that it can install, and takes no checksum from the environment. It stops before it unpacks an archive whose sha256 is missing or differs, and when neither `sha256sum` nor `shasum -a 256` can compute the sha256. The archives come from the release page. `--download-url URL` is the one way to name another location, such as a mirror, and never changes which checks run. The environment variables `SLOPVAC_DOWNLOAD_URL`, `INSTALLER_DOWNLOAD_URL`, `SLOPVAC_INSTALLER_GITHUB_BASE_URL` and `SLOPVAC_INSTALLER_GHE_BASE_URL` have no effect (owner decision, 2026-12-21). Only curl sends `SLOPVAC_GITHUB_TOKEN`, only over HTTPS to the release page, and only when no `--download-url` is given, even one that names the release page. The request with the token follows no redirect, and curl reads no `.curlrc`, so a redirect target never receives the token. When `sha256sum` fails or prints no sha256, the installer tries `shasum -a 256`. Before the release signs the installer, it checks the embedded sha256 of every archive the installer can select, x86-64 musl included, against the built archives, and fails when one is missing or wrong. |
| Homebrew (`slopvac/homebrew-tap`) | The formula pins the sha256 of each archive. The release signs the formula as a release asset, and the formula in the pull request that the release opens on the tap has the bytes it signed: no step edits the formula between the signature and that pull request. Homebrew checks the sha256 only, so the signed formula is the link to the release key. |
| Wheel (PyPI) | Every wheel of a candidate or a stable release gets a minisign signature before the PyPI upload. The signatures are release assets. pip and uv do not check minisign, so the install docs give the command that does. The upload uses PyPI Trusted Publishing. |
| GitHub Action (`action.yml`) | The Action installs one exact version. When `version` is empty, the Action resolves the latest stable release at run time from `https://pypi.org/pypi/slopvac/json`, an address fixed in the script that no environment variable changes. It then pins that resolved version and verifies the sha256 of the wheel it installs against the hashes PyPI lists. Only wheels count: uv runs with `--only-binary :all:` and never builds a source distribution. A resolution failure stops the run, and the Action never falls back to an unpinned install. A 2.x answer ends the run with the 2.x refusal before anything installs. The hashes tie the installed bytes to PyPI's metadata, not to a signed release, so they do not replace the minisign check of the wheel row. An explicit `version` input is one exact pin that takes no hash. |

### 1.3 Offline mode and opt-outs

**2.x behavior.** The update check stops when any of these is true (`update_notice.py`, `_disabled_by_environment` and `_enabled`, and `cli.py`, `_machine_output`):

- the `CI` variable is set, with any value.
- `NO_UPDATE_NOTIFIER`, `SLOPVAC_NO_UPDATE_CHECK`, or `DO_NOT_TRACK` has a non-empty value.
- stderr is not a TTY.
- the command is `prime`, the format is not `text`, or `--out` or `--open` is present.

The environment variables above are the only switches in 2.x. Under `CI` or the other opt-outs, 2.x shows no notice either.

**3.0 requirement.** Offline mode blocks every network operation that slopvac core runs, that is, the runtime rows of section 1.2. A plugin that declares network use does not start in offline mode, but a plugin that does start is not network-sandboxed (the "Code plugins in general" row). Offline mode does not cover the installers of section 1.2.1: the shell installer, the wheel, the GitHub Action and Homebrew. They run before slopvac exists, so they are out of its scope. These switches turn it on:

| Switch | Effect |
|---|---|
| `--offline` (global flag) | Offline for this run. |
| `SLOPVAC_OFFLINE=1` | Offline for every run in the environment. |
| `offline = true` under `[network]` in `slopvac.toml` | Offline for the project. |

Offline is sticky. If any source sets it, no other source can unset it, and no flag turns it off. This departs from the layer order of the plan, where a higher layer overrides a lower one.

In offline mode:

- A command that needs the network exits 2 with the code `offline-network-needed` and the message `offline: <command> needs the network`. It does not retry or fall back.
- Plugins that the lockfile pins and that sit in the local cache load normally.
- A plugin missing from the cache exits 2 with the code `offline-plugin-missing`. The message names the plugin and the digest.
- `plugins sync` succeeds from the cache alone. It verifies digests against `.slopvac/plugins.lock` and reports each missing plugin.
- `plugins search` opens no connection and reads the index caches only. An index with no cache gets `offline-network-needed` and the run exits 2, with no results at all when no selected index has a cache ([plugin-index.md](plugin-index.md), section 9).

These opt-outs apply to the update check only:

| Switch | Effect |
|---|---|
| `NO_UPDATE_NOTIFIER`, `SLOPVAC_NO_UPDATE_CHECK`, `DO_NOT_TRACK` | Same as 2.x. |
| `update_check = false` under `[network]` | Project-level opt-out. |
| `CI` | No background check and no notice, as in 2.x. |

A development build (version `0.0.0`) starts no background check and shows no notice, because every release is newer than `0.0.0`. The silence is a property of the build, not an opt-out, so `doctor` still reports `update.checks` from the switches above ([doctor.md](doctor.md), section 2.1).

### 1.4 CI defaults

- Slopvac detects CI from the `CI` variable, as 2.x does.
- In CI the update check stays off.
- No code path prompts, in CI or anywhere else.
- In CI (`CI` or `GITHUB_ACTIONS` is set, with any value), `report consent on`, `report consent off` and `report --gh --unattended` exit 2 with `report-ci-refused` and leave the state directory untouched. `report consent show` still runs.
- `plugins sync` in CI runs from the lockfile. It fails with exit 2 when the lockfile is missing or a digest differs, and it leaves the lockfile as it found it.
- In CI, `plugins sync` also compares the `[[plugins]]` entries in the config with a lockfile that it can read, before it fetches anything. The comparison reads only the config and the lockfile, never an installed tree. Four cases fail with `lock-mismatch` and exit 2, and the lockfile stays as it was:
  - A configured plugin has no lock entry.
  - A lock entry belongs to no configured plugin and to no plugin that a configured plugin requires.
  - The `source` of a configured plugin names a different source from its lock entry. For an `oci://` source, only the registry and the repository are compared, and a tag or digest on either side is ignored, because the locked `version` and `digest` pin the content. A `git+https://` or `https://` source is compared as text. A path source is resolved against the directory of the config file that declares it, and compared with the locked path, which is relative to the project root.
  - The locked `version` of a configured plugin does not satisfy the plugin's configured `version` requirement. An entry with no requirement accepts any version.

  For a plugin that is locked only as another plugin's requirement, the comparison checks only that a configured plugin still requires it. The message lists each difference by plugin id. For a source, it says that the source differs and does not repeat the configured value (section 1.7). Outside CI, `plugins sync` does not make this comparison.
- A GitHub Action run that needs plugins runs `plugins sync` as a separate, named step. The lint step runs with `--offline`.
- When `GITHUB_ACTIONS` is set, with any value, the binary escapes each line it writes to stderr for the job log with the workflow-command escape of the Action. LF stays the record separator: each LF ends one escaped line. Within a line, `%` becomes `%25`, CR `%0D` and `::` `%3A%3A`, `##[` is neutralised, and a backslash is doubled, so a visible escape such as `\u{1b}` reads `\\u{1b}`. A CR just before an LF is dropped, and so is a CR at the end of a last record that has no LF. Bytes that are not UTF-8 show as U+FFFD. A workflow that runs the binary directly, without the Action, now gets the same escaped stderr that the Action shows. Stdout and the report files do not change.
- `SLOPVAC_STDERR_RELAYED` with a non-empty value turns that escape off, and only that escape: the binary writes raw stderr, and nothing else that depends on CI changes. The Action sets it on each binary whose stderr it relays and escapes itself. Such a binary is any binary whose `--version` does not show 3.0.0-rc.3 or later, including a build from a checkout, which shows 0.0.0. For a binary at 3.0.0-rc.3 or later, the Action leaves the variable unset and passes the stderr straight to the job log. In both cases, each line of the stderr is escaped once, with the same bytes as before. Compared with the relay of earlier releases, stderr that the binary escapes reaches the job log while the binary runs, not after it exits. It can therefore interleave with the lines of the Action in another order. A panic report is also the text of the default hook as the binary formats it.

### 1.5 Consent

Two features need consent beyond installing slopvac: issue submission and model-provider hooks.

**Issue submission.**

- `slopvac report` prints the exact title and body it would file, then exits. Filing needs `--gh --yes`.
- The body omits local paths, file names, user names, host names, repository names, and organization names. The body includes document text only when the user passes `--include-text <file>`, and the preview shows that text.
- Environment fields come from the CLI, never from environment variables, as `CONTRIBUTING.md` requires for agent reports.
- `slopvac report <category> --title TEXT --field ID=VALUE ...` builds the report from the issue form of that category. The field ids are the form ids, and a missing required field exits 2 with the code `report-incomplete`. Document text comes only from `--include-text FILE`, which reads a regular UTF-8 file of at most 256 KiB.
- Every field goes through a scrub before the preview. The scrub covers the working directory, the home directory, the user name and the host name, and path-shaped words (Unix, drive and UNC paths, and relative paths). It covers file names, and repository and organization names on GitHub, GitLab and Bitbucket URLs (the slopvac repository stays). It also covers GitHub tokens (also when a line break splits one), the value of every `Authorization` header, `Bearer`, `Basic`, `Token` and `Digest` credentials and URL user-info. Percent-escapes in a repository URL are decoded before the check, and only a URL host, a leading host or an scp-style `git@host:` counts as a forge address. Document text gets the exact-string and secret steps only, so the sample stays intact.
- `--body-file FILE` writes the previewed body to `FILE`. The name `-` is refused with `report-body-file`, because `gh` reads it as standard input; `./-` names a file. The write goes to a temporary file in the same directory and then renames over `FILE`, so a reader never sees half a body.
- `--gh` requires `--body-file` and prints the command `gh issue create -R github.com/slopvac/slopvac --title TITLE --body-file FILE`, with each word quoted for a POSIX shell. `gh` has no title-file option, so the title is a quoted argument. The host and repository are constants in the binary. No flag or config key changes them, and slopvac clears `GH_HOST` and `GH_REPO` from the environment of `gh`. A body path that is not UTF-8, or that holds a control character, cannot be printed in the command, so `--gh` exits 2 with `report-body-file`.
- `--gh --yes` runs that command after the preview. Slopvac looks up `gh` once per run, in trusted directories of `PATH` only. The rule is the one for the credential helpers (threat model N6): absolute, outside the project, and changeable only by root or the user. It skips a `gh` in any other directory, and every `gh` call of the run starts the resolved path, with `gh` as its program name. So a shim that picks its tool by that name, such as a mise shim, still runs `gh`. It starts `gh` with an argument list and no shell. It first runs `gh auth status --hostname github.com`. When no trusted directory holds `gh`, the command exits 2 with `report-gh-missing`, also when an untrusted directory holds one. When the login check fails, it exits 2 with `report-gh-not-logged-in`. When `gh issue create` fails or runs longer than 60 seconds, it exits 2 with `report-gh-failed`. `gh` uses its own login. Slopvac adds no token to its arguments or its environment, and writes none to a file or a log. Of the output of `gh`, slopvac prints only the issue URL. Offline mode makes `--gh --yes` exit 2 with `offline-network-needed` before anything is written or printed. While the configuration does not resolve, slopvac cannot tell whether offline mode is on. Then `--gh --yes` exits 2 with the code of the configuration failure, also before anything is written or printed. `--gh` alone is offline-safe.
- Without `--gh`, the command is offline-safe and prints a prefilled issue-form URL. `--open` starts the browser, except in offline mode or while the configuration does not resolve. In those cases the URL is only printed.
- The preview shows the target, the title and the body, and no labels, because `gh issue create` would not apply them. The prefilled-form path prints the labels the issue form sets (the category label and `needs-triage`). The form never sets `agent-reported`, so the command never promises it.
- `report` reads no token and no secret from the environment. The scrub works on the supplied text and on the working directory, home directory, user name and host name only.
- A control character other than a tab or a newline in the title, a field or the document sample is refused with `report-invalid` (a CRLF pair becomes a newline first). Text with an escape sequence could otherwise act on the terminal that shows the preview. The error does not echo the text.
- An unknown `--field` id is not echoed back.
- The scrub is best effort and never refuses a report. After it runs, a check over the title, each field, the document sample and the body looks for text that may still hold a credential or private data. For each hit it prints a warning on stderr that names only the field and the kind (``warning: possible credential in field `steps`: review it before posting``), never the matched text. The check looks for a GitHub token prefix (also when whitespace splits it), a long mixed letter-and-digit run and an `Authorization` line (also when folded). It looks for `Basic`, `Bearer`, `Token` or `Digest` followed by a credential, and a forge address other than `slopvac/slopvac` (after decoding escapes, ignoring a trailing dot in the host and resolving `..`). It also looks for an absolute path, and the working directory, home directory, user name and host name. It also checks the text as typed, before the scrub, because a partial scrub can leave a fragment. Placeholders such as `<token>` and ordinary prose such as `Basic authentication.` draw no warning. The warning does not stop the run, so the reader of the preview decides.
- Each hit names one kind. A field that holds more than one gets the first kind in this list:
  - `credential`: a GitHub token prefix, a long mixed letter-and-digit run, an `Authorization` line, or `Basic`, `Bearer`, `Token` or `Digest` followed by a credential.
  - `private repository`: a forge address other than `slopvac/slopvac`.
  - `private path`: an absolute path. The working directory and the home directory, written out, are absolute paths.
  - `local name`: the user name or the host name.
- A usage error for `report` (a bad category or argument) does not echo what was typed.
- The URL carries the title and every answer that fits in 7000 bytes, keyed by form id. It carries no labels, because GitHub answers 404 when the reader may not set them, and the form sets them. Checkboxes stay unticked. The preview names any field that did not fit. A title over 200 characters is refused.
- The issue forms in `.github/ISSUE_TEMPLATE` are generated from the field definitions in `crates/slopvac/src/report/fields.rs`. A test regenerates them and fails on any difference.
- `slopvac report consent on`, `off` and `show` record and print the user's answer to whether an agent may report slopvac problems. The answer is per user. It lives in `reporting.json` in the state directory, with mode 0600, which every write sets again whatever mode an existing file has, and every project and every build of slopvac reads the same record. A project can neither set it nor read it into its own config. Only `report consent on` and `off` set it, and no prompt asks for it.
  - The record is `{"schema": 1, "consent": "on" or "off", "recorded": <Unix seconds>, "unattended": [<Unix seconds>, ...]}`. It holds no title, URL, path or name. `consent on` and `consent off` set `consent` and `recorded` and keep `unattended` as it is.
  - The value is unset (no file), `on` or `off`. `show` prints the value and the time it was recorded, and prints `unset` when no file exists. `show` creates nothing.
  - Only `consent on`, `consent off` and an unattended filing write the file. They write under the exclusive lock on the guard file `reporting.json.lock`, with an atomic write.
  - `slopvac prime report` reads the record to choose its text and leaves it as it is. It shows the unattended steps only on a release candidate with the consent `on`. A record that is unset, `off` or cannot be read gives the text for a user who has not opted in.
  - A record that cannot be read is never rewritten. `report consent on|off` and `--unattended` exit 2 with `report-state-failed`. The message tells the user to check the state directory and to repair the file by hand, keeping its `unattended` list. No message tells the user to delete the record or to start it again, because that would reset the rate limit below. This includes a slot write that was rolled back: the old record was put back and nothing was filed, and the command exits 2 with `report-state-failed`. When a slot write replaced the record, and putting the old record back could not be confirmed, `--unattended` exits 2 with `report-state-unknown` and files nothing. The record may then hold earlier filings, so the message says not to remove the file. A record cannot be read when it is missing a field, does not parse, has an unknown field or schema, is over 64 KiB, or is not a regular file. `report consent show` reports the same failure with the same code.
  - In CI, `report consent on` and `off` exit 2 with `report-ci-refused` (section 1.4).
- `report <category> ... --gh --unattended` files the report without the user's approval of the exact post. It needs `--gh` and conflicts with `--include-text` (a usage error), so no document sample goes out unread. An attended `--gh --yes` is not affected by anything in this list: it neither reads nor writes the `unattended` array, and `DO_NOT_TRACK` does not stop it.
  - **Channel.** Only a release candidate files unattended: a build whose version parses as semver with a non-empty pre-release part (`3.0.0-rc.1`). A stable build, a development build (`0.0.0`), a version with build metadata only (`3.0.0+abc`) and a version that does not parse all count as stable, and `--unattended` exits 2 with `report-unattended-stable`. No flag or variable changes the channel.
  - **Order of the checks.** Before anything is written or started, `--unattended` checks these, in this order:
    1. the channel;
    2. the consent, which must be `on` (`report-consent-missing`, or `report-state-failed` for a record that cannot be read);
    3. CI (`report-ci-refused`);
    4. `DO_NOT_TRACK` with any non-empty value, `0` included, the same test as the update check (`report-do-not-track`);
    5. the configuration, which decides offline mode. A configuration that cannot be read or resolved exits 2 here with its own code. Then offline mode refuses (`offline-network-needed`), before the search and before the record is charged;
    6. the project setting `guidance.report = "off"` (`report-project-off`).

    Steps 1 to 4 read only the build, the state directory and the environment, so a broken `slopvac.toml` cannot hide their refusals. A project can turn unattended filing off and never on.
  - **Private data.** A hit of the gate (section 1.5, the scrub check) exits 2 with `report-private-data` instead of a warning. The message lists each hit by its kind and field only, in the words of the section 1.5 warning, such as ``credential in field `steps` ``. Nothing is filed.
  - **Rate limit.** At most three unattended filings in any rolling 24 hours for one state directory. The number is fixed, and no key or variable changes it. The record keeps the Unix time of each filing in `unattended`. A write drops the entries older than 24 hours. The fourth filing exits 2 with `report-rate-limited`, writes nothing and files nothing. A slot is taken just before `gh issue create`, under the guard lock, so a create that fails keeps its slot. A refusal before that point, and an open issue with the same title, take none, with one exception. When a slot write replaced the record and putting the old record back failed or could not be confirmed, the newly charged slot can remain although nothing was filed. The command then exits 2 with `report-state-unknown` (the record bullet in this section), and the user should assume the limit may already be used.
  - **Duplicate search.** Before it files, and after the rate limit check, the command runs `gh issue list -R github.com/slopvac/slopvac --state open --search '"<title>" in:title' --json number,title,url --limit 30` through the same argument-list runner and 60-second timeout as `gh issue create`. The title is quoted as one phrase, with `"` and `\` escaped, so no word of it is a search qualifier. Slopvac reads at most 64 KiB of the answer, which holds 30 issues with room to spare. An open issue whose title equals the report title after case folding and trimming exits 2 with `report-duplicate`, and its URL, which is public, is in the message. A search that fails, times out, answers with more than 64 KiB or answers with anything but the list exits 2 with `report-search-failed`, and nothing is filed. A similar issue with another title gets through: the agent judges the meaning.
- 2.x already requires the agent to get the user's approval of the exact post (`guidance.py`, the `prime report` workflow). 3.0 keeps that rule in the prime text for every filing except an unattended one, and adds the command-level guard above.

**Model-provider hooks.**

- A model provider is a plugin. It stays off until the user runs `slopvac plugins trust` for it and names it in `slopvac.toml` under `[review] provider`.
- Slopvac sends a provider only the text that the review type needs: changed claims for fact checking, the changed passages for `update`, and the whole document for `rewrite`. `slopvac review --dry-run` prints the exact payload, and the `request` that a call would send, without calling the provider.
- During `lint`, every provider stays idle.
- In offline mode no provider call happens, even for a trusted provider.
- A provider call needs a reviewer model, from `--reviewer-model` or else `[review] model`. Without one, `review` exits 2 with `review-model-missing` before the provider starts. `--dry-run` needs no model.
- The reviewer model should differ from the author model. Slopvac cannot verify this for a provider it does not control. The check compares the model names that the config and the provider report.
  - When slopvac detects the same model, before the call or from the model the provider reports, the review still runs and the plan carries a `review-model-same` notice at level `warning`.
  - A difference between the requested reviewer model and the model the provider reports adds a `review-model-reported-mismatch` notice at level `info`.
  - Neither notice changes the exit code. `review-model-unchecked` is unchanged.
  - The comparison drops a `#variant` suffix, keeps the text after the last `/`, trims the name and lower-cases it. It does not resolve aliases or model families.
  - A dry-run plan carries the pre-call `review-model-same` notice, so the user learns of it before any paid call.

### 1.6 Trust and signatures

- The plugin host refuses to load a code plugin until its content hash is trusted. A data plugin needs the same approval of its content hash before its files load, because its data changes lint results ([plugins.md](plugins.md), section 8). A hash change revokes trust.
- `slopvac plugins trust` records trust. `sync`, `update`, and flags such as `--yes` never record it.
- One exception exists, for CI: the `SLOPVAC_TRUST` environment variable. A person writes it into the CI configuration, and it names the hashes to trust. It is configuration, not a prompt, and no tool sets it on its own. Slopvac checks it when a command first needs a trust answer for a plugin. The `lint` command asks after the checks of that plugin's installed files, so a damaged install reports its own code first, such as `plugin-tampered` or `plugin-store-unreadable`. The commands `plugins status`, `plugins trust` and `review` check the variable before they read the install, so there a bad entry reports `trust-env-invalid` first. An invalid value stops only a command that needs a trust answer, with `trust-env-invalid`. A command that needs no trust answer does not check it. An example is `lint` when the config lists no plugin, and no listed plugin requires one, whose files `lint` reads. Slopvac does not check whether `CI` is set, because any process can set `CI`, so that check would protect nothing.
- OCI artifacts carry minisign signatures as manifest layers. Slopvac verifies the signature before extraction, and a missing or invalid signature makes `sync` fail with exit 2.
- Release archives verify against the release signature (`self update`).
- The binary compiles in two keys. The release key signs release archives and the revocation list, and it is the revocation root. The plugins key signs first-party plugins in the `slopvac` namespace and the first-party plugin index. The release key can revoke the plugins key ([plugins.md](plugins.md), section 10).
- The namespace `slopvac` verifies against the compiled plugins key only, and no user pin applies to it. `core` is reserved for the built-in plugin and fails closed ([plugins.md](plugins.md), section 9).
- Local folders and git commits carry no signature. A git pin names a commit, and the trust hash covers the content.

### 1.7 Logging and redaction

**2.x behavior.** Slopvac has no logging framework and no log file. Two redactions exist:

- Slopvac stages `--stdin` input in a temporary file. Every report shows the path as `<stdin>`, and the temporary directory name never reaches output (`pipeline.py`, `redact_stdin`). Tests in `packages/slopvac-lint/tests/test_cli.py` cover text, JSON, and error output.
- The update-check cache stores the check time and the latest version string.

**3.0 requirement.**

- Logging uses `tracing` and stays off until `SLOPVAC_LOG` is set. Log output goes to stderr, and no log file exists.
- Logs never contain document text, finding text, matched spans, front matter values, or terms.
- Logs record document paths relative to the project root. A path outside the root appears as `<external>/<file name>`. Stdin appears as `<stdin>` everywhere, including logs, panics, and error chains.
- Logs never contain tokens, `Authorization` headers, or URL credentials. Before it logs a URL, slopvac strips the user-info part.
- Rule IDs, plugin IDs, digests, durations, and counts may appear in logs.
- Panic and error output follow the same rules.
- `SLOPVAC_LOG=trace` lifts none of these rules.

### 1.8 Data written to disk

- Caches and state go to the per-user directories that `etcetera` reports. `SLOPVAC_CACHE_DIR` overrides the cache location, as in 2.x (`vale_cache.py`).
- Code that needs to serialize writers takes an exclusive lock through standard-library file locking, on a separate guard file next to the data. It does not lock the data file. A lock is separate from the write.
- An atomic write replaces a file through a new temporary file in the same directory. Slopvac syncs that file to disk, checks that it is still the file it created, renames it over the target, and then syncs the directory. The write itself takes no lock.
- Slopvac writes only to the per-user cache, data and state directories, the project's `.slopvac/` directory, and paths the user names. The data directory holds the plugin store. The state directory holds the trust store, the provenance record of locked plugins (plugins.md, section 7), the reporting record, the revocation list cache `revocations.json`, and its rollback floor `revocations.floor`, which slopvac reads with a 4 KiB cap. For example, `slopvac migrate` keeps its backup of the files it changes in `.slopvac/migrate-backup/<UTC timestamp>/` inside the project. Its record of that backup stays in the per-user cache.
- A written path that the user names (`slopvac reference --write <path>`, `slopvac lint --out <path>` and `slopvac init --path <path>`) follows a symbolic link in the working directory and in the directories above it. Below the working directory, it refuses a link in any directory of the path and a link at the file itself. For a path outside the working directory, it follows links in the directories and refuses only a link at the file. Slopvac decides whether a directory lies below the working directory by the identity of the directory, not by how the path spells it. Spelling the working directory in another case on a case-insensitive file system therefore changes nothing. The path resolves one component at a time, so `..` after a link leaves the link's target. A path through a directory that does not exist names no file for `--check`. A later `..` that leads back to an existing directory does not change this. `--check` reports such a path as stale at line 1 and exits 1. It looks up nothing after the missing directory and reads no file. `--write` applies a `..` after such a directory to the names alone. Otherwise `--check` reads the file that `--write` writes. A refused write exits 2 with `output-failed` and leaves the target unchanged.
- In a standalone HTML file, findings carry no fix. `--fix` leaves the file unchanged, and no report format or language server code action has an edit for it. When a finding in the file would otherwise carry a fix, `--fix` reports one `fix-html-unavailable` notice at level `info` for the file. Every machine format except `github` carries the notice with its code, its level and its path (SARIF in the message text), as [lint-report.md](lint-report.md#root-notices-in-other-formats) maps them. The `github` format prints findings only, apart from `extract-unsupported` notices, so it leaves this notice out. The notice does not change the exit code.
- The engine drops the fix of a finding when a replacement holds a character that `slopvac-sanitize` treats as unsafe, other than a newline or a tab. The finding still reports, without its fix. So `--fix`, the code actions of the language server and the fix fields of the JSON, SARIF and rdjsonl reports do not offer that text.

### 1.9 Input size caps

**3.0 requirement.** Every entry point that reads text enforces a size cap before it hands the text to a parser, an index or a matcher. An input over its cap is refused whole, and its text never reaches a parser. The run is incomplete and exits 2, and the error or notice carries the stable code from the table.

The span crates index text with 32-bit offsets and size their structures from its length, and they do not cap their input. Their documentation states the 64 MiB limit as a rule for callers. Memory per read stays bounded by the cap plus one byte, because the reader stops at the cap.

| Entry point | Cap | Code | Why this value |
|---|---|---|---|
| Document: CLI file lint, `validate` documents, `cases --coverage` corpus files, `fix` | 64 MiB | `document-too-large` | The largest size every span crate accepts. A real document is a few hundred KiB. |
| Document from stdin | 64 MiB | `document-too-large` | Same as a file. |
| Document in the language server (`didOpen`, `didChange`), per document | 64 MiB of decoded text | `document-too-large` | Same as a file. The cap counts the UTF-8 bytes of the `text` value after JSON decoding. The server drops the document and publishes the notice instead of findings, and the session goes on: a later `didOpen` or full-text `didChange` under the cap lints again. The server advertises full sync only, so a `didChange` event that carries a `range` is refused with the `lsp-change-ranged` notice. The server drops the document and lints nothing until the client sends the whole text again. |
| Language server frame (`Content-Length`), per message | 65 MiB of encoded JSON (64 MiB plus 1 MiB for the envelope) | `lsp-io-failed` while the session runs; `lsp-protocol-error` before `initialized` and while the server awaits `exit` after `shutdown` | The reader refuses a claim over the cap from the header, before it allocates or reads a body byte, so no handler sees the message and no `document-too-large` notice is published. The refusal is terminal: the connection closes and the server exits with the error kind only. The envelope room lets a `didOpen` or `didChange` of a document just over the 64 MiB document cap arrive and get its notice. JSON escaping can grow a document's encoding past 65 MiB while its decoded text stays at or under 64 MiB, for example text with many quotes, backslashes or control characters. Such a message ends the session the same way. |
| Language server message body, separators and container openings outside strings | 1,048,576 | `lsp-io-failed` while the session runs; `lsp-protocol-error` before `initialized` and while the server awaits `exit` after `shutdown` | This limit caps a count of structural values, and the frame limit caps the bytes. A body of tiny array elements decodes to about 70 bytes per counted byte, so the 65 MiB frame limit alone allows about 2 GiB. String contents are exempt from this count but not from the frame limit, which caps the whole encoded body, envelope and escaping included, at 65 MiB. A real message holds a few hundred counted bytes. The server stops with the error kind only. |
| Document read for `migrate` | 64 MiB | `document-too-large` | Same as a file. |
| Changed file read for `--diff` scoping | 64 MiB | `document-too-large` | Uses the same constant as the lint read. |
| Document read for `claims` (original and revised), per input | 64 MiB | `document-too-large` | Same as a file. |
| Config file (`slopvac.toml`, each `extends` file, a config that a plugin provides, a 2.x config read by `migrate`) | 1 MiB | `config-too-large` | A real config is under 10 KiB. The shipped data files stay under 32 KiB. |
| Rule or category file in a plugin | 2 MiB | `rules-file-too-large` | The largest shipped rule file is about 130 KiB. 2 MiB leaves more than a tenfold margin. |
| Installed tree of one data plugin, which the synced-plugin load in `slopvac-plugin-loader` hashes and keeps in memory. `lint` runs that load. | 32 MiB | `plugin-too-large` | The load hashes every file of the tree and keeps its bytes, so the plugin is parsed from the bytes the hash covers. The value is the same as the `plugin-bytes` budget, but that budget counts only the files the loader resolves. This cap covers every file in the tree before any is parsed, so it has its own code. |
| Manifest (`slopvac-plugin.toml`) of one code plugin, which `plugins sync`, `plugins status`, `plugins list` and `plugins trust` keep while they hash the tree | 1 MiB | `sync-failed` in `plugins sync`, `plugins status` and `plugins list`; `plugins-trust-inputs-failed` in `plugins trust`, with `plugin-too-large` in the debug event | The hash pass streams the tree and keeps only the manifest, which is then parsed from the bytes the hash covers. A real manifest is a few KiB. The walk over the tree is bounded by the extraction tree budget of 256 MiB. An in-place directory tree over that budget is `sync-failed` in `plugins sync`, `plugins status` and `plugins list`, and `plugin-store-unreadable` in `plugins trust`. A tree in the store that is over that budget is treated as tampered, because it passed the same budget when sync stored it, so it changed afterwards. For a Git tree, offline `plugins sync` evicts it and reports `cache-tampered`, and online it repairs the tree by fetching it again. For an archive, sync first acquires the archive blob: offline with no cached blob it reports `offline-plugin-missing` and evicts nothing. Once the blob is acquired, offline `plugins sync` evicts the tree and reports `cache-tampered`, and online it extracts the tree again from the cached blob without a new fetch. `plugins status` and `plugins list` report `sync-failed` for it. `plugins trust` reports `plugin-store-unreadable` when it reaches the tree walk and the tree is over the budget. Take an archive, or a path source that is a file in the project, whose cached blob is missing. For it, `plugins trust` cannot derive the expected tree hash, so it treats the plugin as not installed and reports `plugins-trust-inputs-failed` before any tree walk. |
| Authored pattern in a rule, category or tagger file of a plugin | 8,192 bytes | `rules-pattern-too-long` (rules and categories), `tagger-pattern-too-long` (taggers). A tagger pattern over the cap is refused the same way as a rule pattern. | 8,192 leaves room for the longest shipped pattern (`ste-procedural.condition-after-command`) to grow while a padded or generated list is still refused, and compile cost grows with length (threat model X3). Generated and locale-built patterns keep the 64 KiB compile limit. |
| `provides` glob in a plugin manifest | 512 bytes, at most 8 levels of `{` or `[` nesting and at most 256 commas. The regex that the glob compiles to has a nest limit of 32 and a size limit of 1 MiB. | `plugin-glob-too-complex`, for a glob over any of these limits or one whose regex fails to build | A real glob is a few dozen bytes. The input caps turn away a glob over the length, nesting or comma limit, and the regex limits bound the matcher itself. The bracket pair `{]` hides nesting from a scan of the glob, so the build limits are the check that holds (threat model X3). |
| Style file | 1 MiB | `style-too-large` | The built-in styles are a few KiB. |
| House-style detection read (`.vale.ini`, `STYLE.md`, `_STYLE.md`, `CONTRIBUTING.md`) | 1 MiB | `style-detect-file-too-large` | A real style note is a few KiB. Detection skips a larger file and does not fail. `slopvac init` reports the skipped file as an info notice with this code, naming the file by its root-relative label. |
| Terms file | 1 MiB | `terms-file-too-large` | The built-in terms file is about 30 KiB. |
| Files read by one `terms suggest` run, all together | 128 MiB (two documents at the document cap) | `terms-suggest-inputs-too-large` | A directory operand can reach a whole checkout, and the run keeps the text of every file it reads. Each file still has the 64 MiB document cap. The run stops before it writes any term. |
| Reporting record (`reporting.json`) | 64 KiB | `report-state-failed` | A real record is a few hundred bytes, and holds one timestamp for each unattended filing. A larger file is damaged, and the command leaves it as it is. |
| Key file for `plugins pin --key` | 4 KiB | `key-invalid` | A `minisign.pub` file is two lines of under 200 bytes. |
| Rotation statement for `plugins rotate --statement` | 4 KiB | `rotation-invalid` | The rotation format caps the statement at 4 KiB (threat-model.md, section 5.3). |
| Signature file for `plugins rotate --old-signature` and `--new-signature` | 4 KiB | `rotation-invalid` | A `.minisig` file is a few hundred bytes. The OCI signature layer has the same cap. |
| Lockfile (`.slopvac/plugins.lock`) | 1 MiB | `update-failed` | A real lockfile holds a few hundred bytes for each plugin. The reader checks the size before it parses TOML. `plugins update` reports `update-failed`, and `slopvac doctor` reports the lockfile as `unreadable`. The lockfile has no code of its own. It also holds at most 1,000 plugins and 256 `requires` entries for each plugin, and a `slopvac_api` from 1 to 4294967295. An entry whose canonical text would pass the cap is refused when the lockfile is built. |

A per-file cap does not bound the work of many files, or of a long list in one file. Aggregate budgets bound it, and the same error rules apply: the input is refused whole, the run is incomplete and exits 2.

Each refusal carries three keys. `data.budget` is the name of the budget that tripped, and `data.limit` is the limit in the unit below. `data.path` is the config file, plugin directory or document at which it tripped, relative to the root, or `<external>/<file name>` outside it. For `rule-entries`, `data.path` is the rule file. The list of `data.budget` values can grow. A message names only that path and the limit.

When `slopvac claims` refuses a text over a context budget, `data.path` names the input that tripped it, the original or the revised file, shown by the same rule. A comparison that passes the alignment work budget has no single input to blame, so its `data.path` is the revised file. With the default `--format json` the output is then the refusal envelope that `lint --format json` writes (schema version 3, no documents, one notice), not the success report of `claims`, and the exit code is 2. With `--format text` only the error line on stderr is written.

| Entry point | Budget (`data.budget`) | Limit | Unit | Code | Why this value |
|---|---|---|---|---|---|
| `extends` nesting, from the nearest config down | `extends-depth` | 32 | levels | `config-budget-exceeded` | A real chain is two or three levels. |
| `extends` graph, files applied | `extends-files` | 256 | files | `config-budget-exceeded` | A real graph has fewer than ten files. A file that more than one file extends counts once for each time it applies, because it applies each time. |
| `extends` graph, bytes read | `extends-bytes` | 8 MiB | bytes | `config-budget-exceeded` | A real graph is under 100 KiB. Eight files at the 1 MiB cap fit. |
| `extends` graph, bytes of config applied | `extends-applied-bytes` | 64 MiB | bytes | `config-budget-exceeded` | A real graph applies under 100 KiB. A file that more than one file extends counts its size once for each time it applies, so 64 MiB stops a small graph from repeating a large file hundreds of times. |
| Plugin directory, rule and category files | `plugin-files` | 256 | files | `rules-budget-exceeded` | The built-in core has 23 files. |
| Plugin directory, entries of any kind | `plugin-entries` | 1024 | entries | `rules-budget-exceeded` | Bounds directory scanning before the loader resolves any file. |
| Plugin directory, bytes read, manifest included | `plugin-bytes` | 32 MiB | bytes | `rules-budget-exceeded` | The built-in core is about 450 KiB. |
| Loaded plugins, bytes read in one run, manifests included | `plugin-run-bytes` | 128 MiB | bytes | `rules-budget-exceeded` | Four plugins at the 32 MiB per-plugin cap fit. The built-in core is about 450 KiB. The cap bounds the total that one run reads and compiles, however many plugins it loads (threat model X3). |
| Loaded plugins, rules in one run | `plugin-run-rules` | 20,000 | rules | `rules-budget-exceeded` | The built-in core ships 233 rules, so 20,000 is a margin of about eighty-six. The cap bounds the compile and match work of one run, however many plugins it loads (threat model X3). |
| Loaded plugins, compiled pattern bytes in one run | `plugin-run-pattern-bytes` | 64 MiB | bytes | `rules-budget-exceeded` | The size is what PCRE2 reports for each compiled pattern. A pattern reserves its source bytes before it compiles and is charged its compiled size after, so loading stops before the next compile once the budget is crossed. The built-in core uses under a tenth of it. The 8,192-byte authored-pattern cap, the 64 KiB compile limit for generated and locale-built patterns and the `rule-entries` cap of 4096 entries for each rule bound each compile. This cap therefore bounds the total compile work and memory of one run (threat model X3). |
| Context tags on one document | tags | 1 per 64 bytes of the document, plus 65,536 | tags | context-budget-exceeded | At the 64 MiB document cap, the limit is about 1.1 million tags, an index of about 200 MiB. The densest measured prose holds about 1 tag per 44 bytes, so a document that dense and larger than about 9.5 MB is refused. The cap stops a document made of many short sentences from building an index of gigabytes. |
| Sentences in one document | sentences | 1 per 8 bytes of the document, plus 65,536 | sentences | context-budget-exceeded | The split of the prose, a composite text and any code block a tagger reads share one count, which stops at the limit before it builds the next record. A paragraph of one-word sentences, such as `Go.`, holds one for every 4 bytes and is refused once it passes the limit. The operations that split sentences (`lint`, `fix` and `claims`) refuse such a document; `genre` chooses a genre without splitting, so it does not. |
| Alignment work in one `claims` comparison | `claims-alignment-work` | 32 per segment of the original and the revision together, plus 16,000,000 | steps | `context-budget-exceeded` | `slopvac claims` pairs identical segments by lookup and scores only the pairs that share a word. A step is one byte of a word that is interned, or one visit of a segment in a word's list (repeated visits of the same pair included). A step is also one term of the revised vector in a cosine, plus one for the pair. Each sort is charged `n` steps for its `n` elements before it runs, with no log factor. The search of the revision for the literals of the unaligned sentences is in the same count. Each match is a step, and the literals and the revision are lowercased. A lowercased literal whose byte length exceeds that of the lowercased revision is dropped as not found before the search is built, and building the search is charged first. The charge covers the distinct, nonempty lowercased literals that remain, the kept literals. It is a conservative upper bound on the construction cost, not the exact cost. The bound is the bytes of the kept literals plus, for a literal of `n` bytes, the sum of `min(d, P, L)` for `d` from 1 to `n`. Here `P` is the number of kept literals and `L` the number of distinct lengths among them. The count is made before each step, so the comparison stops at the limit before it takes the next step or keeps the next record. A record of a scored pair takes 24 bytes and costs at least two steps, and a list that grows by doubling holds at most twice its length. The records therefore take at most 24 bytes for each step of the limit, about 400 MB at the floor. The floor leaves room for dense real documents: five hundred sentences of ten words on each side that all share a word take about five and a half million steps. The same text twice never refuses, because identical segments cost no step. `data.path` names the revised file. |
| Table cells in one document | table-cells | 1 per 4 bytes of the document, plus 65,536 | cells | context-budget-exceeded | A table cell is split into sentences like any other block, and a sentence never crosses a cell boundary. A cell is charged here before it is split. Its first sentence costs nothing more, and each further sentence is charged to `sentences`, so this divisor is looser than the one for sentences. This holds for Markdown, MDX and reStructuredText tables. Standalone HTML is outside that promise: `lint` joins the text of a source line into one paragraph before it splits, so a sentence can cross adjacent HTML cells. A table of cells of one character holds one for every 2 bytes and is refused. A table in the repository's own docs holds one for every 30 bytes. |
| Context lookups on one document | tag-lookups | 8 per byte of the document, plus 16,384 | looks | context-budget-exceeded | A document with a few tags on a few cells looks at a few tags for each match. Tags that sit on the same lines of a wrapped cell count as one look, whatever their kinds. A context gate costs no more than a fixed number of looks however many kinds it names. The limit bounds the looks of tags that sit on different lines of one cell, with rules that match across those lines. |
| Rule, tokens or substitutions listed | `rule-entries` | 4096 | entries | `rules-budget-exceeded` | The longest shipped list has 112 entries. 4096 is a margin of more than thirty. The loader checks it before it compiles the matcher. |
| Config file, `[[genres]]` and `[[overrides]]` blocks together | `file-blocks` | 256 | blocks | `config-budget-exceeded` | A real config has fewer than ten. Each block compiles a glob matcher, and the 1 MiB file cap alone allows tens of thousands. The loader checks it before the schema check. |
| Configs whose plugins one run loads | `plugin-sets` | 32 | configs | `config-budget-exceeded` | In a data-plugin run each config that lists plugins loads its own set (config.md, section 1.3.5). Each further set adds one checked load: measured at about 60 ms and 2 MiB of peak memory per set on a 64-core host, so 32 sets take about 2 s and 82 MiB. The inputs of a later config are incomplete, and `data.path` names the config of the first input left out. |
| Code plugins whose `lint` hooks one config routes | `plugin-hosts` | 8 | plugins | `config-budget-exceeded` | Each routed code plugin is its own process for the run. The limit is provisional until a measurement sets it before 3.0.0. It is checked from the config, before any lock, manifest or install is read, by the commands that call hooks. `lint --explain-config` is one, because it can start a mapped extractor. `rules` and `inspect` start no plugin and do not check it. A plugin that only the selected reporter reaches does not count, because its process starts at delivery. `data.path` names the config. |
| Config, extra indexes | `index-extra` | 16 | indexes | `config-budget-exceeded` | A real project lists one or two. Each entry is one more host that `plugins search` contacts. The default index does not count. The loader checks it per file before the schema check, the duplicate-name check and any fetch, so it also holds for every file in an `extends` chain. |

How the budgets apply:

- A config file that more than one file extends is read and parsed once. The loader shares that parsed copy between its applications, so the order of settings and their provenance do not change.
- The `extends` counters differ on purpose. Files applied counts every application, and so bounds the merge work. Bytes read counts each read once, and so bounds the I/O. Bytes applied counts every application by size, and so bounds the settings the result holds.
- An extended file whose ancestor is still waiting to apply counts against the file budget. The loader checks the depth of a reused subtree at each place it applies again, and checks every budget before it adds an application.
- An `extends` cycle is not a budget. It keeps `config-extends-cycle`, and the loader checks for a cycle before it checks the depth.
- A rule file reached by more than one name, such as a symlink, loads once under the first name in file-name order, and the file budget counts it once.
- The plugin loader reads and compiles one file at a time.
- JIT code has its own budget of 128 MiB, apart from `plugin-run-pattern-bytes`, which counts only the size PCRE2 reports without JIT code. It sums the JIT code of the rule patterns that one load compiles, core patterns included, as PCRE2 reports it for each pattern. The run counts it again when it registers the loaded packs. A pattern whose JIT code would cross it compiles again for the interpreter, so this budget never refuses a plugin and has no `data.budget` name. Only commands that match text compile plugin patterns for the JIT (threat model X3).
- The run budgets (`plugin-run-bytes`, `plugin-run-rules`, `plugin-run-pattern-bytes`) sum over every loaded plugin, and the built-in core plugin counts toward them. The byte budgets (`plugin-bytes`, `plugin-run-bytes`) count each plugin's manifest like any other file it supplies. The per-plugin budgets still apply to each plugin on its own.
- Duplicate checks on lists (unique tokens, unique substitution keys, blocks with the same `files`) use hash lookups, so their cost grows linearly with the list and a long list of distinct items is not a quadratic cost.

Code changes that touch a cap record the new value here in the same change. The reader constants live in `slopvac-fs` (`MAX_DOCUMENT_BYTES`), `slopvac-config` (`MAX_CONFIG_BYTES`), `slopvac-rules` (`MAX_RULE_FILE_BYTES`), `slopvac-styles` (`MAX_STYLE_BYTES`, plus a private cap in house-style detection), `slopvac-plugins` (`MAX_LOCK_BYTES`) and `slopvac-plugin-loader` (`MAX_RUN_BYTES`, `MAX_RUN_RULES`, `MAX_RUN_PATTERN_BYTES`, `MAX_RUN_JIT_BYTES`, `GLOB_MAX_BYTES`, `GLOB_MAX_DEPTH`, `GLOB_MAX_ALTERNATIVES`; the regex limits are private).

The CLI file and stdin reads enforce their cap and report `document-too-large` with exit 2. The language server and `migrate` document reads, and the `migrate` config read, enforce theirs in a later change. The synced-plugin run budgets, the `provides` glob limits and the manifest byte accounting take effect with the synced-plugin loader. Every other row is enforced. A `fix` refusal for an oversized file carries the code through `Refusal::code`, and a `--diff` scoping read fails with `DiffError::FileTooLarge`. The `lint` command passes `--fix` to the engine, which reports an oversized file with `document-too-large` through `Refusal::code`. `lint --diff-base` and `lint --diff-working-tree` pass the changed-line scope to the engine, and report an oversized changed file with `document-too-large` too. The scoping read has the same cap as the ordinary read, so the ordinary read of a changed file refuses it first.

A capped file read opens the file without blocking and accepts only a regular file. A FIFO, device, socket or directory at the path is refused at once, so a repository entry cannot hang a run. The refusal reports through the entry point's existing read-failure error, such as `input-unreadable` for a document, and not through a new code. Stdin is the exception: it reads a pipe by design.

With `--diff-base` or `--diff-working-tree`, `lint` checks only the targets that have at least one changed line. It leaves out every other target without a notice and before it reads the file, as 2.x did, so an unchanged file over the cap raises no refusal. A target outside the git work tree has no changed line, so it is left out the same way. A run with no target left reports no documents and exits 0. The report keeps only the findings on changed lines, and the score and the gate count only those. A finding without a source range, such as a document metric, is dropped. `--fix` writes only the edits whose every line is changed. With `--fix` and `--diff-base` together, `lint` refuses the run with `diff-scope-failed` when a file in the base scope has uncommitted changes, staged or not, before it reads or writes any file. It refuses the same way, before it reads or writes any file, when a file in the base scope has an index entry marked assume-unchanged or skip-worktree. These index flags can hide unstaged edits from git. The message says that you must clear the flag, with `git update-index --no-assume-unchanged <path>` or `--no-skip-worktree <path>`, before you retry base-scoped fixing. The check reads the index without sparse-checkout interpretation, so a skip-worktree entry whose file is present on disk is still refused. The base scope names the lines of the committed file and the fixer edits the file on disk, so an uncommitted edit could move a changed line under a fix meant for another. The message names the file and says to commit the changes or to use `--diff-working-tree`, which compares the file on disk. Without `--fix`, a target with uncommitted changes under `--diff-base` is scoped by the line numbers of the committed file, as in 2.x. An untracked file under `--diff-working-tree` is a whole-file change, and a binary container is checked whole; the findings of a container that carry no source range are kept, where a text document drops them. A target is looked up by the path that discovery resolved, so a named symlink gets the changed lines of the file it points to. When the lookup finds that the changed path is a symlink or no longer a regular file, `lint` skips the target with `input-unreadable`, and the run exits 2.

Every read in the following table reports a refusal as one of the kinds listed. Each such refusal exits 2. The advisory house-style detection read is the exception: it skips a file it cannot read and does not fail (see its row in the cap table).

| Input kind | Over the cap | Every other refusal |
|---|---|---|
| Document | `document-too-large` | `input-unreadable`, or `input-not-utf8` when the bytes are not UTF-8 |
| Config file | `config-too-large` | `config-io` |
| Rule or category file | `rules-file-too-large` | No dedicated code yet. |
| Style file | `style-too-large` | No dedicated code yet. |
| Terms file | `terms-file-too-large` | `terms-io` |

An `extends` entry whose target does not exist, or that names a plugin that lacks a config file, reports `config-extends-missing`. Any other read refusal of an extends file that is not a size-cap refusal reports `config-io`.

The refusal kinds are `unsafe-path`, `not-found`, `symlink`, `not-regular`, `multiply-linked`, `io`, `not-utf8` and `too-large`. The list can grow in a later 3.x release.

Reserved for a later 3.x release, and not emitted yet: the codes `rules-file-unreadable` and `style-unreadable` for the cells above with no dedicated code, and `terms-file-unreadable` as a possible later name for `terms-io`. Also reserved is a `data.reason` key on every refusal that carries the kind as one of the strings above. Until they are emitted, consumers branch on the codes in the table.

Output and protocol caps are separate and already hold: plugin frames 16 MiB, reStructuredText converter output 16 MiB, and fixer edits 1 MiB.

### 1.10 Registry credentials

**3.0 requirement.** Slopvac does not discover registry logins from the project's configuration. It reads them from the user's environment and home directory, and from the credential files that environment variables select, such as `REGISTRY_AUTH_FILE`. It does not exclude a project path from those files. A credential helper is the exception: slopvac starts one only from a trusted directory outside the project. Three environment variables supply a login to any registry, and a pair of per-registry variables supplies one for a single registry:

| Variable | Use | Sent to |
|---|---|---|
| `SLOPVAC_OCI_TOKEN_<key>`, with an optional `SLOPVAC_OCI_USER_<key>` | A token for one registry. Slopvac sends it with the username in `SLOPVAC_OCI_USER_<key>`, or with `slopvac` when that variable is unset. Slopvac ignores a `SLOPVAC_OCI_USER_<key>` that has no token, and shows no notice. | The registry that `<key>` names, and its token realm when the realm is on the registry's own origin or on the fixed list below. Slopvac uses the variables for no other registry. |
| `SLOPVAC_OCI_USER` and `SLOPVAC_OCI_TOKEN` | A username and a token. Both must be set, and a lone one is ignored. | The registry that the request goes to, and the token endpoint that the client accepts for it: the registry's own origin, or Docker Hub's `auth.docker.io`. |
| `GITHUB_TOKEN` | A token for `ghcr.io`, sent with the username `slopvac`. | `ghcr.io` only, including its token endpoint on `ghcr.io`. For every other registry the token is not used. |

The `<key>` comes from the registry host, with its port if it has one. Lowercase the host. Write each `.` as `_`, each `-` as `__`, and the `:` before the port as `___`. The name matches exactly, so `SLOPVAC_OCI_TOKEN_REGISTRY_EXAMPLE_COM` does not apply to `registry.example.com`. For example:

- `registry.example.com` gives `SLOPVAC_OCI_TOKEN_registry_example_com`.
- `my-registry.example:5000` gives `SLOPVAC_OCI_TOKEN_my__registry_example___5000`.

The mapping covers a host whose labels are not empty and do not start or end with `-`. A port must be a number from 1 to 65535. Slopvac refuses a reference with a port outside that range before it sends a request.

Under those rules, two registries never share a key: a single `_` is a dot, an even run is hyphens, and a run of three is the port. For any other registry name, slopvac skips the per-registry step and goes on to step 2 of the order below. The registry name must first pass the check that guards credential helpers (letters, digits, `.`, `-` and `:`). `registry_env_key` in `crates/slopvac-plugins/src/oci/auth.rs` builds the key. An empty value counts as unset.

A registry's token realm must be on the registry's own origin (scheme, host and port). One fixed list allows another origin: for `registry-1.docker.io` and `docker.io`, the realm may be on `https://auth.docker.io`, Docker Hub's token service. The list lives in `TOKEN_SERVICES` in `crates/slopvac-plugins/src/oci/client.rs`. Slopvac refuses any other realm with `RealmRejected`, before it looks up a login, so no login of any kind reaches it. A per-registry login for Docker Hub therefore goes to `auth.docker.io`. For any other registry, the unit tests in `client.rs` check that the per-registry login is refused at `auth.docker.io` and at a realm on another origin.

The order, with the first match winning:

1. `SLOPVAC_OCI_TOKEN_<key>` for the registry, with `SLOPVAC_OCI_USER_<key>` or the username `slopvac`.
2. `SLOPVAC_OCI_USER` with `SLOPVAC_OCI_TOKEN`.
3. `GITHUB_TOKEN`, for `ghcr.io`.
4. A static `auths` login in the Docker config (`$DOCKER_CONFIG/config.json`, else `~/.docker/config.json`).
5. A static `auths` login in the first of these container auth files that exists: `$REGISTRY_AUTH_FILE`, `$XDG_RUNTIME_DIR/containers/auth.json`, then `$XDG_CONFIG_HOME/containers/auth.json`, which is `~/.config/containers/auth.json` when `XDG_CONFIG_HOME` is unset. Slopvac reads only that one file.
6. The credential helper that the Docker config names, found only in trusted directories (section 3.5, `credential-helper-untrusted`).
7. No login.

The default plugin index artifact and its revocation list are public, and a signature, not the registry, vouches for each. Every command that reads them (`plugins search` and `plugins add`) fetches each one with the order above first, as every other OCI operation does. Only if the registry denies the token request that carries that login (HTTP 401 or 403), the command retries the same request once without a login. If the anonymous retry also fails, the command reports the original failure. The command retries after no network error, no 5xx status and no signature failure, and the signature check stays the trust boundary. An extra OCI index keeps using the login only, with no retry, and an HTTPS extra index is a plain download that sends no OCI credentials.

Section 1.7 keeps the values out of logs and errors. The `Debug` form of a credential prints `<redacted>` for the secret. The order comes from `crates/slopvac-plugins/src/oci/auth.rs`.

## 2. Accessibility

### 2.1 Plain and no-color output

**2.x behavior.**

- Text output goes through a `rich` console. Rich drops styling when stdout is not a terminal, so piped output carries no escape codes (`cli.py`, `_console`). `test_cli.py` tests this.
- `lint --no-color` removes color codes. A test checks that no color code appears. In a forced terminal, bold and italic codes remain, and no test covers that.
- JSON, SARIF, and GitHub annotations contain no terminal escape codes.
- 2.x ignores the `NO_COLOR` variable. `_console` passes `no_color=False`, which overrides the variable that `rich` would read. The 2.x line ends at release 2.18.1, so the defect stays in 2.x.

**3.0 requirement.** Slopvac resolves color once, in this order:

1. `--color never|always|auto` (default `auto`) wins when given.
2. A non-empty `NO_COLOR` means `never`.
3. A non-empty `CLICOLOR_FORCE` or `FORCE_COLOR` means `always`.
4. Otherwise, color is on if stdout is a terminal and `TERM` is not `dumb`.

`--no-color` stays as an alias for `--color never`.

Color styles only the `pretty` and `full` formats of `lint` (section 2.2). The `text` format and the machine-readable formats carry no terminal escape code, whatever the color setting.

When color is `never`, output also drops bold, italic, underline, and cursor controls. Tables use ASCII borders when `TERM=dumb` or when the locale is not UTF-8.

### 2.2 Text that does not depend on sight

- Words carry every signal, and color only reinforces them. Every severity, verdict, and status appears as a word.
  - 2.x text output prints `PASS`, `FAIL`, and `UNCHECKED` (`pipeline.py`).
  - 2.x HTML prints `PASS`, `FAIL`, the severity word of each finding, and a heading that counts the checks that did not run (`html.py`).
- `lint` picks its format in this order:
  1. The format that `--format` or a format shorthand names. A shorthand is `--json`, `--sarif`, `--github`, `--rdjsonl`, `--codeclimate`, `--junit`, `--checkstyle`, `--markdown` or `--html`, an alias for `--format` with that value. `text`, `pretty` and `full` have none. A second shorthand, or a shorthand beside `--format`, is a usage error (exit 2). `--open` takes `--html` and refuses every other shorthand, as it refuses `--format json`.
  2. `html`, when the command has `--out` or `--open` and step 1 named no format. So `--json --out r.json` writes JSON.
  3. `pretty`, when stdout is a terminal.
  4. `text` otherwise.

  Color takes no part in the choice, so `--color always` on a pipe still prints `text`.
- In `text`, each finding prints on its own line: `path:line:column severity rule-id message`. A screen reader reads the location first. `text` is the piped default and what `--format text` prints, on a terminal or not. It adds no padding and no color.
- `pretty` prints one header per document, which can wrap. The header holds:
  - the path
  - the number of findings
  - the verdict
  - the score

  A row for each finding follows in the form `line:column severity message rule-id`, so the location still comes first.
- `full` is `pretty` with the source line of each finding quoted under a caret that marks the matched span. A finding prints as the severity word, the message and the rule ID, the location as `path:line:column`, and the line. Only `--format full` selects it, and a terminal still defaults to `pretty`. A finding with no span, a document with no source text and a document in a binary host print as the `pretty` row, with no snippet. So do the checks that did not run, the gate reasons and the notices. The quoted line is sanitized like any other output, so a control byte shows as `\u{..}`, and the caret stays under the span. A finding whose line has a character the snippet renderer measures differently, or whose origin, source or caret line would be wider than the terminal, is shown as a `pretty` row. The title line (severity word, rule ID and message) wraps to the width like a `pretty` message and never forces that fallback. The width applies when `pretty` would lay out to it. The renderer cuts nothing from a snippet. Findings with no snippet that follow each other share one table, as in `pretty`.
- Text output has no spinners, progress bars, or animation. Progress goes to stderr. It appears only if stderr is a terminal and color is not `never`.
- Symbols and emoji carry no meaning. Box-drawing characters are decoration, and each table row also reads in order as plain words.
- `pretty` pads its rows into columns only when stdout is a terminal or color is on. It then lays its output out to the width in `COLUMNS`, or to the width of the terminal, or to 80 columns. A long message wraps inside its column. When the other columns leave the message fewer than 20 columns, each finding stacks instead. Its location and severity come first, then its message, then its rule ID, each starting on a new line. Other long lines wrap too, and a word longer than a line breaks into pieces. When color is `never` and stdout is not a terminal, or when that width is under 20 columns, the renderer adds no alignment padding and inserts no hard line breaks into messages. Each `pretty` row is then its fields joined by one space.

### 2.3 Accessible HTML report

**2.x behavior** (`html.py`):

- The page sets `lang="en"`, has a `<title>`, and puts content in `<main>`.
- Tables use `<th>` header cells. File details use `<details>` and `<summary>`.
- The verdict and the severity of each finding appear as text.
- The stylesheet respects `prefers-color-scheme`. Computed from the stylesheet variables with the WCAG relative-luminance formula, the status and muted text colors reach at least 4.87:1 against their panel in the light scheme. In the dark scheme they reach at least 5.26:1.
- The `_e` function escapes text from user content or findings: paths, notes, messages, rule IDs, replacements, the timestamp, and the version. The verdict and band words come from constants, and the statistics are numbers, so nothing escapes them.

**3.0 requirement.** The 3.0 report keeps those properties and adds:

- `scope="col"` or `scope="row"` on table headers, and a `<caption>` on each table.
- One `<h1>`, and headings that skip no level.
- A "Skip to findings" link as the first focusable element.
- Visible keyboard focus on every interactive element, with at least 3:1 contrast.
- A `prefers-reduced-motion` media query. The report has no animation.
- Contrast of at least 4.5:1 for body text and 3:1 for large text and UI borders, in both schemes.
- No JavaScript and no remote resources (fonts, scripts, or images).

An automated checker (axe-core) finds only part of the WCAG 2.2 AA failures. The release checklist adds a manual keyboard and screen-reader pass.

### 2.4 Language

- 3.0 messages, rule explanations, and generated pages are English only.
- Message text is not an interface. Consumers branch on rule IDs, error codes, and exit codes (section 3.5).
- The HTML report sets `lang="en"`.

## 3. API lifecycle

### 3.1 Versioned surfaces

| Surface | Version field | Where it lives | Schema |
|---|---|---|---|
| Lint JSON report | `schema_version` (integer) | Report root | `lint-report` |
| Claims JSON | `schema_version` (integer) | Report root | `claims` |
| Review plan JSON | `schema_version` (integer) | Plan root | `review-plan` |
| Setup JSON (`slopvac setup --format json`) | `schema_version` (integer) | Document root | `setup-output` |
| Migrate JSON (`slopvac migrate --format json`) | `schema_version` (integer) | Document root | `migrate-output` |
| Version JSON (`slopvac --version --json`) | `schema_version` (integer) | Document root | `version` |
| Explain-config JSON | `schema_version` (integer) | Document root | `explain-config` |
| Plugins output JSON (`slopvac plugins sync`, `add`, `update`, `outdated`, `search` and `publish` with `--format json`) | `schema_version` (integer) | Document root | `plugins-output` |
| Config file | `schema_version` (integer) | `slopvac.toml` root | `config` |
| Front matter block | `v` | `slopvac:` key | `frontmatter` |
| Rule, category, style, genre, and terms files | `schema_version` (integer) | File root | One per artifact |
| Plugin manifest | `slopvac_api` (integer) | `slopvac-plugin.toml` | `plugin-manifest` |
| Lockfile | `schema_version` (integer) | `.slopvac/plugins.lock` | `plugins-lock` |
| Plugin protocol | `protocolVersion` (integer) | `initialize` request and response | `plugin-protocol` |

The shared definitions are `SchemaVersion` and `ApiVersion` in `schemas/v3/common.schema.json`. Section 3.2 defines their meaning.

A bare `slopvac setup <harness>` goes to a listed recipe that claims the name, before any built-in harness that shares it. For `pi`, a listed recipe that claims it keeps the bare name, so `slopvac setup pi` plans through the recipe and writes nothing by default, and the built-in applies only when no listed recipe claims `pi`. `slopvac setup agents` selects the same built-in files explicitly. A `setup-harness-collision` refuses the bare name only for the harness that the colliding hooks claim: a collision for `zed` never blocks the built-in `pi`, and the plugin that collides never starts.

`slopvac setup --format json` prints the setup document, and the schema is `setup-output`. It reports the `mode` and the harnesses of `--list`. For a built-in harness or a plugin recipe it reports each file with its `action`, `path`, `needs_allow_path` and `state`, plus `bytes` for a recipe plan and `diff` under `--diff`. The `mode` of a built-in install is `apply`. `state` is `kept` for a built-in skill that another harness still uses. A notice of a built-in run goes to standard error, so standard output holds the document alone. A consumer reads `state` and never parses the text report.

`slopvac migrate --format json` prints the migrate document, and the schema is `migrate-output`. It reports the `mode` (`preview`, `write` or `restore`), the `changes` with each file's `path` and `action`, the `by_rule` counts that changed, and the `warnings` and `notes`. A setting that 3.0 cannot represent is a `blockers` entry with its `code`, `path`, `line`, `key` and `reason`, and the run exits 2 with nothing written. Any other failure sets `error` with its `code` and `message`. Standard output holds the document alone, and a failed run also prints its message on standard error. A consumer reads these fields and never parses the text report.

The agent commands write two public JSON documents. `slopvac claims` prints the claims report by default. It lists the sentences a revision changed or added and the original sentences it dropped, and the schema is `claims`. `slopvac review` prints the review plan, and the schema is `review-plan`.

The plan holds the review type and why it was chosen, the change stats, the scope budget, the exact payload a provider receives and the model notices. A plan that uses a provider also holds `request`: the `task`, the `model` when one is set, and the `items` of the `provider/complete` call, each with its `id`, `instruction` and `text`. A run that calls the provider sends exactly these values, and `--dry-run` prints them without a call. A plan from a provider call also holds the provider's report.

The report starts with a line that marks it as untrusted provider output (`review-report-untrusted`), and then gives one section for each payload item, in payload order. The provider's answer in each section is escaped like all terminal text, including both workflow-command introducers, `::` at the start of a line and `##[` (threat O4). A CI step that prints the report therefore starts no command.

A run that needs a provider exits 2 in four cases. It reports `review-provider-missing` when `[review] provider` is not set, or names a plugin that loads but has no provider hook. When that plugin cannot load or start, it reports the refusal with its own code, such as `plugin-untrusted`, `plugin-tampered` or `plugins-unknown-plugin`. A bad `SLOPVAC_TRUST` reports `trust-env-invalid` before the provider check, also for a plugin that has no provider hook. It reports `review-model-missing` when no reviewer model is set, and `offline-network-needed` when it runs offline. `--dry-run`, the mechanical type and a payload with no items print a plan without a provider call.

Both documents follow section 3.2. A `claims` run with JSON output that stops at the sentence budget or the alignment work budget prints a lint report that carries the refusal, not a claims report (section 1.9).

### 3.2 `schema_version` and `slopvac_api`

**2.x behavior.** `LintReport.schema_version` defaults to 1. The docstring in `report.py` states the rule: it changes only when a key is removed or retyped, and adding a key does not bump it. The report has a separate `version` key for the tool version. `doctor --format json` has its own `schema_version` of 1 (`doctor_report.py`). 2.x config files have no version field, and `extra="forbid"` rejects unknown keys (`config.py`). The 2.x function `update_notice.upgrade_hint` returns an install-method command such as `uv tool upgrade slopvac`, `pipx upgrade slopvac`, or `pip install -U slopvac`.

**3.0 requirement.**

- `SchemaVersion` is a positive integer. It counts breaking changes to one artifact's shape and has no minor or patch part.
- Every root instance of a versioned artifact carries `schema_version` with the constant 3. Lint JSON jumps from 1 to 3 so that all artifacts share one number at first. The migration guide states this jump. A later breaking change raises only the number of the artifact it affects, so numbers can diverge after 3.0.
- Changes within one `schema_version` are additive only. Section 3.9 describes the check that enforces this.
  - Allowed: a new optional field, a new optional section, and a new value or alternative in a position that the schema marks as extensible.
  - Direction decides how enums and alternatives may grow. `schemas/v3/directions.toml` lists every schema file as `input` (slopvac reads it), `output` (slopvac writes it) or `both`. A `both` file follows the output rule. The classes are as follows. `input` covers blocklist, category, config, frontmatter, genre, plugin-manifest, style and tagger. `output` covers claims, doctor-report, explain-config, lint-report, plugin-protocol-codes, plugins-output, review-plan, rules-output, setup-output and version. `both` covers common, plugin-index, plugin-protocol, plugins-lock, rule and terms. The plugin index is parsed and written by the plugin code, and the terms file is read and also saved by the terms command. In an input schema a new `enum` value or an appended `anyOf` member is allowed, and so is an appended `oneOf` member only when it is provably disjoint from every earlier member (different `type`, different `const` or `enum` values, or a shared required property with different `const` or `enum` values, where the compared schemas and their parent can only be objects). An appended `oneOf` member that may overlap an earlier one is `narrowing-possible`, because a document that validated can fail `oneOf`. In an output schema it is breaking, unless the same position carries `"x-slopvac-extensible": true`. Marking a position later, and removing the mark, are both visible to consumers. Adding a mark is allowed, removing one is breaking.
  - Output and `both` schemas fail closed. The check reports a change to any constraint keyword unless it can prove that the new effective schema accepts no value that the old one rejected. The effective schema is the `$ref` target together with its sibling keywords. All of these are breaking there: a widened `type`, a dropped `enum` or `const`, a lowered `min*` bound or raised `max*` bound, and a dropped `required` entry. So are a dropped `uniqueItems`, `format`, `multipleOf`, `not` or `dependentRequired` entry, and an `additionalProperties`, `items`, `patternProperties`, `propertyNames` or `contains` restriction that is removed or opened. In an input schema all of these are allowed. The marker excuses only a widened `type` and a widened `enum` or `const`, not a loosened bound or a dropped `required` entry.
  - As a catch-all, the same schemas report `constraint-changed` for any other keyword that the check does not model and that was changed or removed, once the `$ref` target and its siblings are combined. The exempt keywords are the annotations `title`, `description`, `examples`, `default`, `$comment`, `deprecated`, `readOnly` and `writeOnly`. A schema that is `false` accepts nothing, so replacing `false` with anything else (as an `items`, `prefixItems`, `allOf` or other subschema, or a `$ref` target) is `constraint-loosened`. Replacing `false` with anything else (as an `items`, `prefixItems`, `allOf` or other subschema, or a `$ref` target) is `constraint-loosened`. Adding or removing an `if` while a `then` or `else` exists is `if-changed` in every direction, because it changes which branch applies. An `if` inside an `allOf` member whose list keeps its positions is reported at that member (`/allOf/<i>/if`), never at the parent.
  - Two groups are reported conservatively in every direction, input schemas included, with the kind `constraint-changed`. The first is `contains` together with `minContains` and `maxContains`. The check treats them as one group per schema object, so any change to the group is reported: adding, removing or changing any member, directly or through a reference. A bound next to a `$ref` applies only to its own schema object, and a `contains` inside the target keeps its own group; a change to either is reported at the object's `contains`. The second is the set of applicators in an object that has `unevaluatedItems` or `unevaluatedProperties`. Those keywords react to everything the other applicators evaluate. Any change to `properties`, `patternProperties`, `additionalProperties`, `items`, `prefixItems`, `contains`, `allOf`, `anyOf`, `oneOf`, `not`, `if`, `then`, `else`, `dependentSchemas` or `$ref` in such an object is reported, and so is a keyword that appears or disappears. The one exception is an annotation: `description`, `title`, `examples`, `$comment`, `deprecated`, `readOnly` and `writeOnly` are ignored at every schema position inside those applicators, `not`, `contains` and `if` included, so an edit to one of them alone is not reported. A property may still be named `description`, and that name is compared. An added `default` is not ignored: it keeps its own `unverified` finding at the exact `default` pointer, not a finding on the applicator. A missing keyword never equals `true` or `{}`, and an `if` without a branch counts. The check does not try to prove such a change harmless.
  - In an input schema, any change that can make a value that was accepted before rejected is breaking. Adding a property to a closed object, one with `unevaluatedProperties` set to `false`, is such a change, whether or not the new property is required. A new name can retarget a `$ref`, a `$dynamicRef` or an anchor, and an `unevaluatedProperties` check can then reject a value it accepted. The change needs an entry in `compat-allow.toml` that the contract owner approves.
  - Known limit: a presence change is not reported when the merged set of keywords already holds the same value. Removing a sibling `contains` or `items` that duplicates the one in the `$ref` target is an example. Acceptance is unchanged there, so the check stays quiet.
  - An output or `both` schema must not reference a definition in an `input` file, because growth in that definition would go unchecked. The check reports such a reference as `input-definition-referenced`. A definition that several schemas share lives in `common.schema.json`.
  - Not allowed: removing or renaming a field, changing a type, tightening a constraint, or giving a field a new meaning.
- A schema's `$id` never changes within a version, except by a contract change that comes with a migration note. The published URL has the form `https://slopvac.dev/schemas/v3/<artifact>.schema.json`; the prefix is `schema_base` in `docs/site.toml`. Before 3.0 the prefix was `https://slopvac.github.io/slopvac/schemas/v3/`, and the owner moved it to slopvac.dev (decision D1, see [the migration guide](../migrate-2-to-3.md#7-schema-ids-moved-to-slopvacdev)). The old URLs keep serving the same files.
- `ApiVersion` is an integer from 1 to 4294967295 for the plugin extension API, the same range in the manifest, the lockfile and the index. The first plugin manifest declares `slopvac_api = 1`. It names the host capabilities a plugin needs. `schema_version` names the shape of one file. The two are independent.
- The binary version is independent of both. A release that adds optional fields keeps `schema_version`. `slopvac --version --json` lists the binary version, each supported `schema_version`, and each supported `slopvac_api`.
  - `schema_versions` is an object. Each key is the name of a versioned artifact's schema under `schemas/v3`, without `.schema.json`. Each value lists the `schema_version` numbers the binary reads or writes for that artifact.
  - The artifacts are `blocklist`, `category`, `claims`, `config`, `doctor-report`, `explain-config`, `genre`, `lint-report`, `plugin-manifest`, `plugins-lock`, `plugins-output`, `migrate-output`, `review-plan`, `rules-output`, `setup-output`, `style`, `tagger`, `terms` and `version`. The list grows when the binary starts to read or write another versioned artifact, such as a plugin index or a standalone rule file. Adding a key, or a number to a list, is additive. Removing either is a breaking change.
  - `slopvac_api` is a list of the extension API numbers the binary supports.
  - The same document also carries `schema_version`, `name`, `version`, `install_method` and `notices`, and `version.schema.json` describes it.
- A config file without `schema_version` is a 2.x config and is rejected (section 3.7). Any other 3.0 artifact without a version is an error.
- A version higher than the binary supports is an error. The message names the file, the version found, and the versions supported. It also prints the upgrade command for the install method when slopvac can prove the install channel, and the releases page otherwise.

### 3.3 Unknown-field handling

The rule depends on who wrote the file.

| Reader | Writer | Unknown field | Reason |
|---|---|---|---|
| Slopvac | A user (config, front matter, rules, plugins) | Error with file, line, and column, plus the nearest valid key | A misspelled key would silently disable a setting. 2.x already forbids unknown keys. |
| Slopvac | A plugin (protocol messages) | Ignored, logged at debug level | A plugin can be newer than the host within one API version. |
| A consumer of slopvac output | Slopvac | The consumer must ignore it | Additive changes do not bump `schema_version`. |
| A plugin | Slopvac (protocol messages) | The plugin must ignore it | Same reason. |

Authors who attach their own data to a user-written file put it under a key with the prefix `x-`. Slopvac ignores `x-` keys wherever it forbids unknown keys and never gives one a meaning. Each artifact schema records this rule in its `description`.

The schema marks which output positions can grow. A position is an `enum`, or an `anyOf` or `oneOf` list, that carries `"x-slopvac-extensible": true`. Consumers must tolerate new values and new alternatives there. Any other output enum or alternative list is closed: a new value is a breaking change and needs a new `schema_version`. A marked position is a promise that a minor release may add to it, so a consumer that matches on it needs a fallback for a value it does not know.

The marker is written by the Rust types for generated files (`extend("x-slopvac-extensible" = true)`) and by hand in the files that are not generated yet. Severity, the AI signal scale, notice levels and the genre source stay closed, because gate and score logic depend on exactly those values. Open string patterns such as hook kinds and feature names have no enum to mark: a reader ignores a name it does not know.

### 3.4 Capability negotiation

The plugin protocol follows LSP. The `initialize` request carries the host's `protocolVersion`, its supported hook points, and its feature flags. The response carries the plugin's `protocolVersion`, the hooks the plugin implements, and the features it needs.

- The host picks the highest protocol version that both sides support. With no common version, the host does not load the plugin and prints both version lists.
- The host calls only the hooks that the plugin declared.
- If the host lacks a required feature, the load stops with an error that names the feature. The host skips an optional feature it lacks.
- Both sides ignore unknown capability names (section 3.3).
- A data plugin has no handshake. The host compares `slopvac_api` with the range it supports. It loads the plugin only if the value is in range.

The plugin protocol bead defines the message shapes.

### 3.5 Error codes

**2.x behavior.** The CLI exit codes are 0 (pass), 1 (a gate failed), and 2 (the run was incomplete) (`contract.py`). Exit 2 means the result cannot establish a pass. 2.x messages have no stable codes.

**3.0 requirement.**

- The exit codes keep their meaning. Slopvac uses no other exit code.
- Exit 2 (incomplete) means slopvac did not read or did not check part of the input. The cause is a file refused over a cap or budget, a file that is malformed or unreadable, or content the engine could not extract. Those notices are warnings. A rule that does not apply is not a failed check. In code-comments mode, a rule that is on by default but cannot run on comments is listed in the info notice `comment-rules-not-run`, and the run stays complete. A rule that should have run and did not makes the run incomplete, and its notice is a warning that names the rules in `data.rules`. Such a rule can be a rule of a kind or check the engine does not run (`rule-kind-not-implemented`), or a capitalization rule in a style the engine does not run (`rule-style-not-implemented`). In code-comments mode, it can also be a rule the user enabled by name that cannot run on comments (`comment-rule-named-not-run`). Content of a synced plugin that the run does not apply makes the run incomplete too, with the warning `plugin-content-not-applied`. A warning notice that is not about unread or unchecked input, such as `config-unknown-rule` or `plugin-setting-ignored`, leaves the run complete.
- Every error and notice that a command reports has a stable `code`: a lowercase kebab-case string such as `config-unknown-key` or `plugin-api-unsupported`. The code appears in brackets in text output, in JSON `notices` and errors, and in the generated documentation. The file `docs/reference/error-codes.json` lists every code in the message registry, retired codes included. `slopvac-schemas` generates it, and CI fails when the file and the registry differ. The codes of the plugin protocol are in plugin-protocol.md, section 10, and in `docs/reference/plugin-protocol-codes.json`. That list includes the `binary-*` codes, which no build reports yet. The tables in this section give the meaning of the codes that the contract names. A library error of `slopvac-plugins` gets its code where a command reports it, because the same error maps to different codes in different commands. A library type carries a `code()` only where every call site reports the same code.
- The CLI uses these general codes, and each exits 2: `usage` (slopvac refuses an argument value or a combination of options after parsing), `removed-option` (a 2.x option that 3.0 removed, with a message that points to what replaces it), `render-failed` (slopvac cannot render the output in the requested format) and `output-failed` (slopvac cannot write the output). Each message holds the detail of its site, and never document text or an absolute path outside the project root (section 1.7).
- A lint or gate run uses these codes, and each makes the run exit 2. The code `lint-failed` means the engine could not lint a file for a reason that has no code of its own, and the message names the file. When a rule's pattern fails while matching, the message also names the rule by its qualified id. When the match stopped at a limit, such as the match limit, the message gives slopvac's configured value of that limit, even when a verb in the pattern set a lower one. Section 1.7 keeps the document text and the pattern out of it. The code `check-incomplete` means a warning notice says that part of a document's check did not run, and the message names the document and the notice's code. The code `settings-invalid` means slopvac could not build the run's settings from a config that passed its checks, which points to a defect in slopvac. The code `diff-scope-failed` means `lint --diff-base` or `lint --diff-working-tree` could not determine the changed lines, for example outside a git work tree or with a revision that is not a commit. Slopvac then lints nothing and writes no report, and the message gives a fixed reason for the kind of failure, which holds neither the revision, nor a path, nor the words of git (section 1.7). The same code covers `--fix` with `--diff-base` on a target with uncommitted changes (section 1.9).
- `slopvac reference --check` exits 1 with `reference-stale` when the file that `--write` names is missing or differs from the output, compared byte for byte. The message names the file and the first line that differs, and says to run `slopvac reference --write` on it. A file that slopvac cannot read makes the command exit 2.
- The `terms` command uses these codes for a terms file, and each exits 2:
  - `terms-io`: the file cannot be read or written.
  - `terms-parse`: the file is not valid for its format.
  - `terms-schema-version`: the file declares an unsupported `schema_version`.
  - `terms-unknown-key`: the file has an unknown key.
  - `terms-entry`: a term entry is invalid.
  - `terms-missing-schema-version`: no current path emits it. It is for a blocklist with no `schema_version`, and the `terms` command reads no blocklist. A lint run reports such a blocklist as `terms-invalid`.
- The `lint`, `rules` and `explain` commands read the terms files that the config names, and each exits 2 and prints the coded error on standard error when one cannot be read or is refused. `lint` still delivers its report, with the code as a root notice at level `warning` that names no file. The report has no documents, and `summary.passed` is `false`. In JSON output the notice is `notices[].code`. A notice that names no file appears only in some formats, so the rdjsonl, codeclimate and checkstyle reports carry no trace of it ([lint-report.md](lint-report.md#root-notices-in-other-formats)). `rules` and `explain` print nothing to standard output. The codes are `terms-io` (missing, unreadable or not a regular file), `terms-file-too-large` (over the cap in section 1.9) and `terms-invalid` (malformed). This holds for `rules` and `explain` even when the rule they inspect has nothing to do with terms, because the terms select the spelling rule that they describe.
- The `genre` command exits 2 with `genre-failed` when it cannot read or check an input for a reason that has no code of its own, or when an `--assign` value is malformed. An oversized or unreadable input keeps the codes of `lint`: `document-too-large` and `input-unreadable`.
- The `lint` command exits 2 with `no-input` when it gets no path and no `--stdin`, and with `out-names-input` when `--out` names one of its inputs (lint-report.md).
- The `lsp` command exits 2 when the language server stops with an error, and reports the server's own code. `lsp-protocol-error`: the client ends the connection before it sends `initialize` or `initialized`, sends `exit` before `initialize`, sends any message other than `initialized` after the server has answered `initialize`, or breaks the `shutdown` sequence. Before `initialize`, a request other than `initialize` gets a `ServerNotInitialized` reply, and the server keeps waiting for `initialize`. `lsp-initialize-invalid`: the `initialize` parameters cannot be read. `lsp-initialize-result-failed`: the server could not serialize its own `initialize` result, which the server does not expect. `lsp-io-failed`: the server stopped cleanly, and then the standard-stream threads report an I/O error, such as a malformed frame after the handshake; the message names the error kind only. `lsp-connection-closed`: the client connection closed while the server was sending a response. `lsp-worker-panicked`: the writer or lint thread could not start, or the lint worker panicked. `lsp-setup-failed` is registered but the binary does not emit it: a project config or plugin that fails to load is shown to the editor as a startup diagnostic, and the server keeps running. The message gives the server's own reason, escaped for the terminal. The code `lsp-failed` is retired.
- The `setup` command prints each notice it raises on standard output, in the text format of a report, `notice[<code>]: <message>`, and keeps its exit code. The notice `setup-reviewer-model-unset` is a warning, and the notice never changes the exit status. The line comes from the shared notice renderer, so `setup` has no catalog entry of its own for it.
- The `report` command uses these codes, and each exits 2:
  - `report-incomplete`: a required form field is missing.
  - `report-body-file`: the `--body-file` path is refused or cannot be written.
  - `report-gh-missing`: no trusted `PATH` directory holds `gh`.
  - `report-gh-not-logged-in`: `gh` is not logged in to github.com.
  - `report-gh-failed`: `gh issue create` failed or ran longer than 60 seconds.
  - `report-invalid`: a title, field or sample holds a control character.
  - `report-sample-unreadable`: the `--include-text` file cannot be read.
  - `report-state-failed`: the reporting record in the state directory is damaged, is over 64 KiB, is not a regular file or cannot be read or written, and it was left as it was.
  - `report-state-unknown`: a write of the reporting record failed after it replaced the record, and the old record could not be confirmed. No issue was filed.
  - `report-ci-refused`: `report consent on` or `off`, or `report --unattended`, ran in CI.
  - `report-unattended-stable`: `--unattended` ran on a build that is not a release candidate.
  - `report-consent-missing`: `--unattended` ran while the consent is unset or off.
  - `report-project-off`: `--unattended` ran while the project sets `guidance.report = "off"`.
  - `report-do-not-track`: `--unattended` ran while `DO_NOT_TRACK` has a non-empty value.
  - `report-search-failed`: the search for an open issue with the same title failed, timed out, or gave an answer over 64 KiB or not in the expected form.
  - `report-duplicate`: an open issue has the same title.
  - `report-rate-limited`: three unattended filings went out in the last 24 hours.
  - `report-private-data`: the gate found text that may be private in an unattended report.
- No code is reused, and no code changes meaning. A code that stops occurring stays in the documentation, marked retired.
- The `review` command uses these codes: `review-model-same` (a `warning` notice) and `review-model-reported-mismatch` (an `info` notice), neither of which changes the exit code, and `review-provider-reply-invalid` (an error that exits 2: a provider result that plugin-protocol.md section 5.3 refuses, such as a missing, extra or duplicate item, or an entry without `text` and `model`), and `review-model-missing` (an error that exits 2: no reviewer model is set for a run that would call a provider). `review-same-model` is retired: a reviewer on the author's model no longer stops a review, and the notice `review-model-same` replaces the refusal.
- The update-check policy codes are retired: `update-policy-too-large` and the texts `update-policy-at-path`, `update-policy-not-regular` and `update-policy-unreadable`. `config-unreadable` is retired too. The command preflight reads the config through the config layer (config.md, section 2.2), which reports `config-too-large` for an oversized file and `config-io` for any other read failure.
- The text `terms-defines-nothing` is retired. A blocklist without an `entries` array no longer lists the keys it defines, because a key is the file's own text (section 1.7); it reports `terms-blocklist-missing-entries`, with no key named.
- Registry logins have two codes. Slopvac asks for a login only when a registry demands one.
  - `credential-helper-untrusted`: the credential helper exists only in a directory that is not trusted (section 1.7 paths: relative to the project, or `<external>/<name>`). Slopvac leaves the helper unstarted and sends the request without a login. When the registry allows that, the run continues, and `slopvac plugins` prints one notice with the code `credential-helper-anonymous` on stderr for that registry, even when `SLOPVAC_LOG` is unset, and exits 0 when nothing else fails. With `--format json`, the notice is an entry of the document's `notices` instead (plugins.md, section 8.1). The notice names the registry, the helper and the redacted directory. When the registry demands a login, the operation fails with this code and exits 2. The user tightens the permissions of the directory or signs in with a static `auths` login or the environment variables.
  - `credential-helper-project-unknown`: the caller did not name the project, so no helper starts. The credential constructors take the project, so only a caller that builds the credentials by hand can reach this code, and a user cannot. It is an internal invariant, with the same outcome.
- Plugin protocol errors use the JSON-RPC 2.0 error object. Its numeric `code` follows the JSON-RPC ranges, and `data.slopvac_code` carries the string code. The protocol bead defines the numeric range.
- Extractors share four codes. `extract-unsupported` covers unsupported content inside a supported input, such as a diagram type that no extractor reads. It is an `info` notice at the root of the report and exits 0, because the input is valid. Skipped content counts toward no score or gate, and the report shows that it was skipped. `extract-malformed` and `extract-budget` are `warning` notices in `unchecked` and exit 2, because the result cannot establish a pass. A broken diagram of a type slopvac reads is malformed, and an unknown type in a recognized fence is unsupported. `extract-output-invalid` belongs to first-party extractors. The failed output of a third-party plugin is `plugin-output-invalid`. Diagram text that no diagram rule reads is `diagram-unchecked`, never `extract-unsupported`.
- Three cases exit 2 although the input may be valid. The first is a whole input that the user names in a format slopvac does not read (EPUB, PDF). The second is an encrypted or password-protected container. The third is a file whose name promises source but holds none (`.drawio.png`, `.excalidraw.png`, `.drawio.svg`); the code is `binary-no-source` for a binary file. A plain PNG or SVG with no source is info and exits 0.
- Three document-level `unchecked` entries cover a whole input. Each makes the run exit 2:
  - `input-unreadable`: the reader refused the file or could not read it.
  - `input-not-utf8`: the bytes are not valid UTF-8.
  - `input-unsupported`: no reader handles this input kind. This includes a whole input that the user names in a format slopvac does not read, such as EPUB or PDF. Slopvac has no separate code for binary inputs.
- Diagrams:
  - A fenced block is a diagram when the first word of its info string is `mermaid`, `plantuml` or `puml`, in any case. A fence with the info string `mermaid title=x` is a diagram too. A block with any other first word, `drawio` included, is a code block.
  - A `.dio` file is a draw.io file, the same as `.drawio`.
  - When no diagram rule runs on a document, each diagram fence in it adds one `diagram-unchecked` entry to `unchecked`, and the run exits 2. This holds for every diagram type, because slopvac does not extract a diagram that no rule reads.
  - The diagram rules are experimental and ship off, so by default each diagram fence adds `diagram-unchecked` as the previous item says. Only a `categories` or `rules` entry turns one on. A genre or style level does not turn on a rule that ships off. A fence that an active diagram rule reads adds no `diagram-unchecked`.
  - `lint` does not read a standalone diagram file. A diagram file that the user names is `input-unsupported`, and the run exits 2. A directory walk skips diagram files and reports nothing, as it does for every format slopvac does not read.
  - The diagram rules read fenced blocks only. The embedded draw.io, Excalidraw or PlantUML source of a PNG is not checked as a diagram, and it adds no `diagram-unchecked` entry. Slopvac lints the extracted label text as prose, in the same way as a Markdown file. A fence inside a label is therefore checked under the normal Markdown rules: the active rules report findings only for the matches they find. The `categories` entry for `diagram` does not change how the source is read.
- When one `lint` or gate run holds both an incomplete input and a failed gate, exit 2 wins over exit 1. An incomplete run cannot establish its own result, and the report still lists the failed gates. This rule is for lint and gate results. The case runner orders its exits the other way: it exits 1 when any case fails, otherwise 2 when a check was incomplete, otherwise 0.
- The engine emits these notice codes, each at the level shown. A warning makes the run incomplete and exits 2, except where its row says it leaves the run complete. An info notice leaves the run complete and exits 0:

  <!-- codes:lint-notices begin -->
  | Code | Level | Meaning |
  | --- | --- | --- |
  | `rule-kind-not-implemented` | warning | Active rules of a kind or check the engine does not run did not run. `data.rules` lists them. The run is incomplete. |
  | `comment-rule-named-not-run` | warning | In code-comments mode, rules that the user enabled by name cannot run on comments. `data.rules` lists them. The run is incomplete. |
  | `rule-style-not-implemented` | warning | Active capitalization rules did not run, because the engine runs only the sentence style. `data.rules` lists them. The run is incomplete. |
  | `plugin-content-not-applied` | warning | A synced plugin that a config of the run lists provides files that the run does not apply. `data.plugin` names the plugin, and `data.kinds` lists the kinds, each once. The run applies plugin genres, taggers and terms files. It applies a plugin style only when `styles` lists it, as it does a core style. So the notice lists only `blocklist`, and never `style`, `genre`, `terms` or `tagger`, which the report schema still accepts. The run is incomplete. |
  | `plugin-setting-ignored` | warning | A genre or style file of a synced plugin sets a `categories` or `rules` key that names another plugin, `core` included. Or a style sets a `terms` setting such as `terms.allow`, or a genre sets `profile`. The run dropped that setting (config.md, section 1.3.1; threat-model.md, X6). `data.plugin` names the plugin, and `data.key` the key. The notice leaves the run complete and does not change its exit status. |
  | `vocabulary-no-blocklist` | info | Active vocabulary rules did not run, because no word blocklist is set. |
  | `vocabulary-no-taggable-entries` | info | Active vocabulary rules did not run, because the blocklist holds no noun, verb, adjective or adverb entry of three or more letters. |
  | `config-blocklists-unused` | info | A config sets `terms.blocklists`, but none of the rules that read it is on in the base config: `ste-verbs.verb-form-not-listed` and the three vocabulary rules of `ste-words`, all of which ship off. The base config is the config's own settings, with no [[overrides]] entry and no front matter, so a rule that only an override or front matter turns on does not count. The message names the setting and the rules, and `path` is the config file that sets it. Turn a rule on in `rules` or list the `ste` style. |
  | `hooks-not-in-lsp` | info | The language server read a project config that names a `[hooks]` route. The language server runs no code hook in 3.0, so its findings can differ from `slopvac lint` for files that a tagger, extractor, scorer or fixer would change. It reports the notice once per workspace (config.md, section 1.3.4). |
  | `term-exemption-refused` | info | A project, plugin or style terms file declares a lowercase single-word spelling. Such a spelling exempts no span from lexical rules (plugins.md, section 6). Single-word means the spelling holds no white space, so a hyphenated spelling counts. Unless its term is `case_sensitive`, the spelling also joins the spelling rule's allowlist in `slopvac lint`, `slopvac rules`, `slopvac explain` and the language server. The notice does not report that. `data.terms` lists each one once, trimmed and sorted, and the notice leaves out built-in terms. The entry still drives casing. The run reports the notice once and stays complete. |
  | `config-renamed-rule` | info | A config, front-matter, `slopvac-allow` or flag rule id that 3.0 renamed, read as the new id. `data.rule` is the old id and `data.renamed_to` the new one. A losing spelling in one table sets nothing. |
  | `vocabulary-sweep-shared` | info | Several vocabulary rules share one blocklist sweep, and it runs once under one of them. |
  | `rst-converter-missing` | warning | The reStructuredText converter or its Python interpreter is missing, so the file was not checked. |
  | `rst-unchecked` | warning | The converter failed on the file, so it was not checked. |
  | `diagram-unchecked` | warning | A diagram holds labels, but no diagram rule ran on it, so its labels were not checked. Each diagram fence adds one entry. The run is incomplete. |
  | `rst-prose-unplaced` | warning | Some reStructuredText nodes have no usable source lines, so their prose was not checked. |
  | `rst-line-precise` | info | Some reStructuredText blocks could not be matched word by word, so findings in them point at the whole block. |
  | `cases-rule-unchecked` | warning | The case runner could not check active rules of a kind that it checks by machine. `data.rules` lists them. The `cases` run exits 2, unless a case failed. |
  | `plugin-test-no-rules` | info | `plugins test` found no rule in the plugin, such as a data plugin that provides only terms files, so no rule ran and no test case was checked. The run is complete and exits 0. |
  | `extract-empty` | info | An extractor hook returned no segments for the file, so no text was checked. The document passes. |
  | `fix-extracted-unavailable` | info | `--fix` read a file that an extractor hook splits into segments. Findings in such a file carry no fix, so nothing was applied. |
  | `fix-plugin-protected` | info | `--fix` left a file to the built-in fixes, because it is a protected path: a file that `setup` refuses or needs `--allow-path` for, the root config or a file of its `extends` graph. No fixer plugin received it. |
  | `fix-plugin-budget` | info | The edits of one fixer hook were dropped whole, because they would push the document's fixer edits over 1,000 or its inserted text over 1 MiB. The other fixers still apply. |
  | `fix-html-unavailable` | info | `--fix` read a standalone HTML file whose findings would carry a fix. Findings in such a file carry no fix, so nothing was applied. |
  | `scorer-score-missing` | warning | A scorer hook answered for the document with no `score`, and the config sets a `min` for it. The document's `plugin_scores` entry is `missing`, and the run exits 2. |
  <!-- codes:lint-notices end -->

- Message text can change in any release. Codes, rule IDs, and exit codes form the interface.
- A `fix` refusal carries its code through `Refusal::code`: `document-too-large`, `fix-outside-root`, `fix-symlink`, `fix-not-regular`, `fix-hardlinked`, `fix-not-owner`, `fix-unsafe-directory`, `fix-group-mismatch`, `fix-acl-present`, `fix-unsupported-platform` and `fix-changed`.

A `fix` that fails for any other reason, such as an I/O error during the write, reports `fix-failed` and exits 2. The write is atomic (section 1.8), so the target keeps its old content. A staged temporary file may remain beside it.

A command that would start a plugin process, such as `review` for its `[review] provider`, reports `plugin-not-code` when the plugin it names is a data plugin. Plugin-protocol.md, section 10, lists it with the other plugin host codes.

The binary runs the `plugins` group. The subcommands `new`, `validate`, `test`, `build` and `publish` are not available yet: each reports `command-not-wired` and exits 2. The codes below are errors that the `slopvac-plugins` library returns. Each one exits 2, because slopvac did not finish the part of the run that it names. The `Raised by` column names the command that reports the code. Plugin-protocol.md, section 10, lists the codes of the plugin host, including `trust-key-missing`, `trust-key-mismatch`, `trust-key-unusable` and `plugin-usage`.

<!-- codes:sync-trust begin -->
| Code | Meaning | Raised by |
| --- | --- | --- |
| `offline-plugin-missing` | Offline, a locked plugin is not in the cache. The message names the plugin and its digest (section 1.3). | `plugins sync` |
| `lock-mismatch` | The resolved plugins differ from the lockfile. Or the configured plugins differ from a valid lockfile. A configured plugin has no lock entry, a lock entry is no longer needed, a configured source differs from the locked source, or a locked version is outside the configured requirement. The message lists each difference. The lockfile is not changed (section 1.4). | `plugins sync` in CI |
| `digest-mismatch` | Fetched or read content does not hash to the digest that the lockfile pins. | `plugins sync` |
| `cache-tampered` | Offline, `plugins sync` found that an installed tree differs from the hash it records, and it cannot fetch the tree again. Sync removes the tree and exits 2. Online, sync removes the tree, fetches and installs it again, and reports the repair as a line of its output. Only `plugins sync` removes a tree. `plugins trust` reports `plugins-trust-inputs-failed` or `plugin-store-unreadable`, and the synced-plugin load in `slopvac-plugin-loader` reports `plugin-tampered` or `plugin-store-unreadable`. Neither removes anything. | `plugins sync` while offline |
| `plugin-manifest-mismatch` | The installed manifest of a plugin differs from its lock entry. The command `plugins sync` checks the kind, `slopvac_api` and `requires` after it extracts the tree and before it builds a Python environment. It also refuses a manifest that is missing, is not valid TOML or has no `kind`, because such a manifest cannot match the locked kind. That refusal comes before sync publishes or records the tree. The command `plugins trust` checks the id, the version, the kind, `slopvac_api` and `requires` of a code plugin. The synced-plugin load in `slopvac-plugin-loader`, which `lint` runs, checks the same five. The command `plugins update` checks the id, the version and the kind in the manifest of a new version against the version and the artifact type that it verified, and refuses only that plugin. Each command then exits 2, and the message names the plugin and the field. | `plugins sync`, `plugins trust`, `plugins update`, `lint` |
| `plugin-api-unsupported` | A plugin targets an extension API that this slopvac does not implement. `lint` does not load it. `plugins update` does not move the lock to such a version, and keeps the entry. Either command exits 2. | `lint`, `plugins update` |
| `plugin-tampered` | The cached archive of a locked plugin, or its installed tree, hashes to something other than the lock pins. A hash was computed and does not match. A file that cannot be read is `plugin-store-unreadable`, not this code. The load removes nothing, and `slopvac plugins sync` restores the tree. | `lint`, which runs the synced-plugin load in `slopvac-plugin-loader` |
| `plugin-store-unreadable` | A cached file of a locked plugin exists, but slopvac cannot read it: the read fails, the file is not a regular file, or it is over its size cap. A symbolic link anywhere in a plugin tree that sync uses in place is refused the same way: the tree walk does not follow it, and the synced-plugin load reports it as this code. When `plugins sync` reads the file, or `plugins trust` checks the signature of the cached OCI files after the load, the message names the file relative to the project root, or as `<external>/<file name>` (section 1.7). When the load itself fails, `plugins trust` and the synced-plugin load name only the plugin. Nothing was compared. The load and `plugins trust` remove nothing. | `plugins trust`, `plugins sync`, the synced-plugin load in `slopvac-plugin-loader` |
| `plugin-too-large` | A locked plugin is over a byte cap for a load (section 1.9): for a data plugin, its installed tree; for a code plugin, its manifest `slopvac-plugin.toml`. The message names which. The load hashes that part and keeps its bytes, so it stops at the cap. | `lint`, which runs the synced-plugin load in `slopvac-plugin-loader` |
| `plugin-file-not-text` | A file of a data plugin that must be text, such as its manifest or a rule, category or style file, is not valid UTF-8. The message names the file relative to the plugin's root. A code-plugin manifest that is not valid UTF-8 gets the same code in `lint`, and `plugins trust` reports it as `plugins-trust-inputs-failed`. | `lint`, which runs the synced-plugin load in `slopvac-plugin-loader` |
| `plugins-trust-inputs-failed` | `slopvac plugins trust` could not use the cached copy of the plugin. Either the load of the installed tree refused it (the plugin is not installed, its tree differs from the lock, its manifest is over its cap or does not meet the plugin contract), or a cached statement or signature file has a digest other than its name. A manifest whose id, version or kind differs from the lock entry is `plugin-manifest-mismatch` instead. For a refused load the message does not name the cause; with `SLOPVAC_LOG` on, a debug event names its code and the plugin id. For a cached file with the wrong digest the message names that file's digest mismatch, and no debug event is written. When the signature check of the load refuses an OCI plugin, `plugins trust` reports that refusal with its own code, `sync-unsigned` or `signature-invalid`, unless a cached file has the wrong digest. A file that cannot be read is `plugin-store-unreadable` instead. The command records nothing and removes nothing. | `plugins trust` |
| `signature-invalid` | The signature check refused an OCI artifact. The artifact has no signature although its lockfile entry records one, the signature is invalid or from a key that is not allowed, or it differs from the one the lockfile records. In `plugins update` it also covers the candidate artifact that update checks. The update reports the refusal for that plugin and still exits 2. | `plugins sync`, `plugins trust`, `plugins update`, any command that loads synced plugins |
| `sync-fetch` | A network or registry fetch failed and the source error has no code of its own. The fetch can be retried. In `plugins update` it covers the fetch of the candidate artifact. | `plugins sync`, `plugins update` |
| `lock-provenance-downgrade` | A lock entry is below the provenance floor of its id (plugins.md, section 7). After a verified sync or update of the id in this project, the entry now records no signature, has a source other than OCI, or names another registry host or namespace. The message names the plugin and the change. Nothing is fetched, installed, trusted or written. `--allow-provenance-downgrade` waives only this floor comparison in the `plugins` commands. It does not waive signature verification, and it accepts neither a dropped signature on an OCI entry nor an OCI source that is not a valid reference. The synced-plugin load, which `lint` and `doctor` run, refuses such an entry before it reads a file of the plugin and takes no flag. | `plugins sync`, `plugins trust`, `plugins update`, `lint`, `doctor` |
| `sync-unsigned` | The lockfile entry records no signature for the plugin, so slopvac does not fetch it. A missing signature is a trust choice: pin a key or use a signed source. An artifact that lacks the signature its lockfile entry records is `signature-invalid`. | `plugins sync`, `plugins trust`, any command that loads synced plugins |
| `plugin-revoked` | The revocation list names the locked artifact or the key that signed it. In `plugins update` it also covers the candidate artifact. A load refuses such a plugin with this code, for data and code plugins alike, and also when its hash is trusted, because a revoked plugin's trust records are inert. The load reads only the cached list and fetches none, so a machine that never fetched the list still loads the plugin (threat-model.md, R3). | `plugins sync`, `plugins update`, the synced-plugin load in `lint` |
| `plugins-pyenv-uv-not-found` | A plugin whose manifest selects `runtime = "python"` needs its environment built, and no `uv` was found in a trusted `PATH` directory. An environment that sync built earlier and that passes the quick check is kept without uv, so this code applies only when a build is needed. The message names the plugin and says to install uv. The sync takes back a tree that it published for the plugin, so the plugin is not installed. | `plugins add`, `plugins sync` |
| `plugins-pyenv-python-dir-untrusted` | The directory of uv's managed interpreters, `UV_PYTHON_INSTALL_DIR` or uv's default, is not a place to run an interpreter from. Either it resolves inside the project root that slopvac resolved, or it or a directory above it can be changed by a user other than root and the current one (threat-model.md, Y6). An enclosing git work tree that is not the project, such as a home directory under git, does not count as the project. Sync checks it only when it must build an environment, before uv runs, and the message names the variable, not the path. The sync takes back a tree that it published for the plugin. | `plugins add`, `plugins sync` |
| `sync-failed` | Any other failure of the sync that has no code of its own. It covers an archive that the extractor refuses, including one over a limit in threat-model.md, section 5.5. It also covers a git source over its limits, an artifact with the wrong layout, an unusable data directory and any other Python environment failure. In `plugins update` it covers the same failures while update fetches, checks and resolves the candidate artifact. | `plugins sync`, `plugins update` |
| `update-lock-busy` | Another `plugins update` holds the guard lock on the lockfile, and this one gave up after 30 seconds. | `plugins update` |
| `update-plugin-unknown` | `plugins update` named a plugin that the lockfile does not list. | `plugins update` |
| `update-failed` | Any other failure of the update that has no code of its own. It covers a lockfile that is too large, unreadable or invalid, and a lockfile that cannot be written. | `plugins update` |
| `revocation-list-invalid` | The revocation list or its artifact fails verification. The cause is no usable release key, a list over 1 MiB, a bad signature, text that is not canonical JSON of the list format, or an artifact with the wrong layers. | `plugins sync`, `plugins update` |
| `revocation-list-unavailable` | The list could not be fetched. Online, the command stops and keeps its cache. | `plugins sync`, `plugins update` |
| `revocation-list-expired` | The fetched list is past its signed `expires`, which marks a replayed old list. The cache stays as it was. | `plugins sync`, `plugins update` |
| `revocation-list-rollback` | The fetched list was issued earlier than the cached one. | `plugins sync`, `plugins update` |
| `revocation-list-equivocation` | The fetched list has the same `issued` time as the cached one and different content. The cache stays as it was. | `plugins sync`, `plugins update` |
| `revocation-cache-invalid` | The cached list does not verify, or a file operation on the cache failed. A verified online refresh can replace a damaged cached list. A failed cache read blocks offline use. The rollback floor `revocations.floor` keeps the `issued` time and the hash of the newest list that a refresh accepted. A refresh that cannot read the cache still refuses a list older than the floor and a different list with the floor's `issued` time. A floor that is a regular file but unreadable, over 4 KiB or not well formed (including a hash that is not 64 lowercase hex digits) counts as damaged, and a refresh whose cache is readable rebuilds it. A floor that is not a regular file (a directory, FIFO, socket, device or symlink) is never replaced or deleted. With a verified cache, the refresh fails with this code and a message that tells the user to remove `revocations.floor` only, and it names no path. A refresh whose cache is missing or damaged and whose floor is unusable too fails with this code, because nothing bounds the rollback. Its message names both files, `revocations.json` and `revocations.floor`, and tells the user to remove both. A well-formed floor with the fetched list's `issued` time and another hash fails as equivocation. A floor newer than the cache is not equivocation. The floor write is the acceptance point: a refresh writes the floor, then the cache. If the cache write fails, the refresh fails, but the floor already names that list as the rollback bound. A retry that fetches that list or a newer one succeeds and writes the cache. A retry that fetches an older list fails as `revocation-list-rollback`, because a verified newer list exists. In that state offline runs and every spawn keep reading the older verified cache and do not consult the floor. Revocations that only the newer list names apply after a retry writes the cache. A failed lock or write on the cache or the floor still fails the run. A synced-plugin load reads only the cache and never refreshes it, so a damaged cached list stops the load with exit 2. A list that was never fetched is not damaged, and the plugin still loads (threat-model.md, R3). | `plugins sync`, `plugins update`, `plugins rotate`, the synced-plugin load in `lint` |
| `revocation-clock-invalid` | The clock that the caller passed is not a `YYYY-MM-DDTHH:MM:SSZ` time. The caller supplies the clock, so a user cannot cause this. It is an internal invariant. | `plugins sync`, `plugins update` |
| `trust-env-invalid` | An entry of `SLOPVAC_TRUST` is not a `sha256:` content hash. The message names the entry by its position and never shows the value or any part of it. Slopvac then refuses the whole variable, so it trusts nothing. A command that needs a trust answer exits 2 before it loads or starts a code plugin. | Any command that loads or starts a code plugin, and `plugins status` |
| `plugins-store-failed` | The per-user trust store or the provenance record of plugins.md, section 7, cannot be read, locked or written, or its content is damaged. Damage is a file over 8 MiB, text that fails to parse, an unknown field, an unread `schema_version` (this binary reads version 2), or a key pin with no registry host. slopvac reports a damaged store and leaves the file as it is. The message names the damage with a fixed catalog phrase and shows no text from the file. Examples are a key pin that names no registry host, two pins for one scope, and a bad pin key or record hash. Text that fails to parse as JSON gets the withheld sentence, because the parser text can quote the file. The provenance record holds at most 1 MiB and has `schema_version` 1. | Any `plugins` command that reads or writes the trust store, `plugins sync`, `plugins trust` and `plugins update` for the provenance record, and `lint` and `doctor`, whose synced-plugin load reads it |
| `plugins-setup-failed` | Plugins cannot be set up for a command: the per-user data, state or cache directory cannot be resolved, or the key policy of the signing keys or the revocation source cannot be built. The message names the variable or the role that failed and holds no value and no path. It reports no failure of a store: a damaged trust store or provenance record is `plugins-store-failed`. | Every `plugins` command except the authoring commands `new`, `validate`, `test` and `build`, which return before any directory is resolved. `plugins search` with no index selected also sets up nothing. For every other `plugins` command it covers the data and state directories, and for `plugins search` and `plugins add` without `--source` online also the cache directory. Any other command that loads a plugin listed in the config: `lint`, `rules`, `explain`, `genre`, `prime`, `lsp` and `validate`. They resolve the data and state directories and build the key policy when the config lists synced plugins. `validate` fires it only when a document declares a genre and the document's config lists plugins. `review` fires it when it calls the configured review provider (not a mechanical, dry-run, offline or empty-payload run). `doctor` fires it for an installed, locked plugin even when the config lists none, and reports it as that plugin's load refusal. |
| `namespace-reserved` | A key pin names the namespace `slopvac` or `core`: the namespace that `plugins pin` or `plugins rotate` names, or a pin in the trust store (plugins.md, section 9). The command reads no key file and changes no pin. | `plugins pin`, `plugins rotate`, and any command that reads the pins |
| `key-invalid` | The file that `plugins pin --key` names cannot be read, holds more than 4 KiB, or holds no minisign public key. | `plugins pin` |
| `key-fingerprint-mismatch` | The key does not have the fingerprint that the command names: the `--key` file for `plugins pin`, or the statement's `newKey` for `plugins rotate`. The message shows both fingerprints. | `plugins pin`, `plugins rotate` |
| `namespace-bound` | The registry host and namespace already have another pinned key. Only `plugins rotate` replaces it. | `plugins pin` |
| `namespace-not-pinned` | `plugins rotate` named a registry host and namespace that have no pinned key. | `plugins rotate` |
| `rotation-invalid` | The rotation statement or a signature file cannot be read or is over 4 KiB, or the statement is not the canonical rotation format. Or it names another namespace, its `oldKeyId` is not the pinned key, its `newKeyId` is not the id of `newKey`, or a signature does not verify. | `plugins rotate` |
| `rotation-rollback` | The rotation's `notBefore` is not later than the `notBefore` of the rotation that set the pin. | `plugins rotate` |
| `rotation-key-revoked` | The cached revocation list names the old key id or the new key id of the rotation. | `plugins rotate` |
| `rotation-revocations-missing` | No revocation list was ever fetched on this machine, so slopvac cannot rule out a revoked key. An online `plugins sync` fetches it. | `plugins rotate` |
| `plugins-add-no-config` | `plugins add` found no `slopvac.toml` for the project. The command writes nothing. | `plugins add` |
| `plugins-add-inherited` | The `plugins` list of the project comes from a file that the project config extends, so an entry in the project config would replace that whole list. The message names both files. The command writes nothing. | `plugins add` |
| `plugins-config-write-failed` | `plugins add` could not read or write the project config, or the file changed while the command ran. The message names the file relative to the project root and the kind of the failure. The file stays as it was. | `plugins add` |
| `plugins-add-source-unsupported` | `plugins add` got a path that leads outside the project root, or a directory that holds the config file or the lock. A lock entry holds only a path inside the root, and add would change a directory that holds either file after hashing it. The command leaves the config and the lock as they were; for a listing's source, the index cache updates as `plugins search` updates it. | `plugins add` |
| `plugins-add-no-version` | No tag of the plugin's repository is a version that the requirement allows. With no requirement, no tag is a stable version. For a path, an `https://` archive or a `git+https://` commit, the requirement does not allow the version in its manifest. The config and the lockfile stay as they were. | `plugins add` |
| `plugins-add-not-listed` | `plugins add` got no source, and no selected index lists the id, or none lists it in the namespace of `--namespace`. The command leaves the config and the lock as they were; the index cache updates as `plugins search` updates it. | `plugins add` |
| `plugins-add-namespace-ambiguous` | `plugins add` got no source and no `--namespace`, and the indexes list the id in more than one namespace. The message lists them. The command leaves the config and the lock as they were; the index cache updates as `plugins search` updates it. | `plugins add` |
| `plugins-add-listing-conflict` | `plugins add` got no source, and the indexes list the id in its namespace as conflicting listings (plugin-index.md, section 7). The listings are result lines; the message names only the namespace and the id. The command leaves the config and the lock as they were; the index cache updates as `plugins search` updates it. | `plugins add` |
| `plugins-add-index-incomplete` | `plugins add` got no source, and a selected index has a notice, so a listing could be missing, such as an index with entries out of order, even when another selected index lists the id. The command leaves the config and the lock as they were; the index cache updates as `plugins search` updates it. | `plugins add` |
| `index-fetch-failed` | A notice: an index could not be fetched, read or recorded in its cache. The cause is a network or HTTP error, a document over 32 MiB, or a document that fails the checks of plugin-index.md, section 4, including entries out of order or a repeated pair. It can also be a default index that verifies but that the cache cannot lock or record with its floor. The search shows that index's cache, if any, and exits 2. It does not show a fetched document that the cache could not record. `plugins add` without a source prints the notice, then refuses with `plugins-add-index-incomplete`. The notice names the index and never its source. | `plugins search`, `plugins add` |
| `index-signature-invalid` | A notice: the default index failed `sign::verify` against the compiled plugins key, or the build has no usable plugins key. The search shows the cache, if any, and exits 2. `plugins add` without a source prints the notice, then refuses with `plugins-add-index-incomplete`. | `plugins search`, `plugins add` |
| `index-revocations-unavailable` | A notice: no revocation list that the compiled release root signed is in force, so the plugins key of the default index could not be checked. No list is cached, the cached list does not verify, or, online, the list is past its `expires`. Online, a search that selects the default index first refreshes the list. A failed refresh alone does not give this notice: a verified list already cached that is not past its `expires` stays in force. Offline, a list past its `expires` stays in force with the warning `revocation-list-stale`. With this notice, the search shows neither a fetched default index nor its cache, and exits 2. `plugins add` without a source prints the notice, then refuses with `plugins-add-index-incomplete`. | `plugins search`, `plugins add` |
| `index-key-revoked` | A notice: the revocation list in force names the compiled plugins key. No default index verifies, fetched or cached. The search exits 2. `plugins add` without a source prints the notice, then refuses with `plugins-add-index-incomplete`. | `plugins search`, `plugins add` |
| `index-rollback` | A notice: the default index has an earlier version or an earlier `notBefore` than the cached floor. The search ignores it, shows the cache and exits 2. `plugins add` without a source prints the notice, then refuses with `plugins-add-index-incomplete`. | `plugins search`, `plugins add` |
| `index-unknown` | `--index` named an index that the config does not define. The command reads no index. | `plugins search`, `plugins add` |
<!-- codes:sync-trust end -->

`plugins add` resolves and verifies a version as `plugins update` does, and writes the lockfile under the same guard lock. For those failures it reports the `plugins update` codes in the preceding table, and the config and the lockfile stay as they were. It then installs the new entry as `plugins sync` does, and an install failure reports the `plugins sync` code.

Two notices come from the same revocation list. Neither blocks the run, so each leaves it complete. `revocation-list-missing` means that no list was ever fetched on this machine. `revocation-list-stale` means that the cached list is past its `expires`. Both appear in the report of an offline `plugins sync`. `plugins search` prints `revocation-list-stale` only offline. It prints the warning only when the default index that it shows verified under a list past its signed `expires`. The warning follows its other notices, and its exit stays the same. Threat-model.md, section 5.3, gives the freshness rules.

`plugins search` prints its three `index-` notices as `notice[<code>]` lines after its results, one for each index that it could not read fresh. [plugin-index.md](plugin-index.md), section 9, gives the cases. The search also reports `offline-network-needed` (section 1.3) for an index with no cache while offline.

### 3.6 Breaking changes

3.0 carries no deprecation machinery. A breaking change takes effect at a major version, and the release notes list it.

- Minor and patch releases of 3.x make additive changes only (section 3.2). A removal or rename needs a major version.
- Warning periods, deprecated aliases, and flags that emit old output formats do not exist. The one exception is the id of the spelling rule: `core:ste-words.spelling`, qualified or bare, is read as `core:spelling.locale-variant` and reports the info notice `config-renamed-rule`. Slopvac 3.0 rejects removed flags, options and hooks with an error and exit 2. A rule ID in config that no rule has, a removed rule included, is the warning notice `config-unknown-rule`. The notice does not make the run incomplete and does not change its exit status. [`compat/removed-rules.toml`](compat/removed-rules.toml) lists the rule IDs that 3.0 removed.- Plugin `slopvac_api` and code plugin `protocolVersion` follow the same rule. The host loads a plugin whose versions it supports, as section 3.4 describes. A plugin outside that range stays unloaded, and the error names both versions. No grace period applies.

### 3.7 2.x surfaces at 3.0

3.0 invalidates the 2.x surfaces at release. Slopvac has no 2.x compatibility mode.

- A config file with no `schema_version`, or with a 2.x value, is rejected with exit 2. This covers `.slopvac.toml`, `slopvac.toml`, and `[tool.slopvac]` in `pyproject.toml`. The error has the code `config-legacy-version`, names the file, and points to `slopvac migrate`.
- Slopvac lints nothing while the config that every input depends on is a 2.x config: the `--config` file, or the nearest config of the working directory, and each file either one extends. A 2.x config found only under a subdirectory is the exception (config.md, section 2, rule 12). The run exits 2 with the error of that config, leaves out the inputs under it, and lints the other inputs.
- `slopvac migrate` is the only path from 2.x. It previews the changes, rewrites the config with comments kept, updates directive IDs and steering blocks in documents, and compares findings before and after.
- The mapping covers every 2.x setting, including negated globs, category budgets and weights, per-path locale, vocabulary files, and guidance controls. A setting with no 3.0 equivalent produces a `config-legacy-dropped` error in `migrate` and never disappears silently.
- A 2.x flag, option, or hook that 3.0 removes fails with an error and exit 2. The compatibility matrix (compat/matrix.md) lists each one with the disposition `remove`.
- Lint JSON from 3.0 has `schema_version` 3 only. No flag emits the 2.x format.

### 3.8 SDK support

- The Python SDK implements one `protocolVersion` per SDK major version. It supports the protocol versions that the matching host release supports (section 3.4).
- The SDK ships a conformance suite. A plugin in any language can use it, and the example plugin must pass it.
- The SDK validates messages against the published `plugin-protocol` schema, so a protocol mistake shows up in the plugin's own tests.
- SDK releases follow semantic versioning. A minor release can add optional capabilities. A protocol-incompatible change needs an SDK major release (section 3.6).
- An SDK in another language builds on the published JSON Schemas.

### 3.9 Schema source

**Generation.** The files in `schemas/v3/` are generated from the Rust types by the `slopvac-schemas` crate. CI regenerates them and fails on any difference. Edit the Rust types, never the generated files. The conformance corpus under `schemas/v3/conformance/` is hand-written and stays the referee. [The contract README](README.md) states what the Python and Rust implementations must accept and reject, and its exceptions. Each artifact moves to generation in its own change.

**Pattern dialect.** Published patterns assume ECMA-262 with the `u` flag, as JSON Schema 2020-12 section 6.4 recommends, and a validator without Unicode mode may refuse to compile them, which fails closed.

**Additive-only check.** `scripts/contract/schema_compat.py` compares `schemas/v3/*.schema.json` with a baseline and enforces section 3.2. It fails on these changes:

- a removed file, or a changed `$id`
- a removed property or `$defs` entry, at any depth
- a new `required` entry
- a narrowed `type`, `enum` or `const`
- in an output or `both` schema, a new `enum` value or an appended `anyOf` or `oneOf` member at a position without `x-slopvac-extensible: true` (`enum-widened`, `alternative-added`)
- in an output or `both` schema, a widened `type` or a dropped `enum` or `const` (`type-widened`, `enum-widened`)
- in an output or `both` schema, a removed marker (`extensible-removed`)
- in an output or `both` schema, any loosened constraint that the check cannot prove harmless (`constraint-loosened`), such as a lowered `min*` bound, a dropped `required` entry or a removed `additionalProperties` restriction
- in an output or `both` schema, a reference into an `input` file (`input-definition-referenced`)
- a raised `min*` bound or a lowered `max*` bound
- a changed `pattern`
- `additionalProperties` that is newly `false`, or newly a narrower schema

It then validates every `valid/` instance of the baseline corpus against the new schema and fails on any rejection. Added optional properties, new `$defs` entries and new files pass. So do widened enums and appended `anyOf` members in input schemas, and appended `oneOf` members in input schemas that the check proves disjoint from every earlier member. Widened enums or appended alternatives at marked positions pass too. One exception applies: a property added to an object that has `unevaluatedProperties` or `unevaluatedItems`, directly or through its `$ref` target, is reported in every direction and needs an entry in `compat-allow.toml`. Each finding prints as `file:json-pointer: kind: old -> new`. The `kind` is a stable kebab-case code. A code is never reused and never changes meaning (see section 3.5 and `docs/engineering.md`). Exit code 0 means compatible, 1 means a breaking finding, and 2 means a usage or read error, which is never a pass.

**Baseline.** Before the first 3.0 release candidate, the baseline is the pull request's merge-base with `origin/main` (`--base <git-ref>`). This catches accidental breaks in each change. At the release candidate, a snapshot is committed under `schemas/v3/baseline/` and replaces the ref (`--baseline-dir`).

**Limits.** The check fails closed where it cannot decide. Each case below needs an allow entry.

- A `$ref` resolves across every file in `schemas/v3`, on both sides. A change to a shared definition is reported against each referrer, as `file:/properties/p/$ref(common.schema.json#/$defs/D)/minLength`. The output-only findings are the exception when the same definition changed on both sides. They are reported once, at the definition, under the direction of the file that holds it, and the referrer is compared only for its sibling keywords. A retarget, and a reference added or removed, are still reported at the referrer, with the siblings counted as part of the effective restriction. A shared definition that an output schema references therefore belongs in an output or `both` file, and a reference into an `input` file is `input-definition-referenced`. A reference that does not resolve is `unverified`. A schema file without a string `$id` is a read error.
- Proving that a recursive schema and its inlined expansion accept the same instances is out of scope. When a reference was added or removed and the same target recurs, the check stops at that point and reports `unverified`. The corpus re-validation is the backstop.
- `allOf`, `anyOf`, `oneOf` and `prefixItems` compare by position. A list that keeps all its members in another order is `list-reordered`. In a reordered `allOf`, the member conditionals are compared at the parent, so a conditional change there reports `if-changed` at the parent and a `list-reordered` allow entry does not cover it. A reorder that also adds members reports `list-reordered` and then treats each added member as an appended one, so a `list-reordered` allow entry does not hide it. A new `anyOf` or `oneOf`, and an appended `prefixItems` member, are `narrowing-possible`. So is an appended `oneOf` member that the check cannot prove disjoint from every earlier member. The proof uses `type`, `const` or `enum` values, or a shared required property. The last form holds only where the compared schemas and their parent can only be objects. In an output schema an appended `oneOf` member also gets `alternative-added`, and gets `narrowing-possible` only when the check cannot prove it disjoint in that same way. The two differ: `alternative-added` says consumers meet a new variant, and `narrowing-possible` says the member may overlap an old one, so a document that validated can fail `oneOf`. A marker on the `oneOf` covers both for members appended to an existing list. A newly introduced `anyOf` or `oneOf` is always `narrowing-possible`, marked or not, because it adds a constraint.
- A keyword the check does not model is `unverified` when it is added, removed or changed. Only these annotations never count: `description`, `title`, `examples`, `$comment`, `deprecated`, `readOnly` and `writeOnly`. A changed `default` does count, because it changes what consumers see.
- Each added `required` field is its own finding, located by field name, so one allow entry covers one field.
- The check compares `enum` and `const` as JSON values: a Boolean is not a number.
- If the corpus needs a definition that the new schema deleted, the check exits 2.
- A merge-queue entry uses the base commit that the queue built it on as its baseline.

**Allow-file.** `schemas/v3/compat-allow.toml` is the path for a reviewed breaking change. Each `[[allow]]` entry names the `file`, `pointer` and `kind` of one finding, a `reason`, and the reviewer in `approved_by`. Optional `from` and `to` fields bind the entry to one exact transition: it then matches only a finding whose old and new values print as written, such as `false` and `(absent)`. Only the entries that the change adds can go stale. An entry that the baseline's allow file already holds approved a change that has landed, so it never counts as stale. It still suppresses a finding that the baseline also has against itself, unchanged, such as a `$ref` that does not resolve on either side. It suppresses nothing else. So an entry keeps passing after its change reaches the base. A different finding at the same pointer, such as a changed reference, needs a new entry and a new review. An added entry that matches a finding suppresses it. An added entry that matches no finding fails the check, so stale entries cannot pile up. `--allow-file` replaces the tree's allow file. The baseline's allow file is always read from the baseline. The file starts empty.

## 4. Conformance tests

The 3.0 binary must pass these tests. Each runs the installed binary with an isolated home and cache directory. The release is blocked until all pass. Each row is gated except the rows on the ungated list in `tests/contract/test_policies_section4_rows.py`, where each entry gives the reason and the bead that tracks it. A gated row has at least one Rust test under the `conformance::` module path, with the doc comment `/// Conformance: <ID>` on the test. That pytest fails when a gated row has no such test, when an ungated row carries a marker, or when a marker names an ID that the table does not have.

| ID | Test |
|---|---|
| N1 | With the update check disabled, `lint`, `validate`, `rules`, `explain`, `prime`, `claims` and `reference` each make no network connection. |
| N2 | `--offline`, `SLOPVAC_OFFLINE=1`, and `[network] offline = true` each make `plugins sync` exit 2 with the code `offline-plugin-missing` when the cache lacks a plugin. A command with no network path exits 2 with `offline-network-needed`. |
| N3 | `SLOPVAC_OFFLINE=1` with `[network] offline = false` in the config stays offline. The CLI help lists no flag that turns offline mode off. |
| N4 | With a populated cache and a lockfile, `plugins sync --offline` succeeds and verifies digests. |
| N5 | No update check starts under `CI`, `NO_UPDATE_NOTIFIER`, `SLOPVAC_NO_UPDATE_CHECK`, `DO_NOT_TRACK`, `update_check = false`, or `--offline`. The test extends the 2.x test `test_environment_suppression_prevents_refresh_and_notice`. |
| N6 | Machine formats keep stdout free of update notices. `slopvac --version --json` carries the update notice in its `notices` field, and `lint --format json` carries no update notice. |
| N7 | `plugins sync` in CI exits 2 on a missing lockfile or a digest mismatch and leaves the lockfile unchanged. |
| N8 | `sync` and `update` never record trust. Neither command takes `--yes`, and each refuses it. Only `plugins trust` and `SLOPVAC_TRUST` record trust. |
| N9 | `slopvac report` without `--gh --yes` starts no process and sends zero requests, and it prints the full body. With `--gh --yes`, a fake `gh` in a trusted `PATH` directory receives exactly the arguments of the printed command. |
| N10 | The issue body for a run in a directory with a unique marker path and user name contains neither. |
| N11 | A review run with a model provider and `--dry-run` leaves the provider uncalled and prints the payload. A `lint` run leaves every provider uncalled. |
| N12 | A model provider that is untrusted or absent from the config never starts. |
| N13 | Under `CI` or `GITHUB_ACTIONS`, `report consent on` and `report consent off` each exit 2 with `report-ci-refused`, and the state directory stays empty. |
| N14 | On a build that is not a release candidate, `report --gh --unattended` exits 2 with `report-unattended-stable`, starts no `gh` process and leaves the state directory as it was. |
| N17 | A review run that would call a trusted provider, with no `--reviewer-model` and no `[review] model`, exits 2 with `review-model-missing` and starts no process. The same run with `--dry-run` prints the plan and exits 0. |
| R1 | With `SLOPVAC_LOG=trace`, a run over a document with a unique sentinel string logs no copy of the sentinel from the text, matches, front matter, or terms. |
| R2 | The same run over stdin logs `<stdin>` and no temporary path, in logs, errors, and panics. |
| R3 | Paths inside the project root log relative to it. Paths outside log as `<external>/<file name>`. |
| R4 | A token in `GH_TOKEN` and credentials in a registry URL appear in no log, error, or notice. |
| C1 | With stdout piped, no format contains an escape byte. |
| C2 | `NO_COLOR=1`, `--color never`, and `--no-color` each remove all escape codes, including bold and italic, even when `FORCE_COLOR=1` is set. |
| C3 | `--color always` forces color on a pipe, and `--color` wins over `NO_COLOR`. |
| C4 | Every severity and verdict in text output appears as a word. A snapshot test strips all escape codes and compares. |
| C5 | `TERM=dumb` output uses ASCII borders and no cursor controls. |
| H1 | The HTML report passes axe-core with no violations, has `lang="en"`, one `<h1>`, table captions and `scope`, and no remote resource. |
| H2 | The report stylesheet meets the contrast ratios in section 2.3, computed from its variables in both schemes. |
| V1 | Every published schema accepts its conformance instances and rejects the invalid ones. |
| V2 | An artifact with a `schema_version` above the supported range fails with the code, the versions, and the upgrade command when slopvac can prove the install channel, or the releases page otherwise. |
| V3 | A user-written file with an unknown key fails with file, line, and column, and an `x-` key passes. A plugin message with an unknown field is ignored. |
| V4 | A handshake with no common protocol version, a missing required feature, or an unknown capability produces the behavior in section 3.4. |
| V5 | A plugin with an unsupported `slopvac_api` stays unloaded, and the error names both versions. |
| V6 | Every error code in the generated docs is unique and kebab-case, and a later release keeps every code of the earlier one. |
| V7 | A config without `schema_version`, or with a 2.x value, exits 2 with `config-legacy-version` and a pointer to `slopvac migrate`, and lints nothing. A 2.x config in a subdirectory leaves out only the inputs under it; the run still exits 2. |
| V8 | Each removed 2.x flag, option, and hook fails with an error and exit 2. No 2.x JSON format flag exists. |
| V9 | The Python SDK example plugin passes the conformance suite. |
| V10 | Each 2.x setting in the mapping table of [config.md](config.md), section 5.2, maps in `slopvac migrate` as its disposition says, or produces `config-legacy-dropped`. |

The Python 2.x tests that cover current behavior sit in `packages/slopvac-lint/tests/`:

- stdin redaction in text, JSON, and error output: `test_cli.py`.
- update-check opt-outs and machine-format suppression: `test_update_notice.py`.
- piped text output without escape codes, forced-terminal color codes, and `--no-color` without color codes: `test_cli.py`.

`NO_COLOR` has no 2.x test, because 2.x ignores the variable (section 2.1).
