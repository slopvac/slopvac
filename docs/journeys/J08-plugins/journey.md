---
id: J08
title: Add, trust and publish plugins
version: 1
status: draft
last_reviewed: 2026-12-13
actors: [cli-user, plugin-author]
surfaces: [plugins]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory, docs/contract/plugins.md, docs/contract/plugin-index.md, docs/contract/threat-model.md, docs/reference/cli.md, CHANGELOG.md]
---

## Goal

A user adds data plugins and code plugins to a project, and a plugin author creates, tests and builds one. Done means the plugin files and the trust store hold the documented state after each subcommand that this journey runs (the adds and syncs are retired, G9 to G16), and each refusal reports its documented code and exit 2 (exit 1 for a problem in a plugin file).

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test. The steps use `$VENV`, `$SLOPVAC` and `$JROOT` from that recipe.
- P2: `JLIB` holds the absolute path of `docs/journeys/lib/sv.sh` in the checkout under test. The steps source it. It defines `sv_run LABEL OUT CMD...`, which runs `CMD` with standard output and standard error in the file `OUT`, prints `LABEL exit=N` (`exit=N` for an empty label) and never stops the `set -e` session. A step filters `OUT` after it, so a pipe never hides the exit status of the CLI.
- P3: Steps S1 to S4, S12a and S13 to S17 run in order. S5 to S12, S16a and S18 are retired. The steps share one project directory, `$JROOT/work/j08/p`, which holds a `slopvac.toml` that has only `schema_version = 3`. This block creates it:

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
J="$JROOT/work/j08"; rm -rf "$J"; mkdir -p "$J/p"; cd "$J/p"; git init -q
printf 'schema_version = 3\n' > slopvac.toml
```

- P4: No step reaches the network or runs `plugins publish` (S17). The retired steps S5 to S12, S16a and S18 did, or depend on a step that did, and G7 and G9 to G16 record why they do not run. No remaining step runs `plugins add` or `plugins sync`.

- P5: Step state: shared. All steps of this journey run in one session, in the order of the step list, after the setup blocks of the preconditions. A step reads what the setup blocks and earlier steps created, so a step run alone in a new session can fail or give a wrong result. To re-check one step, run the journey again from S1.

## Steps

### S1 — Start with the built-in core only {#S1}

- **Do:** list the plugins of a new project.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
sv_run "" o.txt "$SLOPVAC" plugins list; cat o.txt
test -e .slopvac && echo "LOCK DIR CREATED" || echo "no .slopvac"
```

