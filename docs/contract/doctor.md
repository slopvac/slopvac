# Slopvac 3.0 doctor

Status: contract for 3.0. Network policy: `policies.md`, sections 1.2, 1.3 and 1.7. The JSON shape is [`doctor-report`](../../schemas/v3/doctor-report.schema.json), and the schema holds the field descriptions.

`slopvac doctor` reports the state of the binary, its configuration and its local data. It answers one question: what does a run on this machine see? It reads local files only, opens no connection, and changes nothing on disk.

## 1. Command line

```text
slopvac doctor [--format text|json | --json] [--config FILE] [--offline]
```

- `--format` defaults to `text`. Both formats print to standard output. `--json` is an alias for `--format json`; it cannot be combined with `--format`.
- `--config FILE` names one configuration file and skips discovery, as it does for `lint`. A relative path is relative to the working directory.
- `--binary` is gone. It named the Vale executable, and 3.0 has no Vale. The option exits 2 with `error[removed-option]`, as the other removed 2.x options do.

The exit code is 0 when `ok` is true and 2 when it is false. Doctor prints the report in both cases, so a script reads the cause from the document. Exit 1 never occurs. The JSON report spells C1 controls and bidirectional characters in a path as `\uXXXX` escapes, as [the lint report](lint-report.md#read-a-report) describes.

## 2. Report

The 2.x report had its own `schema_version` of 1. The 3.0 report uses 3, like every versioned v3 artifact ([README.md](README.md#conventions)). The Python and Vale sections are gone. Sections:

| Key | Content |
|---|---|
| `slopvac` | Version, install method and the command that upgrades it. |
| `platform` | Operating system and architecture. |
| `update` | Whether update checks run, why not, and the cached answer. |
| `offline` | Whether offline mode is on, and which sources turned it on. |
| `config` | Each configuration source with a status. |
| `plugins` | The lockfile status, and each locked plugin with its state and whether it loads. |
| `trust` | The trust store status, the number of plugin approvals and the pinned keys. |
| `routes` | Each hook that the project config routes to a plugin, with its status. Absent when there is none. |
| `reviewers` | Each reviewer agent file that `slopvac setup` manages, with its model. Absent when there is none. |
| `revocations` | The cached revocation list: whether it verifies, when it was issued, fetched and expires. |
| `directories` | The cache, data and state directories. |
| `warnings` | Facts worth acting on that leave `ok` alone. Absent when there is none. |

### 2.1 Update state

The `update.state` value comes from the cache file that the update check writes (policies.md, section 1.2). It is `available` when the cached release is newer than the running version, `current` when it is not, and `unknown` when no readable answer exists or the cached version is not a semantic version. Doctor does not print an answer it cannot compare. Versions compare as semantic versions, so `3.10.0` is newer than `3.9.0`.

`update.checks` is `disabled` when something in section 1.3 of the policies turns the check off. `disabled_by` names the first reason in this order: `offline`, `ci`, `env` (`NO_UPDATE_NOTIFIER`, `SLOPVAC_NO_UPDATE_CHECK` or `DO_NOT_TRACK`) and `config` (`[network] update_check = false`, or a configuration that does not resolve, so no check starts). A disabled check still shows the cached answer.

The text report tells the cases apart that share a JSON value. A cached release older than the running version says that this build is newer, not that it is up to date. A configuration that does not resolve says so, and only `[network] update_check = false` shows as `config`.

A newer release does not make `ok` false.

### 2.2 Offline

`offline.sources` lists every source that turned offline mode on: `flag`, `env` and `config`, in that order. Offline is sticky, so one source is enough, and an empty list means online.

### 2.3 Configuration

Doctor resolves the configuration as `lint` does for the working directory: the `--config` file, or the nearest `slopvac.toml` (config.md, section 2), with every file it extends. `config.sources` lists each file in the order the resolution reads it: the `--config` file or the nearest config first, then each extended file, depth first and in `extends` order. A file that more than one file extends is listed once. A config that a plugin supplies (`<plugin>:<name>`) is not listed. A directory or other non-regular file named `slopvac.toml` is not a config, so the search passes over it.

Each entry has a `layer`, a `file` and a `status`. The layer is `explicit` for the `--config` file, `project` for the nearest config, and `extends` for a file that an `extends` entry names. A 2.x config that the search meets (`.slopvac.toml`, or a `[tool.slopvac]` table in `pyproject.toml`) has the layer `project`. The set of layers can grow.

| Status | Meaning |
|---|---|
| `ok` | The file reads, parses and passes validation. |
| `legacy` | A 2.x file. The error says to run `slopvac migrate`. |
| `missing` | The file does not exist. Only `--config` or an `extends` entry can produce it. |
| `unreadable` | The path is not a regular file, is over 1 MiB, is not valid UTF-8, or cannot be read. |
| `invalid` | The file is not valid TOML, has an unsupported `schema_version`, fails validation, or holds an `extends` entry that the resolution refuses. |

Resolution stops at the first failure, and the files after it in the read order are not read or listed. Each entry keeps its place in the read order. The failing file is the one entry that is not `ok`. A file is checked before the files it extends are read, so every entry read before it is `ok`. A file whose later `extends` entry is refused has already loaded the files that its earlier entries name. Those files follow it in the list and are `ok`. A file that an `extends` entry names and that cannot be read gets the status itself, and the file that names it stays `ok`. An `extends` entry that loops, that passes an `extends` budget (policies.md, section 1.9) or that names a plugin config that is not available makes the file that holds it `invalid`.

The `error` text is one of these fixed messages. It holds no file content and no accepted values. `<line>` is the one-based line of the first problem in the file. The hint ``run `slopvac lint --config <entry config path> .` `` is fixed text: `<entry config path>` stays as written. It stands for the first entry of the list, the `explicit` or `project` file, and not for the file that holds the problem. A file that an `extends` entry names can sit outside the entry config's directory. A loop or a budget also belongs to the chain that the entry config starts. So pass the entry config to `--config`, not the failing file. The failing file's own path is in its entry's `file`, redacted as policies.md, section 1.7 requires.

| Case | `error` |
|---|---|
| The file does not exist. | `file not found` |
| The file is over 1 MiB. | `larger than 1048576 bytes` |
| The file is not valid UTF-8. | `not valid UTF-8` |
| Any other read failure. | `cannot read the file` |
| A 2.x file. | ``2.x configuration: run `slopvac migrate` `` |
| Not valid TOML. | `` not valid TOML (line <line>): run `slopvac lint --config <entry config path> .` `` |
| The TOML parser failed on the file, so no line caused it. The source is `invalid`, and doctor exits 2 like any other refused file. | `the TOML parser failed on this file` |
| An unsupported `schema_version`. | `` unsupported schema_version: run `slopvac lint --config <entry config path> .` `` |
| An unknown key. | `` unknown key (line <line>): run `slopvac lint --config <entry config path> .` `` |
| Any other validation failure. | `` invalid configuration (line <line>): run `slopvac lint --config <entry config path> .` `` |
| The `extends` entries form a loop. | `` the `extends` entries form a loop (line <line>): run `slopvac lint --config <entry config path> .` `` |
| An `extends` budget is passed. | `` the `extends` chain is over its budget (line <line>): run `slopvac lint --config <entry config path> .` `` |
| An `extends` entry names a plugin config that is not available. | `` an `extends` entry names a plugin config that is not available (line <line>): run `slopvac lint --config <entry config path> .` `` |

A file that an `extends` entry names and that cannot be read shows `file not found` when it does not exist, the size message when it is too large, and `cannot read the file` for any other cause. An entry that is not `ok` also has a `code`: the code a run reports for the same failure, such as `config-invalid-type` or `config-extends-cycle`. It names the cause that the fixed message leaves out, holds no file content, and is absent from an `ok` entry. A report from an earlier 3.0 build can lack it, so the schema keeps it optional; this build gives it on every entry that is not `ok`. The text line ends with the code in brackets. `config.ok` is true when every source has status `ok`. A project with no source runs on the defaults, and `config.ok` is true.

### 2.4 Plugins and trust

The lockfile is `.slopvac/plugins.lock` in the directory of the configuration file, or in the working directory if the search finds none. `plugins.lockfile.status` is `absent` when there is no lockfile, which is not a problem. It is `invalid` when the file does not parse, and `unreadable` when the file or the plugin store cannot be read. The `invalid` error holds the location only, such as `invalid value at /plugins/0/digest`, or `not a valid lockfile` for a syntax error. It repeats nothing the file said, because a parser message can echo a rejected value. A pointer segment that is not a lockfile key or an array index shows as `*`.

Each entry in `plugins.items` has the plugin `id`, `version` and `kind` (`data` or `code`), and a `state`: `recorded`, `in-place`, `tampered` or `not-installed`. Doctor reports the state without repairing it. `plugins sync` repairs a tampered plugin. A project directory that a load reads in place is `in-place` whatever it holds, because the lock pins its path and not its content: an edit to it shows in `load`, not in the state. The schema keeps `changed` for older reports, made when doctor compared such a directory with a lock digest. Doctor reports such a directory as `in-place` instead.

An entry whose state is `recorded` or `in-place` also has a `load`. Doctor loads the plugin, and each plugin that it requires, as a `lint` run whose root config lists that plugin alone (config.md, section 1.3.1). The load checks the same things as in a run: the lock, the store, the pinned keys, the cached revocation list, trust and `SLOPVAC_TRUST`. It also checks every budget and refuses rule ids and taggers that collide with the built-in ones. It reads files only. `load.status` is `loaded` when the load succeeds, and `code` is then null. It is `refused` when the load fails, and `code` is the code a run reports for the refusal, such as `plugin-untrusted` or `plugin-revoked`. Doctor checks each plugin on its own, whether a config lists it, so a plugin that collides only with another plugin still shows `loaded`. An entry in any other state has no `load`, because its state already says why it cannot load. The set of statuses can grow.

Doctor reads the cause of a refusal from the loader, not from its code. A plugin awaits trust when the only cause is a code plugin with no recorded approval, which `plugins trust` would clear. That code plugin is the plugin itself or one it requires. Its load is `refused` with the code `plugin-untrusted`. Awaiting trust is a normal state, so it does not make `ok` false. The text line says `awaiting trust` and names the `plugins trust` command for that code plugin. A data plugin with no recorded approval awaits trust in the same way, and the line names `plugins trust` for the data plugin itself, because `plugins trust` covers data plugins too. For a data plugin that requires an untrusted code plugin, the line names that code plugin.

Every other cause is a refusal that makes `ok` false, and doctor exits 2. Examples are a plugin file that does not load, a rule id that collides, a revoked plugin and a signature that does not verify. A code plugin whose launch no trust can cover is a refusal too, such as one whose program is missing. A run reports it as `plugin-untrusted`, but `plugins trust` cannot record it. The text line of a refusal says `refused` with the code and gives no trust advice.

A refusal whose cause is a lock entry below its provenance floor also gives the load's own sentence, which names the remedy, on the indented line directly under it. The remedy depends on the cause. An entry that now has another source, registry host or namespace names `slopvac plugins sync --allow-provenance-downgrade`. An OCI entry that lost its signature names no flag, because sync refuses an unsigned OCI entry with the flag too. Its sentence tells the user to restore the lock entry that records the verified signature. An OCI entry can also keep its signature while its source is no longer a valid reference with a tag or digest. Its sentence names no flag either, because sync rejects that reference with the flag too, and tells the user to correct or restore the lock entry's source. `lint` prints the same sentence for the same cause.

Doctor reads the trust file like every other project file: without blocking, only as a regular file, and under the 8 MiB limit of the store. A missing file is `absent`. A permission error, a non-regular file, an oversize file or a damaged file is `unreadable`. `trust.trusted_plugins` counts the approvals in the trust store. `trust.pinned_keys` lists each pinned key with the registry host it is pinned for, its namespace and the SHA-256 fingerprint of its key. Pins are scoped by registry host and namespace (plugins.md, section 7), so one namespace can appear once for each host. The list is sorted by host, then namespace. The `registry` field is optional in the schema and never `null`, so a report from an older build still validates. This build always sets it, in canonical form: the host in lowercase, a port of 1 to 65535 without leading zeros, and no port when it is the default 443, so `Registry.Example.COM:05000` and `registry.example.com:5000` name one scope. A host is at most 253 bytes. Doctor prints no stored text as it stands. It parses each stored key and derives the fingerprint itself, so a stored fingerprint that disagrees fails. The namespace must match `^[a-z][a-z0-9-]{0,63}$`, and the registry must be a host name with an optional port, printed in lowercase. A store with an invalid pin is `unreadable` with the fixed error `the trust store holds an invalid pinned key`, and `pinned_keys` is empty.

`routes` lists each route of the project config: each `[formats]` mapping to a plugin hook, then each `[hooks]` entry (config.md, section 1.3.4). An entry has the manifest `kind` of the hook, the `hook` as `<plugin>:<hook>`, a `status` and a `code`. Doctor checks a route with the checks a run makes before it lints, and starts no plugin. The status names the check that fails:

- `unclaimed`: a run does not load the plugin. The cause is that the config neither lists it nor lists a plugin that requires it, or that the manifest does not declare the hook with the route's kind and claim. A plugin that is locked and trusted but no longer listed is `unclaimed`.
- `not-installed`: the plugin is not locked or installed.
- `offline-refused`: the plugin declares network use and the run is offline.
- `untrusted`, `revoked` or `hash-mismatch`: its trust hash is not authorized, the revocation list names it, or its tree differs from the lock or from what trust recorded.
- `unsupported`: every other check passes, but slopvac does not call a hook of the route's kind yet, so a run stops with `config-hook-unsupported`.
- `refused`: a check refuses the route with a code that no other status names, such as `trust-env-invalid` for a malformed `SLOPVAC_TRUST`, or `config-budget-exceeded` for a config that routes the hooks of more than 8 code plugins. `code` is the code a run reports for the refusal.
- `ready`: every check passes, and the plugin may start.

A run checks the limit on live plugin hosts (policies.md, section 1.9) before any route, so a config whose routes reach more code plugins than the limit allows stops every `lint` run with `config-budget-exceeded`. Doctor then reports each route that `lint` calls as `refused` with that code. A reporter route keeps its own status, because its host starts only when a run selects it.

`code` is null for every status except `refused`. A route that is `ready`, `untrusted` or `offline-refused` needs no repair. Every other status makes `ok` false. The set of statuses can grow.

`ok` is false when any of these holds:

- `config.ok` is false.
- The lockfile status is `invalid` or `unreadable`.
- A plugin is `tampered`.
- The load refuses a plugin for a cause other than awaiting trust.
- The trust store is `unreadable`.
- A route's status is other than `ready`, `untrusted` or `offline-refused`.
- The revocation list cache is `invalid` (section 2.8).

### 2.5 Directories

`directories` has `cache`, `data` and `state`. Each entry gives the `path`, the `source` of the choice (an environment variable name, `default` or `unresolved`), whether it exists, and the total size of the regular files below it. The size walk stops after 10000 entries. It then sets `truncated`, so `bytes` is a lower bound. Links are not followed.

The `path` holds no absolute path:

- The working directory itself shows as `.`, and a directory below it shows relative to it. Below means where the directory resolves, links followed, as the size walk reads it. A directory whose place cannot be told for certain, such as one with `..` after a part that does not exist, counts as outside.
- Any other directory shows its location as its source spells it: `$SLOPVAC_CACHE_DIR`, `$XDG_CACHE_HOME/slopvac` (and the same for the other two variables), or the home default with `~`, such as `~/.local/state/slopvac`.
- A directory shows `<unresolved>` when no home can be found to derive it from.

The cache directory is `SLOPVAC_CACHE_DIR` when set and not empty. Otherwise each location follows the XDG base directory specification. An `XDG_*` variable counts only when it holds an absolute path:

| Directory | Location |
|---|---|
| cache | `$XDG_CACHE_HOME/slopvac`, else `~/.cache/slopvac` |
| data | `$XDG_DATA_HOME/slopvac`, else `~/.local/share/slopvac` |
| state | `$XDG_STATE_HOME/slopvac`, else `~/.local/state/slopvac` |

`~` is `HOME`, or the home directory of the account when `HOME` is unset or empty. Doctor resolves each directory with the same function as the plugin commands, so it reports the stores and the revocation cache that those commands use.

The same locations apply on macOS and under WSL. 3.0 has no native Windows build.

The data directory is the plugin store, and the state directory holds the trust store.

### 2.6 Reviewer agents

`reviewers` lists each reviewer agent file that `slopvac setup` wrote and still marks as its own, in harness order. A file without the slopvac marker belongs to the user and is not listed, and a file over 1 MiB is skipped unread. Each entry has the `harness`, the `file`, `model_set` and `model`. `model_set` is false when the `model:` line is absent, commented out or `inherit`, so the harness picks the model. `model` is the value when it is a printable model name (`^[A-Za-z0-9][A-Za-z0-9._:/@+#-]{0,127}$`), and null otherwise. Doctor reads the files through the agents library and changes none.

When the agents library returns an error for the project root, such as an unsafe root, the list is empty. Doctor does not list a reviewer path that the library cannot read, such as a link or a file that is not regular. That path hides no other reviewer.

Each reviewer whose `model_set` is false adds the warning `doctor-reviewer-model-unset`, and each path that cannot be read adds `doctor-reviewer-unreadable`. Neither makes `ok` false.

### 2.7 Warnings

`warnings` lists facts that need no repair for a run to work but that the user may want to act on. Each entry has a stable `code` and a `message` with no absolute path and no file content. The `ok` rule of section 2.4 names no warning, so a warning leaves `ok` and the exit code as they are. The text report prints each one as `warning[<code>]: <message>` before the verdict line. The set of codes can grow:

| Code | Cause |
|---|---|
| `doctor-reviewer-model-unset` | A reviewer agent sets no model (section 2.6). |
| `doctor-reviewer-unreadable` | A reviewer agent path cannot be read, so its model is not checked (section 2.6). |
| `revocation-list-missing` | No revocation list has been fetched on this machine (section 2.8). |
| `revocation-list-stale` | The cached revocation list is past its signed `expires`. |
| `doctor-revocations-expiring` | The cached list expires in fewer than 7 days. |

### 2.8 Revocation list

`revocations` reports the cached revocation list in the state directory (threat-model.md, section 5.3). Doctor reads the cache only and never fetches the list, so live reachability is not part of the report. The read verifies the signed list against the release root compiled into the binary, as every spawn does. Doctor's own check opens the cache once, without blocking and without following a link, and reads the list from that open file, never from the path again. A path that is not a regular file, a symlink included, is `invalid` and does not hang that check. The load of each installed plugin (section 2.4) runs before it and reads the cache as a run does. A report from an earlier 3.0 build can lack the section, so the schema keeps it optional; this build always gives it, as an object.

| Status | Meaning |
|---|---|
| `ok` | A list the release root signed, up to and including the instant of its signed `expires`. |
| `expired` | Such a list after its `expires`. A run uses it and prints a notice. |
| `absent` | No list was ever fetched, or no state directory can be derived. |
| `invalid` | The cache cannot be opened or read, is over 3 MiB, is not in the cache format (an invalid unsigned `fetched_at` included), does not hold a list the release root signed or is not a regular file. It makes `ok` false. |

A run also refuses a cache that it cannot open or read, or that fails the size, format or signature check. Every plugin spawn and every offline sync then exits 2. A verified online refresh can replace a damaged cached list. The refresh refuses a damaged cache whose rollback floor is unusable too; `revocation-cache-invalid` in policies.md, section 3.5, gives the recovery.

A symlink is a case that only doctor refuses. The cache reader of a run follows a symlink and opens the file it names, so a symlink to a valid cache is `invalid` here while a run reads that list.

`issued` and `expires` are the signed times of the list. `fetched_at` is the time of the fetch, which the cache keeps beside the list unsigned, for display only. `days_left` is the whole days from the run to `expires`, rounded down and negative once it has passed. All four are null without a list. `error` is a fixed message for `invalid` and null otherwise. The set of statuses can grow.

## 3. Redaction

A path in the report is relative to the working directory, or `<external>/<file name>` outside it (policies.md, section 1.7). The separator is `/` on every platform. Messages hold no absolute path and no file content. A per-user directory is the exception: it shows its location spelled from its source (section 2.5), because `<external>/slopvac` would print the same for all three. That spelling holds a variable name or `~`, never the value.

## 4. Build status

The directory locations come from the shared resolver in `slopvac-fs`, the same one the plugin store and the trust store use.

## 5. Conformance

The corpus is `schemas/v3/conformance/doctor-report/`. The binary tests in `crates/slopvac/tests/it/doctor.rs` validate every document they capture against the schema. They cover the rows `cmd:doctor`, `opt:doctor:--format`, `opt:doctor:--binary` and `opt:doctor:--config` of the compatibility matrix.