- **Expect:** the run prints `exit=0` and one line that starts with the word `core` and ends with `: built in`. The core version in that line equals the binary version, `3.0.0-rc.N`. The last line is `no .slopvac`.
- **Expect (negative):** a list run writes no lock file and no `.slopvac` directory.
- **Trace:** `docs/contract/plugins.md` section 9 (the built-in core is never in the lockfile; `plugins list` shows it with the binary's version).

### S2 — Create, validate and test a data plugin {#S2}

- **Do:** create a data plugin in `plug/demo-data`, read its files, then validate and test it.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
sv_run new o.txt "$SLOPVAC" plugins new demo-data --dir plug/demo-data; cat o.txt
find plug/demo-data -type f | sort
cat plug/demo-data/slopvac-plugin.toml
sv_run validate o.txt "$SLOPVAC" plugins validate plug/demo-data; cat o.txt
sv_run test o.txt "$SLOPVAC" plugins test plug/demo-data; cat o.txt
ls .slopvac 2>&1 | head -1
```

- **Expect:** `new exit=0`, and the plugin holds exactly three files: `slopvac-plugin.toml`, one file under `categories/`, and `CHANGELOG.md`. The manifest holds `id = "demo-data"`, `version = "0.1.0"`, `kind = "data"` and `slopvac_api = 1` (the highest API of this build). `validate exit=0` with a line that holds `valid` and `rules: 1`. `test exit=0` with a summary of `4 passed, 0 failed, 0 incomplete`. The last line reports that `.slopvac` does not exist.
- **Expect (negative):** the authoring commands create no `.slopvac` directory and read no lock, store or trust store, though the project has a `slopvac.toml`.
- **Trace:** `docs/contract/plugins.md` section 8 (`plugins new`, `validate`, `test`: the three files; no lockfile, store or project config).

### S3 — Refuse invalid authoring inputs {#S3}

- **Do:** create a plugin with an invalid id, into a directory that is not empty, and with `--kind code`. Validate a directory that does not exist, a manifest that targets an unknown API, and a manifest with the id `core`.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
sv_run "badid" o.txt "$SLOPVAC" plugins new Bad --dir plug/bad; head -1 o.txt
sv_run "exists" o.txt "$SLOPVAC" plugins new demo-data --dir plug/demo-data; head -1 o.txt
sv_run "code" o.txt "$SLOPVAC" plugins new demo-code --kind code --dir plug/nocode; head -1 o.txt
test -e plug/bad -o -e plug/nocode && echo "FILES WRITTEN" || echo "nothing written"
sv_run "missing" o.txt "$SLOPVAC" plugins validate plug/nonexist; head -1 o.txt
mkdir -p plug/api9 plug/idcore
printf 'schema_version = 3\nid = "api9"\nversion = "0.1.0"\nslopvac_api = 9\nkind = "data"\n[provides]\ncategories = []\n' > plug/api9/slopvac-plugin.toml
printf 'schema_version = 3\nid = "core"\nversion = "0.1.0"\nslopvac_api = 1\nkind = "data"\n[provides]\ncategories = []\n' > plug/idcore/slopvac-plugin.toml
sv_run "api9" o.txt "$SLOPVAC" plugins validate plug/api9; head -1 o.txt
sv_run "idcore" o.txt "$SLOPVAC" plugins validate plug/idcore; head -1 o.txt
```

- **Expect:** `badid exit=2` with `error[plugin-id-invalid]`, `exists exit=2` with `error[plugin-dir-exists]`, `code exit=2` with `error[plugin-kind-unsupported]`, and the line `nothing written`. `missing exit=2` with `error[plugin-dir-unreadable]`. `api9 exit=1` with `error[plugin-api-unsupported]`. `idcore exit=1` with a `plugin-invalid` error that names the reserved id `core`.
- **Expect (negative):** no refused `new` call writes or replaces a file, and the existing `plug/demo-data` keeps its three files.
- **Trace:** `docs/contract/plugins.md` section 8 (the refusal table of `plugins new`; the exit table of `plugins validate`: 1 for a plugin problem, 2 when the check cannot run), section 9 (`core` is reserved).

### S4 — Report a failing case and an unreadable rule file {#S4}

- **Do:** copy the plugin and break it twice: a test case that wants two findings where the rule gives one, and a rule file that is not valid JSON.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
rm -rf plug/badcase plug/badjson
cp -R plug/demo-data plug/badcase; cp -R plug/demo-data plug/badjson
sed -i.bak 's/"want": 1/"want": 2/' plug/badcase/categories/words.json; rm plug/badcase/categories/words.json.bak
printf '{\n' > plug/badjson/categories/words.json
sv_run "test" o.txt "$SLOPVAC" plugins test plug/badcase; cat o.txt
sv_run "validate" o.txt "$SLOPVAC" plugins validate plug/badjson; head -1 o.txt
sv_run "testjson" o.txt "$SLOPVAC" plugins test plug/badjson; head -1 o.txt
```

- **Expect:** `test exit=1`. The output names the failing case (`want 2`, `got 1`) and ends with `3 passed, 1 failed, 0 incomplete`. `validate exit=1` with `error[plugin-invalid]` that names `categories/words.json`. `testjson exit=2` with the same file named, because a plugin that does not load cannot run its cases.
- **Trace:** `docs/contract/plugins.md` section 8 (`plugins test` exit 1 when a case fails, exit 2 when the plugin does not load; `plugins validate` exit 1 for a file problem).

### S12a — Read the help of the trust command {#S12a}

- **Do:** print the help of `plugins trust`, and search it for a claim that the command refuses.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
sv_run "help" o.txt "$SLOPVAC" plugins trust --help; head -2 o.txt
grep -c 'refuses' o.txt || true
```

- **Expect:** `help exit=0`. The first line describes recording trust for the content hash of a code plugin. The help does not say that the command refuses, so the count is `0`, because `docs/contract/plugins.md` section 8 says that the command records trust.
- **Trace:** `docs/contract/plugins.md` section 8 (`plugins trust` records trust for the trust hash of a code plugin), `docs/reference/cli.md` (generated from the help text).

### S13 — Pin a publisher key {#S13}

- **Do:** write two public key files and their fingerprints. Pin the first key for the namespace `acme`. Pin it again. Pin the second key for the same namespace, then for another registry host.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
"$VENV/bin/python" - <<'PY'
import base64, hashlib
for name, seed in (("k1", b"a"), ("k2", b"b")):
    raw = b"Ed" + hashlib.sha256(seed).digest()[:8] + hashlib.sha256(seed + b"pk").digest()
    open(name + ".pub", "w").write("untrusted comment: minisign public key\n" + base64.b64encode(raw).decode() + "\n")
    open(name + ".fp", "w").write(hashlib.sha256(raw).hexdigest())
PY
F1=$(cat k1.fp); F2=$(cat k2.fp)
sv_run "pin" o.txt "$SLOPVAC" plugins pin acme "$F1" --key k1.pub; cat o.txt
sum1=$(shasum -a 256 "$XDG_STATE_HOME/slopvac/trust.json")
sv_run "again" o.txt "$SLOPVAC" plugins pin acme "$F1" --key k1.pub; head -1 o.txt
[ "$sum1" = "$(shasum -a 256 "$XDG_STATE_HOME/slopvac/trust.json")" ] && echo "store unchanged"
sv_run "second" o.txt "$SLOPVAC" plugins pin acme "$F2" --key k2.pub; head -1 o.txt
sv_run "other" o.txt "$SLOPVAC" plugins pin acme "$F2" --key k2.pub --registry example.com; head -1 o.txt
"$VENV/bin/python" -c 'import json,os; d=json.load(open(os.environ["XDG_STATE_HOME"]+"/slopvac/trust.json")); print(sorted((p["registry"], p["namespace"]) for p in d["pins"]))'
```

- **Expect:** `pin exit=0` and a line that names the namespace `acme`, the host `ghcr.io` and the fingerprint of the first key. `again exit=0` and `store unchanged`. `second exit=2` with `error[namespace-bound]`. `other exit=0`. The last line is `[('example.com', 'acme'), ('ghcr.io', 'acme')]`.
- **Expect (negative):** the refused second pin leaves the first pin as it was.
- **Trace:** `docs/contract/plugins.md` section 8 (a pin binds a key to the pair of host and namespace; the same key twice changes nothing; a pair with another key gives `namespace-bound`) and section 12 (K10, K14).

### S14 — Refuse invalid pins {#S14}

- **Do:** pin with the wrong fingerprint, with a key file that does not exist, with a reserved namespace, with a fingerprint in the wrong form and without `--key`.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
F1=$(cat k1.fp); F2=$(cat k2.fp)
before=$(shasum -a 256 "$XDG_STATE_HOME/slopvac/trust.json")
sv_run "mismatch" o.txt "$SLOPVAC" plugins pin newns "$F2" --key k1.pub; head -1 o.txt
sv_run "missing" o.txt "$SLOPVAC" plugins pin newns "$F1" --key missing.pub; head -1 o.txt
sv_run "slopvac" o.txt "$SLOPVAC" plugins pin slopvac "$F1" --key k1.pub; head -1 o.txt
sv_run "core" o.txt "$SLOPVAC" plugins pin core "$F1" --key k1.pub; head -1 o.txt
sv_run "badfp" o.txt "$SLOPVAC" plugins pin newns ABCD --key k1.pub; head -1 o.txt
sv_run "nokey" o.txt "$SLOPVAC" plugins pin newns "$F1"; head -1 o.txt
[ "$before" = "$(shasum -a 256 "$XDG_STATE_HOME/slopvac/trust.json")" ] && echo "store unchanged"
```

- **Expect:** `mismatch exit=2` with `error[key-fingerprint-mismatch]`. `missing exit=2` with `error[key-invalid]`. `slopvac exit=2` and `core exit=2`, each with `error[namespace-reserved]`. `badfp exit=2` and `nokey exit=2`, each with `error[usage]`. The last line is `store unchanged`.
- **Expect (negative):** no refused pin writes the trust store.
- **Trace:** `docs/contract/plugins.md` section 8 and section 12 (K11, K12, K13, K15).

### S15 — Refuse invalid rotations {#S15}

- **Do:** rotate a pinned namespace with a statement that is not a rotation statement, and rotate a reserved namespace.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
F2=$(cat k2.fp)
before=$(shasum -a 256 "$XDG_STATE_HOME/slopvac/trust.json")
printf 'not a statement\n' > st.txt
sv_run "invalid" o.txt "$SLOPVAC" plugins rotate acme "$F2" --statement st.txt --old-signature st.txt --new-signature st.txt; head -1 o.txt
sv_run "reserved" o.txt "$SLOPVAC" plugins rotate core "$F2" --statement st.txt --old-signature st.txt --new-signature st.txt; head -1 o.txt
[ "$before" = "$(shasum -a 256 "$XDG_STATE_HOME/slopvac/trust.json")" ] && echo "store unchanged"
```

- **Expect:** `invalid exit=2` with `error[rotation-invalid]`. `reserved exit=2` with `error[namespace-reserved]`. The last line is `store unchanged`.
- **Expect (negative):** a refused rotation leaves the pin as it was.
- **Trace:** `docs/contract/plugins.md` section 8 and section 12 (K13, K18).

### S16 — Build the artifact {#S16}

- **Do:** copy the data plugin to `plug/demo-build`, and build the copy for a repository. Build it without `SOURCE_DATE_EPOCH`, with a namespace `core`, with a tag in `--to`, and with a short key id. Then build it twice with the same inputs and compare the layout.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
rm -rf plug/demo-build; cp -R plug/demo-data plug/demo-build
T=oci://ghcr.io/acme/demo-data; K=0123456789abcdef
sv_run "noepoch" o.txt env -u SOURCE_DATE_EPOCH "$SLOPVAC" plugins build plug/demo-build --to "$T" --key-id "$K"; head -1 o.txt
sv_run "core" o.txt env SOURCE_DATE_EPOCH=1700000000 "$SLOPVAC" plugins build plug/demo-build --to oci://ghcr.io/core/demo-data --key-id "$K"; head -1 o.txt
sv_run "tag" o.txt env SOURCE_DATE_EPOCH=1700000000 "$SLOPVAC" plugins build plug/demo-build --to "$T:1" --key-id "$K"; head -1 o.txt
sv_run "keyid" o.txt env SOURCE_DATE_EPOCH=1700000000 "$SLOPVAC" plugins build plug/demo-build --to "$T" --key-id 12; head -1 o.txt
test -e plug/demo-build/target && echo "LAYOUT FROM REFUSED BUILD" || echo "no layout yet"
sv_run "build" o.txt env SOURCE_DATE_EPOCH=1700000000 "$SLOPVAC" plugins build plug/demo-build --to "$T" --key-id "$K"; cat o.txt
b1=$sv_rc
h1=$(cd plug/demo-build/target/plugin && find . -type f | sort | xargs shasum -a 256 | shasum -a 256)
cat plug/demo-build/target/plugin/statement.json; echo
sv_run "rebuild" o.txt env SOURCE_DATE_EPOCH=1700000000 "$SLOPVAC" plugins build plug/demo-build --to "$T" --key-id "$K"; head -1 o.txt
b2=$sv_rc
h2=$(cd plug/demo-build/target/plugin && find . -type f | sort | xargs shasum -a 256 | shasum -a 256)
[ "$b1" = 0 ] && [ "$b2" = 0 ] && [ "$h1" = "$h2" ] && echo "layout identical"
sv_run "validate" o.txt "$SLOPVAC" plugins validate plug/demo-build; head -1 o.txt
```

- **Expect:** `noepoch exit=2` with `error[plugin-build-epoch-required]`, `core exit=2` and `tag exit=2` with `error[plugin-destination-invalid]`, `keyid exit=2` with `error[plugin-key-id-invalid]`, and the line `no layout yet`. `build exit=0` and the layout holds `oci-layout`, `index.json`, `statement.json` and blobs under `blobs/sha256/`. The statement is one line of JSON with `"namespace":"acme"`, `"keyId":"0123456789ABCDEF"`, `"id":"demo-data"`, `"version":"0.1.0"` and `"notBefore":"2023-11-14T22:13:20Z"`. `rebuild exit=0` and `layout identical`, which the step prints only when both builds exit 0 and the two layouts have the same digest. `validate exit=0` after the build: the `target` directory of the layout is not a file of the plugin.
- **Expect (negative):** a refused build writes no layout, and the build signs nothing: the layout holds no signature file.
- **Trace:** `docs/contract/plugins.md` section 8 (`plugins build`: the refusal table, the statement fields, a byte-identical layout for the same inputs, and `validate` and `build` list files by one rule that passes over `target`).

### S17 — Publish the artifact {#S17}

- **Do:** this step does not run. `plugins publish` pushes to a registry, and the campaign never pushes.
- **Expect:** none. The step is `blocked` with triage `environment`: publish to a remote is outside the release-validation brief. The refusals of `plugins publish` (`signature-invalid`, `plugins-publish-destination-differs`, `offline-network-needed`) stay a Known gap (G1).
- **Trace:** `docs/contract/plugins.md` section 8 (`plugins publish`).

### S19 — Run the online plugin commands, with egress denied {#S19}

- **Do:** in an empty project, run `plugins sync`, `plugins search`, `plugins outdated` and `plugins update` under `"$DENY"`, with `SLOPVAC_OFFLINE` and the update guard unset. Each run also unsets the inputs of the OCI client that name credentials (`XDG_RUNTIME_DIR`, `REGISTRY_AUTH_FILE`, `GITHUB_TOKEN`, `SLOPVAC_OCI_USER` and `SLOPVAC_OCI_TOKEN`) and points `DOCKER_CONFIG` at an empty directory, so no credential helper of the host runs. `HOME` and `XDG_CONFIG_HOME` already point into `$JROOT`.

```sh
. "$JLIB"
cd "$JROOT/work/j08"; rm -rf p19; mkdir p19; cd p19
printf 'schema_version = 3\n' > slopvac.toml
mkdir -p "$JROOT/docker-empty"
OC() { env -u SLOPVAC_OFFLINE -u SLOPVAC_NO_UPDATE_CHECK -u XDG_RUNTIME_DIR -u REGISTRY_AUTH_FILE -u GITHUB_TOKEN -u SLOPVAC_OCI_USER -u SLOPVAC_OCI_TOKEN DOCKER_CONFIG="$JROOT/docker-empty" "$DENY" "$SLOPVAC" "$@"; }
sv_run "sync" sv.out OC plugins sync; head -1 sv.out | cut -c1-60
sv_run "search" sv.out OC plugins search terms; head -1 sv.out | cut -c1-60
sv_run "outdated" sv.out OC plugins outdated; wc -c < sv.out
sv_run "update" sv.out OC plugins update; head -1 sv.out | cut -c1-12
```

- **Expect:** `sync exit=2` and the line `error[revocation-list-unavailable]`, because the revocation list cannot be fetched and no cache exists. `search exit=2` and the line `notice[index-revocations-unavailable]`. `outdated exit=0` and an output of 0 bytes, because the project pins no plugin. `update exit=2` and a line that starts with `error[`. An exit of 125 means the sandbox failed, and the step is `blocked` with triage `environment`.
- **Expect (negative):** no run exits 0 with a listing, installs a plugin, or leaves `.slopvac` or a cache file with an index in the project. No run reaches a registry.
- **Trace:** `docs/contract/plugins.md` section 4 (`plugins update`, the revocation refresh), `docs/contract/policies.md` (`revocation-list-unavailable`, `index-revocations-unavailable`), `docs/contract/plugin-index.md` section 9.

## Success criteria

- SC1: The refusals of S3, S14, S15 and S16 give the exit code and the code that each Expect names, and 0 files change in the trust store (S14, S15) or the plugin directory (S3, S16).
- SC2: After S13 the user's trust file holds exactly 2 pins, `('example.com', 'acme')` and `('ghcr.io', 'acme')`.
- SC3: Retired with S10 (G14).
- SC4: S16 gives two layouts with the same digest from the same inputs, and both builds exit 0.
- SC5: No step runs `plugins publish` or `plugins add`, and no step reaches the network. Step S19 runs `plugins sync` only under `"$DENY"`, and it ends with exit 2 for `sync`, `search` and `update`.

## Known gaps

- G1: `plugins publish` is never run: the campaign pushes to no registry (S17). The refusals before the network, and the push itself, are open. Unconfirmed.
- G2: A successful `plugins rotate` needs a rotation statement that two minisign keys sign, and a cached revocation list. S15 covers refusals only. Unconfirmed.
- G3: `plugins add` without `--source` (an id from an index), `--namespace`, `--index` and `[[index.extra]]` indexes need a plugin that an index lists. The default index lists none that this journey can name. Unconfirmed.
- G4: The `oci://`, `https://` and `git+https://` sources, and `plugins update` and `plugins outdated` against a newer version, need a remote plugin. No step covers them. Unconfirmed.
- G5: The refusals of `search`, `outdated`, `update` and `add` in offline mode (`offline-network-needed`) are not run: their only protection from the network is the candidate's own offline guard. Unconfirmed.
- G6: The provenance floor (`lock-provenance-downgrade`), `--allow-provenance-downgrade`, the declaration diff of `plugins update`, the Python runtime of a code plugin and the load of a trusted code plugin by `lint` are not covered. Unconfirmed.
- G7: Partly resolved: step S19 runs the online commands under `"$DENY"` with the credential inputs of the OCI client neutralised. It confirms the refusals when the network is down. The retired step S18 stays retired and its id is not reused. It read the live revocation list and the default plugin index, and no step confirms that read, because a run with egress denied cannot reach them. Whether the default index is published stays JV-0010. Unconfirmed.
- G8: The retired step S16a built a path plugin in place, then ran `plugins sync` with `target/` present. It ran `plugins sync`, which refreshes the OCI revocations over the network when the run is online (`crates/slopvac-plugins/src/sync/mod.rs:907-909`), and its only protection from the network is the candidate's own `SLOPVAC_OFFLINE` guard, so it is not run. It asserted no outcome for that sync. `docs/contract/plugins.md` section 8 says that `plugins validate` and `plugins build` pass over the top-level `target` directory. It does not say whether the lock digest of a path source covers `target`; the earlier run (JV-0009) is the only evidence, and whether the digest should pass over `target` is a product decision. The id stays retired and is not reused. Unconfirmed.
- G9: The retired step S5 ran `plugins add demo-data --source plug/demo-data`, then read the config, the lock and the trust store. `plugins add` and `plugins sync` of a path plugin refresh the OCI revocations over the network when the run is online (`crates/slopvac-plugins/src/sync/mod.rs:907-909`), before they inspect the entries. The only protection from the network is the candidate's own `SLOPVAC_OFFLINE` guard, so the step is not run. The lock entry, the `[[plugins]]` table and the absence of a trust record after an add are open. The id stays retired and is not reused. Unconfirmed.
- G10: The retired step S6 linted a document with the rule `demo-data:words.utilize`. It depends on the lock that S5 wrote, so it is not run (G9). The plugin-id prefix of a rule id is open. The id stays retired and is not reused. Unconfirmed.
- G11: The retired step S7 ran `plugins sync` in text and JSON form, and compared the lock before and after. `plugins add` and `plugins sync` of a path plugin refresh the OCI revocations over the network when the run is online (`crates/slopvac-plugins/src/sync/mod.rs:907-909`), before they inspect the entries. The only protection from the network is the candidate's own `SLOPVAC_OFFLINE` guard, so the step is not run. The JSON document of `sync` (section 8.1) is open. The id stays retired and is not reused. Unconfirmed.
- G12: The retired step S8 ran four refused `plugins add` calls (a duplicate id, `core`, an invalid id and a path outside the project). It depends on the lock of S5, and a refused add may reach the same sync call, so it is not run (G9). The refusal codes and the unchanged config are open. The id stays retired and is not reused. Unconfirmed.
- G13: The retired step S9 ran `plugins trust` and `plugins untrust` on the data plugin of the lock, and on an id that is not in the lock. It depends on the lock of S5, so it is not run (G9). `plugin-not-code` and `plugins-unknown-plugin` are open. The id stays retired and is not reused. Unconfirmed.
- G14: The retired step S10 changed a file of the locked plugin, then ran `plugins sync`, `plugins status` and `lint`. It ran `plugins sync` online and depends on the lock of S5. `plugins add` and `plugins sync` of a path plugin refresh the OCI revocations over the network when the run is online (`crates/slopvac-plugins/src/sync/mod.rs:907-909`), before they inspect the entries. The only protection from the network is the candidate's own `SLOPVAC_OFFLINE` guard, so the step is not run. The detection of a changed tree (`digest-mismatch`, `plugin-tampered`) is open. The id stays retired and is not reused. Unconfirmed.
- G15: The retired step S11 ran `plugins add` of a code plugin whose command has mode 0755. `plugins add` and `plugins sync` of a path plugin refresh the OCI revocations over the network when the run is online (`crates/slopvac-plugins/src/sync/mod.rs:907-909`), before they inspect the entries. The only protection from the network is the candidate's own `SLOPVAC_OFFLINE` guard, so the step is not run. The earlier run (JV-0007) is the only evidence. The id stays retired and is not reused. Unconfirmed.
- G16: The retired step S12 ran `plugins add` of a code plugin whose command has mode 0644, then `plugins trust` and `plugins untrust` on it. It depends on `plugins add`, so it is not run (G9). The trust record, the status line and the second untrust refusal are open. The id stays retired and is not reused. Unconfirmed.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
