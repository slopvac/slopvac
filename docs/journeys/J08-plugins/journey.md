---
id: J08
title: Add, trust and publish plugins
version: 10
status: draft
last_reviewed: 2026-12-25
actors: [cli-user, plugin-author]
surfaces: [plugins]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory, docs/contract/plugins.md, docs/contract/plugin-index.md, docs/contract/config.md, docs/contract/threat-model.md, docs/contract/policies.md, docs/reference/cli.md, CHANGELOG.md, "#1608", "#1616", "#1621"]
---

## Goal

A user adds data plugins and code plugins to a project, trusts them and lints with them, and a plugin author creates, tests and builds one. Done means the project config, the lock and the trust store hold the documented state after each subcommand that this journey runs. A data plugin loads only after the user trusts it, and a changed plugin tree is refused. Each refusal reports its documented code with exit 2 (exit 1 for a problem in a plugin file), and no step reaches the network.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test. The steps use `$VENV`, `$SLOPVAC`, `$JROOT`, `$DENY` and `$XDG_STATE_HOME` from that recipe.
- P2: `JLIB` holds the absolute path of `docs/journeys/lib/sv.sh` in the checkout under test. The steps source it. It defines `sv_run LABEL OUT CMD...`, which runs `CMD` with standard output and standard error in the file `OUT`, prints `LABEL exit=N` (`exit=N` for an empty label) and never stops the `set -e` session. A step filters `OUT` after it, so a pipe never hides the exit status of the CLI.
- P3: The steps run in the order of the step list. S5 to S12, S12a, S16a and S18 are retired. The steps share one project directory, `$JROOT/work/j08/p`, which holds a `slopvac.toml` that has only `schema_version = 3`. S19, S27, S29 to S31 and S36 use their own directories under `$JROOT/work/j08`, and S32 to S35 use `$JROOT/work/j08/net`. This block creates the project:

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
J="$JROOT/work/j08"; rm -rf "$J"; mkdir -p "$J/p"; cd "$J/p"; git init -q
printf 'schema_version = 3\n' > slopvac.toml
```

- P4: No step runs `plugins publish` (S17). Apart from the network calls of S32 and S33 (P7), every step that runs `plugins add`, `plugins sync`, `plugins status`, `plugins trust`, `plugins untrust` or a `lint` that loads a plugin runs it as `"$DENY" "$SLOPVAC" ...`. The result therefore does not depend on the candidate's own offline guard. With `SLOPVAC_OFFLINE=1` these commands read the cached revocation list instead of fetching it (`crates/slopvac-plugins/src/sync/mod.rs:908-912`), and with no cache they print the notice `revocation-list-missing` and go on.
- P5: Structured output: `plugins list`, `add`, `sync`, `search`, `outdated`, `update` and `publish` take `--format json`. The other subcommands print text only, so the steps read their exit code, the stable code in `error[<code>]`, and the files they write. They read the config and `.slopvac/plugins.lock` with `tomllib`, and the trust store `$XDG_STATE_HOME/slopvac/trust.json` with `json`. No step asserts on the wording of a message or a help text.
- P6: Step state: shared. All steps of this journey run in one session, in the order of the step list, after the setup blocks of the preconditions. A step reads what the setup blocks and earlier steps created, so a step run alone in a new session can fail or give a wrong result. To re-check one step, run the journey again from S1.

- P7: S32 to S35 need the network and `minisign`. They run the candidate with `SLOPVAC_OFFLINE` unset for the calls that fetch, against the signed default index `oci://ghcr.io/slopvac/plugin-index` and the revocation list that the release root signs. The run names a first-party plugin of that index in `J08_INDEX_PLUGIN` and, for S33, a published version of it older than the newest in `J08_OLD_VERSION`:

```sh
J08_INDEX_PLUGIN=${J08_INDEX_PLUGIN:-terms}
J08_OLD_VERSION=${J08_OLD_VERSION:-}
command -v minisign > /dev/null
```

- P8: S38 needs a signed fixture, `J08_REVOKED_FIXTURE`. It is a directory with `plugin/` (a data plugin of id `revoked-demo`, with a manifest and one category file) and `revocations.json`. That file is the cache document (`schema_version`, `fetched_at`, `statement`, `minisig`) of a revocation list that the slopvac release root signed and whose `digests` name the `sha256` digest of that plugin's tree. The root secret key stays with the release workflow (`tests/test_revocation_list.py` builds the lists), so a run takes the fixture from release engineering and a run without it records S38 as `blocked` with an `environment` reason. No journey step signs a list, and none sets a release key: the candidate's trusted key is the one compiled into it.

## Steps

### S1 -- Start with the built-in core only {#S1}

- **Do:** list the plugins of a new project in JSON.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
sv_run "" o.json "$SLOPVAC" plugins list --format json
"$VENV/bin/python" - "$("$SLOPVAC" --version)" <<'EOF'
import json, sys
d = json.load(open("o.json"))
print(d["command"], d["result"]["core"]["version"] == sys.argv[1].split()[1], d["result"]["plugins"], d["result"]["not_locked"])
core = d["result"]["core"]
print(core["compat_styles"], [s for s in core["provides"]["styles"] if "legacy" in s])
EOF
test -e .slopvac && echo "LOCK DIR CREATED" || echo "no .slopvac"
```

- **Expect:** `exit=0` and the line `list True [] []`: the core version equals the version of the binary, and the project lists no plugin. Then `['core:legacy-strict', 'core:legacy-normal', 'core:legacy-relaxed', 'core:legacy-strict-vocabulary', 'core:legacy-normal-vocabulary', 'core:legacy-relaxed-vocabulary'] []`: the compat styles that restore the 2.x levels sit in `core.compat_styles`, and none sits in `provides.styles`. The last line is `no .slopvac`.
- **Expect (negative):** a list run writes no lock file and no `.slopvac` directory.
- **Trace:** `docs/contract/plugins.md` section 9 (the built-in core is never in the lockfile; `plugins list` shows it with the binary's version), `crates/slopvac-plugins/src/cli.rs:2018-2061`, `docs/contract/plugins.md` (`list`: compat styles in `core.compat_styles`), PR #1690.

### S2 -- Create, validate and test a data plugin {#S2}

- **Do:** create a data plugin in `plug/demo-data`, read its files, then validate and test it.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
sv_run new o.txt "$SLOPVAC" plugins new demo-data --dir plug/demo-data
(cd plug/demo-data && find . -type f | sort)
"$VENV/bin/python" -c 'import tomllib; d=tomllib.load(open("plug/demo-data/slopvac-plugin.toml","rb")); print(d["id"], d["version"], d["kind"], d["slopvac_api"], d["provides"]["categories"])'
sv_run validate o.txt "$SLOPVAC" plugins validate plug/demo-data
sv_run test o.txt "$SLOPVAC" plugins test plug/demo-data
test -e .slopvac && echo "DIR CREATED" || echo "no .slopvac"
```

- **Expect:** `new exit=0`, and the plugin holds exactly three files: `./CHANGELOG.md`, `./categories/words.json` and `./slopvac-plugin.toml`. The manifest line is `demo-data 0.1.0 data 1 ['categories/*.json']`: API 1 is the highest API of this build. `validate exit=0` and `test exit=0`. The last line is `no .slopvac`.
- **Expect (negative):** the authoring commands create no `.slopvac` directory and read no lock, store or trust store, though the project has a `slopvac.toml`.
- **Trace:** `docs/contract/plugins.md` section 8 (`plugins new`, `validate`, `test`: the three files; no lockfile, store or project config).

### S3 -- Refuse invalid authoring inputs {#S3}

- **Do:** create a plugin with an invalid id, into a directory that is not empty, and with `--kind code`. Validate a directory that does not exist, a manifest that targets an unknown API, and a manifest with the id `core`.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
code() { grep -o '^error\[[a-z0-9-]*\]' o.txt | head -1; }
sv_run "badid" o.txt "$SLOPVAC" plugins new Bad --dir plug/bad; code
sv_run "exists" o.txt "$SLOPVAC" plugins new demo-data --dir plug/demo-data; code
sv_run "code" o.txt "$SLOPVAC" plugins new demo-code --kind code --dir plug/nocode; code
test -e plug/bad -o -e plug/nocode && echo "FILES WRITTEN" || echo "nothing written"
sv_run "missing" o.txt "$SLOPVAC" plugins validate plug/nonexist; code
mkdir -p plug/api9 plug/idcore
printf 'schema_version = 3\nid = "api9"\nversion = "0.1.0"\nslopvac_api = 9\nkind = "data"\n[provides]\ncategories = []\n' > plug/api9/slopvac-plugin.toml
printf 'schema_version = 3\nid = "core"\nversion = "0.1.0"\nslopvac_api = 1\nkind = "data"\n[provides]\ncategories = []\n' > plug/idcore/slopvac-plugin.toml
sv_run "api9" o.txt "$SLOPVAC" plugins validate plug/api9; code
sv_run "idcore" o.txt "$SLOPVAC" plugins validate plug/idcore; code
(cd plug/demo-data && find . -type f | wc -l | tr -d ' ')
```

- **Expect:** `badid exit=2` with `error[plugin-id-invalid]`, `exists exit=2` with `error[plugin-dir-exists]`, `code exit=2` with `error[plugin-kind-unsupported]`, and the line `nothing written`. `missing exit=2` with `error[plugin-dir-unreadable]`. `api9 exit=1` with `error[plugin-api-unsupported]`. `idcore exit=1` with `error[plugin-invalid]`, because `core` is reserved. The last line is `3`.
- **Expect (negative):** no refused `new` call writes or replaces a file, and the existing `plug/demo-data` keeps its three files.
- **Trace:** `docs/contract/plugins.md` section 8 (the refusal table of `plugins new`; the exit table of `plugins validate`: 1 for a plugin problem, 2 when the check cannot run), section 9 (`core` is reserved).

### S4 -- Report a failing case and an unreadable rule file {#S4}

- **Do:** copy the plugin and break it twice: a test case that wants two findings where the rule gives one, and a rule file that is not valid JSON.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
rm -rf plug/badcase plug/badjson
cp -R plug/demo-data plug/badcase; cp -R plug/demo-data plug/badjson
sed -i.bak 's/"want": 1/"want": 2/' plug/badcase/categories/words.json; rm plug/badcase/categories/words.json.bak
printf '{\n' > plug/badjson/categories/words.json
code() { grep -o '^error\[[a-z0-9-]*\]' o.txt | head -1; }
sv_run "test" o.txt "$SLOPVAC" plugins test plug/badcase; grep -c 'demo-data:words.utilize' o.txt
sv_run "validate" o.txt "$SLOPVAC" plugins validate plug/badjson; code; grep -c 'categories/words.json' o.txt
sv_run "testjson" o.txt "$SLOPVAC" plugins test plug/badjson; code
```

- **Expect:** `test exit=1`, and the output names the rule id `demo-data:words.utilize` of the failing case at least once. `validate exit=1` with `error[plugin-invalid]` and the path `categories/words.json` named at least once. `testjson exit=2` with `error[plugin-invalid]`, because a plugin that does not load cannot run its cases.
- **Trace:** `docs/contract/plugins.md` section 8 (`plugins test` exit 1 when a case fails, exit 2 when the plugin does not load; `plugins validate` exit 1 for a file problem).

### S13 -- Pin a publisher key {#S13}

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
TS="$XDG_STATE_HOME/slopvac/trust.json"
sv_run "pin" o.txt "$SLOPVAC" plugins pin acme "$F1" --key k1.pub
sum1=$(shasum -a 256 "$TS")
sv_run "again" o.txt "$SLOPVAC" plugins pin acme "$F1" --key k1.pub
[ "$sum1" = "$(shasum -a 256 "$TS")" ] && echo "store unchanged"
sv_run "second" o.txt "$SLOPVAC" plugins pin acme "$F2" --key k2.pub; grep -o '^error\[[a-z0-9-]*\]' o.txt
sv_run "other" o.txt "$SLOPVAC" plugins pin acme "$F2" --key k2.pub --registry example.com
"$VENV/bin/python" - "$TS" "$F1" "$F2" <<'EOF'
import json, sys
d = json.load(open(sys.argv[1]))
fp = {sys.argv[2]: "k1", sys.argv[3]: "k2"}
print(sorted((p["registry"], p["namespace"], fp.get(p["fingerprint"], "?")) for p in d["pins"]))
EOF
```

- **Expect:** `pin exit=0`. `again exit=0` and `store unchanged`. `second exit=2` with `error[namespace-bound]`. `other exit=0`. The last line is `[('example.com', 'acme', 'k2'), ('ghcr.io', 'acme', 'k1')]`: the default registry is `ghcr.io`, and each pin holds the fingerprint of its key.
- **Expect (negative):** the refused second pin leaves the first pin as it was.
- **Trace:** `docs/contract/plugins.md` section 8 (a pin binds a key to the pair of host and namespace; the same key twice keeps the existing pin and exits 0; a pair with another key gives `namespace-bound`) and section 12 (K10, K14), `crates/slopvac-plugins/src/cli.rs:3287`.

### S14 -- Refuse invalid pins {#S14}

- **Do:** pin with the wrong fingerprint, with a key file that does not exist, with a reserved namespace, with a fingerprint in the wrong form and without `--key`.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
F1=$(cat k1.fp); F2=$(cat k2.fp)
code() { grep -o '^error\[[a-z0-9-]*\]' o.txt | head -1; }
before=$(shasum -a 256 "$XDG_STATE_HOME/slopvac/trust.json")
sv_run "mismatch" o.txt "$SLOPVAC" plugins pin newns "$F2" --key k1.pub; code
sv_run "missing" o.txt "$SLOPVAC" plugins pin newns "$F1" --key missing.pub; code
sv_run "slopvac" o.txt "$SLOPVAC" plugins pin slopvac "$F1" --key k1.pub; code
sv_run "core" o.txt "$SLOPVAC" plugins pin core "$F1" --key k1.pub; code
sv_run "badfp" o.txt "$SLOPVAC" plugins pin newns ABCD --key k1.pub; code
sv_run "nokey" o.txt "$SLOPVAC" plugins pin newns "$F1"; code
[ "$before" = "$(shasum -a 256 "$XDG_STATE_HOME/slopvac/trust.json")" ] && echo "store unchanged"
```

- **Expect:** `mismatch exit=2` with `error[key-fingerprint-mismatch]`. `missing exit=2` with `error[key-invalid]`. `slopvac exit=2` and `core exit=2`, each with `error[namespace-reserved]`. `badfp exit=2` and `nokey exit=2`, each with `error[usage]`. The last line is `store unchanged`.
- **Expect (negative):** no refused pin writes the trust store.
- **Trace:** `docs/contract/plugins.md` section 8 and section 12 (K11, K12, K13, K15).

### S15 -- Refuse invalid rotations {#S15}

- **Do:** rotate a pinned namespace with a statement that is not a rotation statement, and rotate a reserved namespace.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
F2=$(cat k2.fp)
code() { grep -o '^error\[[a-z0-9-]*\]' o.txt | head -1; }
before=$(shasum -a 256 "$XDG_STATE_HOME/slopvac/trust.json")
printf 'not a statement\n' > st.txt
sv_run "invalid" o.txt "$SLOPVAC" plugins rotate acme "$F2" --statement st.txt --old-signature st.txt --new-signature st.txt; code
sv_run "reserved" o.txt "$SLOPVAC" plugins rotate core "$F2" --statement st.txt --old-signature st.txt --new-signature st.txt; code
[ "$before" = "$(shasum -a 256 "$XDG_STATE_HOME/slopvac/trust.json")" ] && echo "store unchanged"
```

- **Expect:** `invalid exit=2` with `error[rotation-invalid]`. `reserved exit=2` with `error[namespace-reserved]`. The last line is `store unchanged`.
- **Expect (negative):** a refused rotation leaves the pin as it was.
- **Trace:** `docs/contract/plugins.md` section 8 and section 12 (K13, K18).

### S16 -- Build the artifact {#S16}

- **Do:** copy the data plugin to `plug/demo-build`, and build the copy for a repository. Build it without `SOURCE_DATE_EPOCH`, with a namespace `core`, with a tag in `--to`, and with a short key id. Then build it twice with the same inputs and compare the layout.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
rm -rf plug/demo-build; cp -R plug/demo-data plug/demo-build
T=oci://ghcr.io/acme/demo-data; K=0123456789abcdef
code() { grep -o '^error\[[a-z0-9-]*\]' o.txt | head -1; }
sv_run "noepoch" o.txt env -u SOURCE_DATE_EPOCH "$SLOPVAC" plugins build plug/demo-build --to "$T" --key-id "$K"; code
sv_run "core" o.txt env SOURCE_DATE_EPOCH=1700000000 "$SLOPVAC" plugins build plug/demo-build --to oci://ghcr.io/core/demo-data --key-id "$K"; code
sv_run "tag" o.txt env SOURCE_DATE_EPOCH=1700000000 "$SLOPVAC" plugins build plug/demo-build --to "$T:1" --key-id "$K"; code
sv_run "keyid" o.txt env SOURCE_DATE_EPOCH=1700000000 "$SLOPVAC" plugins build plug/demo-build --to "$T" --key-id 12; code
test -e plug/demo-build/target && echo "LAYOUT FROM REFUSED BUILD" || echo "no layout yet"
sv_run "build" o.txt env SOURCE_DATE_EPOCH=1700000000 "$SLOPVAC" plugins build plug/demo-build --to "$T" --key-id "$K"
b1=$sv_rc
(cd plug/demo-build/target/plugin && ls; ls blobs/sha256 | wc -l | tr -d ' ')
h1=$(cd plug/demo-build/target/plugin && find . -type f | sort | xargs shasum -a 256 | shasum -a 256)
"$VENV/bin/python" -c 'import json; d=json.load(open("plug/demo-build/target/plugin/statement.json")); print(d["namespace"], d["keyId"], d["id"], d["version"], d["notBefore"], d["schema_version"])'
sv_run "rebuild" o.txt env SOURCE_DATE_EPOCH=1700000000 "$SLOPVAC" plugins build plug/demo-build --to "$T" --key-id "$K"
b2=$sv_rc
h2=$(cd plug/demo-build/target/plugin && find . -type f | sort | xargs shasum -a 256 | shasum -a 256)
[ "$b1" = 0 ] && [ "$b2" = 0 ] && [ "$h1" = "$h2" ] && echo "layout identical"
find plug/demo-build/target -name '*.minisig' | wc -l | tr -d ' '
sv_run "validate" o.txt "$SLOPVAC" plugins validate plug/demo-build
```

- **Expect:** `noepoch exit=2` with `error[plugin-build-epoch-required]`, `core exit=2` and `tag exit=2` with `error[plugin-destination-invalid]`, `keyid exit=2` with `error[plugin-key-id-invalid]`, and the line `no layout yet`. `build exit=0`, and the layout lists `blobs`, `index.json`, `oci-layout` and `statement.json`, with at least one blob under `blobs/sha256/`. The statement line is `acme 0123456789ABCDEF demo-data 0.1.0 2023-11-14T22:13:20Z 1`. `rebuild exit=0` and `layout identical`, which the step prints only when both builds exit 0 and the two layouts have the same digest. The signature count is `0`. `validate exit=0` after the build: the `target` directory of the layout is not a file of the plugin.
- **Expect (negative):** a refused build writes no layout, and the build signs nothing.
- **Trace:** `docs/contract/plugins.md` section 8 (`plugins build`: the refusal table, the statement fields, a byte-identical layout for the same inputs, and `validate` and `build` list files by one rule that passes over `target`).

### S17 -- Publish the artifact {#S17}

- **Needs:** a registry namespace that the validator owns, its pinned minisign key and a login, outside the release-validation brief. A run without them records the reason kind `environment`. S31 covers the refusals before the push.
- **Do:** sign the statement of the S16 build with the pinned key, and run `plugins publish plug/demo-build --to <the build's destination> --signature <file> --format json` twice.
- **Expect:** the first run exits 0 with `command` `publish`, `result.outcome` `published` and `result.digest` equal to the digest of the build. The second exits 0 with `result.outcome` `unchanged`.
- **Trace:** `docs/contract/plugins.md` section 8 (`plugins publish`).

### S19 -- Run the online plugin commands, with egress denied {#S19}

- **Do:** in an empty project, run `plugins sync`, `plugins search`, `plugins outdated` and `plugins update` under `"$DENY"`, with `SLOPVAC_OFFLINE` and the update guard unset. Each run also unsets the inputs of the OCI client that name credentials (`XDG_RUNTIME_DIR`, `REGISTRY_AUTH_FILE`, `GITHUB_TOKEN`, `SLOPVAC_OCI_USER` and `SLOPVAC_OCI_TOKEN`) and points `DOCKER_CONFIG` at an empty directory, so no credential helper of the host runs. `HOME` and `XDG_CONFIG_HOME` already point into `$JROOT`.

```sh
. "$JLIB"
cd "$JROOT/work/j08"; rm -rf p19; mkdir p19; cd p19
printf 'schema_version = 3\n' > slopvac.toml
mkdir -p "$JROOT/docker-empty"
OC() { env -u SLOPVAC_OFFLINE -u SLOPVAC_NO_UPDATE_CHECK -u XDG_RUNTIME_DIR -u REGISTRY_AUTH_FILE -u GITHUB_TOKEN -u SLOPVAC_OCI_USER -u SLOPVAC_OCI_TOKEN DOCKER_CONFIG="$JROOT/docker-empty" "$DENY" "$SLOPVAC" "$@"; }
sv_run "sync" sv.out OC plugins sync; grep -o '^error\[[a-z0-9-]*\]' sv.out | head -1
sv_run "search" sv.out OC plugins search terms; grep -o '^notice\[[a-z0-9-]*\]' sv.out | head -1
sv_run "outdated" sv.out OC plugins outdated; wc -c < sv.out | tr -d ' '
sv_run "update" sv.out OC plugins update; grep -c '^error\[' sv.out
test -e .slopvac && echo "STATE WRITTEN" || echo "no .slopvac"
```

- **Expect:** `sync exit=2` with `error[revocation-list-unavailable]`, because the revocation list cannot be fetched and no cache exists. `search exit=2` with `notice[index-revocations-unavailable]`. `outdated exit=0` and 0 bytes, because the project pins no plugin. `update exit=2` and a count of at least 1 `error[` line. The last line is `no .slopvac`. An exit of 125 means the sandbox failed: the run records the step with the reason kind `environment` (RUN-TEMPLATE.md).
- **Expect (negative):** no run exits 0 with a listing, installs a plugin, or leaves `.slopvac` in the project. No run reaches a registry.
- **Trace:** `docs/contract/plugins.md` section 4 (`plugins update`, the revocation refresh), `docs/contract/policies.md` (`revocation-list-unavailable`, `index-revocations-unavailable`), `docs/contract/plugin-index.md` section 9.

### S20 -- Add a path data plugin with egress denied {#S20}

- **Do:** write the document that S21 to S28 lint, add the data plugin of S2 with `--format json` under `"$DENY"`, and read the config, the lock and the trust store.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
printf 'We utilize it.\n' > u.md
test -s u.md && grep -q 'utilize' u.md && echo "u.md exists"
TS="$XDG_STATE_HOME/slopvac/trust.json"
rc=0; "$DENY" "$SLOPVAC" plugins add demo-data --source plug/demo-data --format json > add.out 2> add.err || rc=$?; echo "add exit=$rc"
"$VENV/bin/python" - "$TS" <<'EOF'
import json, sys, tomllib
res = json.load(open("add.out"))
print(res["command"], res["result"]["id"], res["result"]["version"], [p["change"] for p in res["result"]["plugins"]])
cfg = tomllib.load(open("slopvac.toml", "rb"))
lock = tomllib.load(open(".slopvac/plugins.lock", "rb"))
print(cfg["plugins"])
e = lock["plugins"][0]
print(len(lock["plugins"]), e["id"], e["kind"], e["version"], e["source"], "digest" in e)
print([r["name"] for r in json.load(open(sys.argv[1])).get("records", [])])
EOF
```

- **Expect:** the first line is `u.md exists`: the fixture of the later steps is a real document that this step wrote, not a product of a step that may not run. `add exit=0`, and the JSON of `add.out` parses: the line `add demo-data 0.1.0 ['in-place']` comes from its `command`, `result.id`, `result.version` and the `change` of each plugin. The config line is `[{'id': 'demo-data', 'source': 'plug/demo-data', 'version': '^0.1.0'}]`. The lock line is `1 demo-data data 0.1.0 plug/demo-data False`: the lock pins the path of a project directory and holds no digest for it. The trust line is `[]`: `add` records no trust.
- **Expect (negative):** the add runs with egress denied, records no trust and starts no plugin process.
- **Trace:** `docs/contract/plugins.md` section 8 (`plugins add` writes one `[[plugins]]` entry and locks it), policies.md N8 (only `plugins trust` and `SLOPVAC_TRUST` record trust), `crates/slopvac-plugins/src/cli.rs:2393`. Retired S5 (G9).

### S21 -- Refuse an untrusted data plugin {#S21}

- **Do:** lint a document with the plugin listed and not trusted. Sync in JSON and read the notices.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
test -s u.md
rc=0; "$DENY" "$SLOPVAC" lint u.md --format json > l.json 2> l.err || rc=$?; echo "lint exit=$rc"; grep -o '^error\[[a-z0-9-]*\]' l.err | head -1
sv_run "sync" s.json "$DENY" "$SLOPVAC" plugins sync --format json
"$VENV/bin/python" -c 'import json; d=json.load(open("s.json")); print(sorted(n["code"] for n in d["notices"]))'
```

- **Expect:** `lint exit=2` with `error[plugin-untrusted]`. `sync exit=0`, and the notice codes include `plugins-sync-untrusted`: a listed data plugin needs its content hash trusted before its files load.
- **Expect (negative):** the lint run lints no document with the untrusted rules.
- **Trace:** `docs/contract/plugins.md` section 8 (lines 195-202: "A data plugin loads only after the user trusts it"; `plugins sync` prints `plugins-sync-untrusted`), `docs/contract/config.md` section 1.3.4, `crates/slopvac-plugins/src/cli.rs:2675`. Behaviour of 3.0 after #1608.

### S22 -- Trust the data plugin and lint with it {#S22}

- **Do:** trust the data plugin, read the trust store, and lint the document in JSON.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
TS="$XDG_STATE_HOME/slopvac/trust.json"
before=$(shasum -a 256 slopvac.toml .slopvac/plugins.lock)
sv_run "trust" o.txt "$DENY" "$SLOPVAC" plugins trust demo-data
[ "$before" = "$(shasum -a 256 slopvac.toml .slopvac/plugins.lock)" ] && echo "config and lock unchanged"
"$VENV/bin/python" - "$TS" <<'EOF'
import json, sys
r = [r for r in json.load(open(sys.argv[1]))["records"] if r["name"] == "demo-data"]
print(len(r), r[0]["version"], r[0]["source"], r[0]["hash"].startswith("sha256:"), r[0]["key_fingerprint"])
open("demo.hash", "w").write(r[0]["hash"])
EOF
rc=0; "$DENY" "$SLOPVAC" lint u.md --format json > l.json 2> l.err || rc=$?; echo "lint exit=$rc"
"$VENV/bin/python" -c 'import json; d=json.load(open("l.json")); print(sorted({f["rule_id"] for f in d["documents"][0]["findings"] if f["plugin"] == "demo-data"}))'
```

- **Expect:** `trust exit=0`, then `config and lock unchanged`. The record line is `1 0.1.0 path:plug/demo-data True None`: one record, with no key fingerprint, because a path plugin is unsigned. `lint exit=0`, and the plugin rule line is `['demo-data:words.utilize']`: a plugin rule id carries the plugin id as its prefix.
- **Expect (negative):** the trust run changes neither the config nor the lock.
- **Trace:** `docs/contract/plugins.md` section 8 (line 195: `plugins trust` and `plugins untrust` apply to data plugins and code plugins), `crates/slopvac-plugins/src/cli.rs:3137` (`run_trust_data`). Behaviour of 3.0 after #1608. Retired S6 and S9 (G10, G13).

### S23 -- Untrust, and trust through SLOPVAC_TRUST {#S23}

- **Do:** read the `SLOPVAC_TRUST` value of the plugin, `env_hash`, from `plugins list --format json`. Untrust the plugin, untrust it again, lint without trust, then lint with that value in `SLOPVAC_TRUST` and with an invalid `SLOPVAC_TRUST`.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
TS="$XDG_STATE_HOME/slopvac/trust.json"
code() { grep -o '^error\[[a-z0-9-]*\]' "$1" | head -1; }
sv_run "list" pl.json "$DENY" "$SLOPVAC" plugins list --format json
"$VENV/bin/python" - <<'EOF'
import json
p = [p for p in json.load(open("pl.json"))["result"]["plugins"] if p["id"] == "demo-data"][0]
print(p["env_hash"].startswith("sha256:"), p["env_hash"] != open("demo.hash").read())
open("demo.env", "w").write(p["env_hash"])
EOF
sv_run "untrust" o.txt "$DENY" "$SLOPVAC" plugins untrust demo-data
"$VENV/bin/python" -c 'import json,sys; print([r["name"] for r in json.load(open(sys.argv[1]))["records"]])' "$TS"
sv_run "again" o.txt "$DENY" "$SLOPVAC" plugins untrust demo-data; code o.txt
sv_run "lint" o.txt "$DENY" "$SLOPVAC" lint u.md; code o.txt
rc=0; env SLOPVAC_TRUST="$(cat demo.env)" "$DENY" "$SLOPVAC" lint u.md --format json > e.json 2> e.err || rc=$?; echo "env exit=$rc"
"$VENV/bin/python" -c 'import json; d=json.load(open("e.json")); print(sorted({f["rule_id"] for f in d["documents"][0]["findings"] if f["plugin"] == "demo-data"}))'
sv_run "envbad" o.txt env SLOPVAC_TRUST=bogus "$DENY" "$SLOPVAC" lint u.md; code o.txt
"$VENV/bin/python" -c 'import json,sys; print([r["name"] for r in json.load(open(sys.argv[1]))["records"]])' "$TS"
```

- **Expect:** `list exit=0` and `True True`: a data plugin read in place from a project directory has an `env_hash`, and it is not the hash that S22 recorded. The trust store keys such a plugin on its location, and `SLOPVAC_TRUST` keys it on its id and path text. `untrust exit=0` and the record list `[]`. `again exit=2` with `error[plugins-untrust-not-trusted]`. `lint exit=2` with `error[plugin-untrusted]`. `env exit=0` and the plugin rule line `['demo-data:words.utilize']`: the `env_hash` value in `SLOPVAC_TRUST` authorizes the plugin, and its rule runs. `envbad exit=2` with `error[trust-env-invalid]`. The last record list is `[]`: `SLOPVAC_TRUST` records nothing.
- **Expect (negative):** an invalid `SLOPVAC_TRUST` trusts nothing, and no run writes a trust record.
- **Trace:** `docs/contract/policies.md` section 1.6 (`SLOPVAC_TRUST` names the hashes to trust, a project directory by its portable hash, which `plugins trust`, `plugins status` and `plugins list --format json` print; `trust-env-invalid` refuses the whole variable), `docs/contract/plugins.md` section 8.1 (`env_hash`), `crates/slopvac-plugins/src/trust.rs` (`data_env_hash_in_place`). Behaviour of 3.0 after #1776.

### S24 -- Refuse invalid adds and an unknown plugin {#S24}

- **Do:** add a duplicate id, the id `core`, an invalid id and a path outside the project. Trust an id that the lock does not hold. Compare the config and the lock.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
code() { grep -o '^error\[[a-z0-9-]*\]' o.txt | head -1; }
cfg=$(shasum -a 256 slopvac.toml); lock=$(shasum -a 256 .slopvac/plugins.lock)
sv_run "duplicate" o.txt "$DENY" "$SLOPVAC" plugins add demo-data --source plug/demo-data; code
sv_run "core" o.txt "$DENY" "$SLOPVAC" plugins add core --source plug/demo-data; code
sv_run "badid" o.txt "$DENY" "$SLOPVAC" plugins add Bad --source plug/demo-data; code
sv_run "outside" o.txt "$DENY" "$SLOPVAC" plugins add other --source ../outside; code
sv_run "unknown" o.txt "$DENY" "$SLOPVAC" plugins trust nothere; code
[ "$cfg" = "$(shasum -a 256 slopvac.toml)" ] && [ "$lock" = "$(shasum -a 256 .slopvac/plugins.lock)" ] && echo "config and lock unchanged"
```

- **Expect:** `duplicate exit=2`, `core exit=2` and `badid exit=2`, each with `error[config-invalid-value]`. `outside exit=2` with `error[plugins-add-source-unsupported]`. `unknown exit=2` with `error[plugins-unknown-plugin]`. The last line is `config and lock unchanged`.
- **Expect (negative):** no refused add writes the config or the lock.
- **Trace:** `docs/contract/plugins.md` section 8 (`plugins add` refusals), section 9 (`core` is reserved), `crates/slopvac-plugins/src/cli.rs:700-709`. Retired S8 (G12).

### S25 -- Sync a plugin that is in place {#S25}

- **Do:** run `plugins sync --format json` and compare the lock before and after.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
cp .slopvac/plugins.lock lock.before
sv_run "sync" s.json "$DENY" "$SLOPVAC" plugins sync --format json
"$VENV/bin/python" -c 'import json; d=json.load(open("s.json")); print(d["command"], d["result"]["plugins"]); print(sorted((n["code"], n["level"]) for n in d["notices"] if n["code"] == "revocation-list-missing"))'
cmp .slopvac/plugins.lock lock.before && echo "lock unchanged"
```

- **Expect:** `sync exit=0`. The lines are `sync [{'id': 'demo-data', 'version': '0.1.0', 'change': 'in-place', 'repaired': False}]` and `[('revocation-list-missing', 'warning')]`, because the run is offline with no cached list. The last line is `lock unchanged`.
- **Expect (negative):** a sync of a plugin in place changes no lock byte.
- **Trace:** `docs/contract/plugins.md` section 8.1 (the JSON document of `sync`), `crates/slopvac-plugins/src/cli.rs:2684`. Retired S7 (G11).

### S26 -- Load a changed path data plugin with no new trust {#S26}

- **Do:** trust the data plugin again, since S23 untrusted it. Rename the rule of the locked data plugin in its project directory. Run `plugins sync`, `plugins status` and `lint` in JSON. Restore the file and sync again.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
test -s u.md && grep -q 'utilize' u.md && echo "u.md exists"
sv_run "trust" o.txt "$DENY" "$SLOPVAC" plugins trust demo-data
W=plug/demo-data/categories/words.json
cp "$W" words.keep; sed 's/"id": "utilize"/"id": "leverage"/' words.keep > "$W"
lock=$(shasum -a 256 .slopvac/plugins.lock)
sv_run "sync" o.txt "$DENY" "$SLOPVAC" plugins sync; if grep -q 'plugins-sync-' o.txt; then grep -o 'plugins-sync-[a-z-]*' o.txt | sort -u; else echo "no plugins-sync code"; fi
sv_run "status" o.txt "$DENY" "$SLOPVAC" plugins status; grep -c 'demo-data.*; trusted' o.txt
rc=0; "$DENY" "$SLOPVAC" lint u.md --format json > l.json 2> l.err || rc=$?; echo "lint exit=$rc"
"$VENV/bin/python" -c 'import json; d=json.load(open("l.json")); print(sorted({f["rule_id"] for f in d["documents"][0]["findings"] if f["plugin"] == "demo-data"}))'
[ "$lock" = "$(shasum -a 256 .slopvac/plugins.lock)" ] && echo "lock unchanged"
cp words.keep "$W"
sv_run "restored" o.txt "$DENY" "$SLOPVAC" plugins sync
```

- **Expect:** `u.md exists` first: S20 wrote the document. `trust exit=0`. `sync exit=0` and the line `no plugins-sync code`: sync prints no `plugins-sync-untrusted` for the changed plugin. `status exit=0`, and the count `1`: the plugin is still trusted. `lint exit=0`, and the plugin rule line is `['demo-data:words.leverage']`: the rule from the edited file runs, under the trust that this step recorded for the directory before the edit. `lock unchanged`. `restored exit=0`.
- **Expect (negative):** no run refuses the changed tree, asks for trust or rewrites the lock.
- **Trace:** `docs/contract/plugins.md` section 7 (a path source that names a project directory pins that path and nothing else; a data plugin follows the working tree) and section 8 (the trust store records such a data plugin under its id and the canonical path of the directory, and no digest of the lock enters it), `docs/contract/threat-model.md` section 5.4, `crates/slopvac-plugins/src/trust.rs` (`data_trust_hash_in_place`, `DataKey`). Replaces the refusal of a changed tree that this step checked before #1776. Retired S10 (G14).

### S27 -- Add and trust a code plugin {#S27}

- **Do:** in a new project, turn two copies of a data plugin into code plugins whose command `run` has mode 0755 and 0644. Validate and add both, trust one and read the stores.

```sh
. "$JLIB"
cd "$JROOT/work/j08"; rm -rf p27; mkdir p27; cd p27; git init -q; printf 'schema_version = 3\n' > slopvac.toml
TS="$XDG_STATE_HOME/slopvac/trust.json"
for m in 755 644; do
  n=code$m
  "$SLOPVAC" plugins new "$n" --dir "plug/$n" > /dev/null
  sed -i.bak 's/kind = "data"/kind = "code"/' "plug/$n/slopvac-plugin.toml"; rm "plug/$n/slopvac-plugin.toml.bak"
  printf '\n[plugin]\nnetwork = false\nhooks = []\nfeatures = { required = [], optional = [] }\ncommand = "run"\n' >> "plug/$n/slopvac-plugin.toml"
  printf '#!/bin/sh\n' > "plug/$n/run"; chmod "$m" "plug/$n/run"
  sv_run "validate $m" o.txt "$SLOPVAC" plugins validate "plug/$n"
  sv_run "add $m" o.txt "$DENY" "$SLOPVAC" plugins add "$n" --source "plug/$n"
done
names() { "$VENV/bin/python" -c 'import json,os,sys; p=sys.argv[1]; print(sorted(r["name"] for r in json.load(open(p))["records"] if r["name"].startswith("code")) if os.path.exists(p) else "no store")' "$TS"; }
names
sv_run "trust" o.txt "$DENY" "$SLOPVAC" plugins trust code644
"$VENV/bin/python" - "$TS" <<'EOF'
import json, sys, tomllib
print(sorted((e["id"], e["kind"]) for e in tomllib.load(open(".slopvac/plugins.lock", "rb"))["plugins"]))
print(sorted(r["name"] for r in json.load(open(sys.argv[1]))["records"] if r["name"].startswith("code")))
EOF
```

- **Expect:** `validate 755 exit=0`, `add 755 exit=0`, `validate 644 exit=0`, `add 644 exit=0`, then the line `no store` or `[]` (the adds recorded no trust), and `trust exit=0`. The lock line is `[('code644', 'code'), ('code755', 'code')]`, and the trust line is `['code644']`.
- **Expect (negative):** `add` records no trust for either code plugin, and spawns no plugin process.
- **Trace:** `docs/contract/plugins.md` section 2 ("A git or directory plugin keeps the modes of its source. The digest of a git plugin covers them, and so does the trust hash of a code plugin from either source") and section 8, `docs/contract/threat-model.md` section 5.4. Retired S11 and S12 (G15, G16), JV-0007.

### S28 -- Refuse hook routes that no plugin serves {#S28}

- **Do:** with the trusted data plugin of S22 listed, select a reporter hook that `[hooks]` does not list. Then list a reporter hook and a fixer hook that the data plugin does not declare, and lint.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
"$DENY" "$SLOPVAC" plugins trust demo-data > /dev/null 2>&1 || true
cp slopvac.toml cfg.keep
rc=0; "$DENY" "$SLOPVAC" lint u.md --format plugin:demo-data:rep > r.out 2> r.err || rc=$?; echo "unlisted exit=$rc"; grep -o '^error\[[a-z0-9-]*\]' r.err | head -1; wc -c < r.out | tr -d ' '
printf '\n[hooks]\nreporters = ["demo-data:rep"]\n' >> slopvac.toml
sv_run "reporter" o.txt "$DENY" "$SLOPVAC" lint u.md; grep -o '^error\[[a-z0-9-]*\]' o.txt | head -1
cp cfg.keep slopvac.toml; printf '\n[hooks]\nfixers = [{ hook = "demo-data:fx", rules = ["demo-data:*"] }]\n' >> slopvac.toml
cp u.md u.keep
sv_run "fixer" o.txt "$DENY" "$SLOPVAC" lint u.md --fix; grep -o '^error\[[a-z0-9-]*\]' o.txt | head -1
cmp u.md u.keep && echo "document unchanged"
cp cfg.keep slopvac.toml
```

- **Expect:** `unlisted exit=2` with `error[hook-not-allowed]` and 0 bytes on standard output. `reporter exit=2` and `fixer exit=2`, each with `error[config-hook-unclaimed]`: a listed hook must be declared with that kind by a plugin that the config lists. The last line is `document unchanged`.
- **Expect (negative):** no refused run writes a report or changes the document, and no plugin process starts.
- **Trace:** `docs/contract/config.md` section 1.3.4 (before it lints, the command checks every hook it may call; a selector that names an unlisted hook exits 2 with `hook-not-allowed`), `crates/slopvac/src/plugin_host.rs:408-440` and `:989-1000`. Behaviour of 3.0 after #1608, #1616 and #1621.

### S29 -- Search extra indexes from a cache fixture {#S29}

- **Do:** in a project that turns the default index off and configures two extra indexes, `acme` and `beta`, plant a verified cache file for each. Search offline in JSON. Search again with `--index` for each name, with `--json`, and with an unknown name. Then add a third index, `gamma`, that has no cache, and search with and without `--index acme`.

```sh
. "$JLIB"
cd "$JROOT/work/j08"; rm -rf px; mkdir px; cd px; git init -q
printf 'schema_version = 3\n\n[index]\ndefault = false\n\n[[index.extra]]\nname = "acme"\nsource = "https://plugins.acme.example/index.json"\n\n[[index.extra]]\nname = "beta"\nsource = "https://plugins.beta.example/index.json"\n' > slopvac.toml
"$VENV/bin/python" - <<'EOF'
import json, os
def entry(ns, pid, ver, src, fp, desc):
    key = {"key_id": "0123456789ABCDEF", "fingerprint": fp}
    return {"id": pid, "namespace": ns, "name": pid, "description": desc, "version": ver, "kind": "data", "slopvac_api": 1, "source": src, "publisher_key": key}
base = os.path.join(os.environ["XDG_CACHE_HOME"], "slopvac")
cache = os.path.join(base, "plugin-index")
os.makedirs(cache, exist_ok=True)
os.chmod(base, 0o700)
os.chmod(cache, 0o700)
def write(name, source, entries):
    entries.sort(key=lambda e: (e["namespace"], e["id"]))
    doc = json.dumps({"schema_version": 3, "plugins": entries}, indent=2) + "\n"
    record = {"schema_version": 2, "source": source, "fetched_at": "2026-12-01T00:00:00Z", "floor": None, "manifest": None, "statement": None, "minisig": None, "document": doc}
    path = os.path.join(cache, name + ".json")
    with open(path, "w") as f:
        json.dump(record, f)
    os.chmod(path, 0o600)
a, b = "a" * 64, "b" * 64
write("acme", "https://plugins.acme.example/index.json", [
    entry("acme", "terms-plus", "1.2.0", "oci://registry.acme.example/acme/terms-plus", a, "Extra terms for docs"),
    entry("acme", "style-kit", "0.3.0", "https://plugins.acme.example/style-kit-0.3.0.tar.gz", a, "Style rules")])
write("beta", "https://plugins.beta.example/index.json", [
    entry("acme", "terms-plus", "1.2.0", "oci://registry.beta.example/acme/terms-plus", b, "Extra terms for docs"),
    entry("beta", "terms-plus", "2.0.0", "oci://registry.beta.example/beta/terms-plus", b, "Beta terms")])
EOF
rows() { "$VENV/bin/python" -c 'import json,sys; d=json.load(open(sys.argv[1])); [print(l["namespace"], l["id"], l["version"], ",".join(x["index"] for x in l["listed_by"]), l["conflicting"], l["source"].split("/")[2]) for l in d["result"]["listings"]]' "$1"; }
sv_run "all" a.json "$DENY" "$SLOPVAC" plugins search terms --format json; rows a.json
sv_run "acme" b.json "$DENY" "$SLOPVAC" plugins search terms --index acme --format json; rows b.json
sv_run "beta" c.json "$DENY" "$SLOPVAC" plugins search terms --index beta --format json; rows c.json
sv_run "alias" d.json "$DENY" "$SLOPVAC" plugins search terms --json; cmp a.json d.json && echo "alias equals format json"
sv_run "none" e.json "$DENY" "$SLOPVAC" plugins search qqqqq --format json; rows e.json
sv_run "unknown" o.txt "$DENY" "$SLOPVAC" plugins search terms --index nosuch; grep -o '^error\[[a-z0-9-]*\]' o.txt
printf '\n[[index.extra]]\nname = "gamma"\nsource = "https://plugins.gamma.example/index.json"\n' >> slopvac.toml
sv_run "gamma" o.txt "$DENY" "$SLOPVAC" plugins search terms; grep -o '^[a-z]*\[[a-z0-9-]*\]' o.txt | sort -u
sv_run "gamma acme" f.json "$DENY" "$SLOPVAC" plugins search terms --index acme --format json; rows f.json
```

- **Expect:** `all exit=0` and three rows: `acme terms-plus 1.2.0 acme True registry.acme.example`, `acme terms-plus 1.2.0 beta True registry.beta.example` and `beta terms-plus 2.0.0 beta False registry.beta.example`. The two `acme/terms-plus` entries differ in source and key, so the search shows each as its own result, marks both `conflicting` and never merges them. `acme exit=0` with the one row `acme terms-plus 1.2.0 acme False registry.acme.example`: with one index selected, the other listing is out of the result, so it is not conflicting. `beta exit=0` with two rows, both `False`. `alias exit=0` and `alias equals format json`. `none exit=0` with no row. `unknown exit=2` with `error[index-unknown]`. `gamma exit=2` and the line `notice[offline-network-needed]`: the search reads the cache of each index and `gamma` has none. `gamma acme exit=0` and the same one `acme` row as before.
- **Expect (negative):** the search opens no connection and writes no cache file, and the `gamma` run that has no cache for one index does not stop `--index acme` from reading the cache of `acme`. The step asserts no description or label text.
- **Trace:** `docs/contract/plugin-index.md` sections 6 to 9 (`--index`, extra indexes, conflicting listings, offline reads of the cache, `index-unknown`, `offline-network-needed`), `crates/slopvac-plugins/src/index/cache.rs:46,164-175,531` (the cache record schema 2, one `<name>.json` per index, mode 0600 under a 0700 directory). The fixture writes the cache record by hand, because the 3.0 contract specifies the cache file's content and no command writes one without the network.

### S30 -- Search, add, outdated and update online with egress denied {#S30}

- **Do:** with the S29 project and the same cache files, run `plugins search` online (the offline guard unset) under `"$DENY"`, so every fetch fails. Then refuse `plugins add` for an unknown index name, list `outdated` for a path plugin in JSON, and run `plugins update`.

```sh
. "$JLIB"
cd "$JROOT/work/j08/px"
printf 'schema_version = 3\n\n[index]\ndefault = false\n\n[[index.extra]]\nname = "acme"\nsource = "https://plugins.acme.example/index.json"\n\n[[index.extra]]\nname = "beta"\nsource = "https://plugins.beta.example/index.json"\n' > slopvac.toml
mkdir -p "$JROOT/docker-empty"
OC() { env -u SLOPVAC_OFFLINE -u SLOPVAC_NO_UPDATE_CHECK -u XDG_RUNTIME_DIR -u REGISTRY_AUTH_FILE -u GITHUB_TOKEN -u SLOPVAC_OCI_USER -u SLOPVAC_OCI_TOKEN DOCKER_CONFIG="$JROOT/docker-empty" "$DENY" "$SLOPVAC" "$@"; }
sv_run "search" o.txt OC plugins search terms; grep -o '^[a-z]*\[[a-z0-9-]*\]' o.txt | sort | uniq -c | tr -s ' '
grep -c 'cached 2026-12-01T00:00:00Z' o.txt
sv_run "add unknown" o.txt OC plugins add terms-plus --index nosuch; grep -o '^error\[[a-z0-9-]*\]' o.txt
test -e .slopvac && echo "STATE WRITTEN" || echo "no .slopvac"
"$SLOPVAC" plugins new pd --dir plug/pd > /dev/null
"$DENY" "$SLOPVAC" plugins add pd --source plug/pd --version '^0.1' > /dev/null
sed -i.bak 's/^version = "0.1.0"/version = "0.2.0"/' plug/pd/slopvac-plugin.toml; rm plug/pd/slopvac-plugin.toml.bak
cp .slopvac/plugins.lock lock.before
sv_run "outdated" o.json OC plugins outdated --format json
"$VENV/bin/python" -c 'import json; d=json.load(open("o.json")); print(d["command"], d["result"]["plugins"], d["result"]["failed"])'
sv_run "update" o.txt OC plugins update; grep -o '^error\[[a-z0-9-]*\]' o.txt
cmp .slopvac/plugins.lock lock.before && echo "lock unchanged"
```

- **Expect:** `search exit=2`. The notice lines are `2 notice[index-fetch-failed]`, one per index, and the output shows the three cached listings: the count of lines with `cached 2026-12-01T00:00:00Z` is `3`. `add unknown exit=2` with `error[index-unknown]`, before any fetch, and `no .slopvac`. `outdated exit=0` and the line `outdated [] []`: the pinned path source has no newer-version feed, so it is neither outdated nor failed. `update exit=2` with `error[revocation-list-unavailable]`, because the online run cannot fetch the signed revocation list. The last line is `lock unchanged`.
- **Expect (negative):** the failed fetches reach no registry, drop no cached listing and rewrite no cache file, and the failed update does not move the lock to `0.2.0`.
- **Trace:** `docs/contract/plugin-index.md` section 9 (an index that cannot be fetched shows its cache and the notice `index-fetch-failed`; exit 2), `docs/contract/plugins.md` section 4 (`plugins update` refreshes the revocation list first).

### S31 -- Refuse a publish before the push {#S31}

- **Do:** build a plugin, then run `plugins publish` with no build output, a missing signature file, a file that is not a signature, and a destination that differs from the build. Also run it with each of `--format json` and `--json`, and with one required option left out. Every run is under `"$DENY"`.

```sh
. "$JLIB"
cd "$JROOT/work/j08"; rm -rf pp; mkdir pp; cd pp; git init -q; printf 'schema_version = 3\n' > slopvac.toml
"$SLOPVAC" plugins new pd --dir plug/pd > /dev/null
T=oci://ghcr.io/acme/pd
code() { grep -o '^error\[[a-z0-9-]*\]' o.txt | head -1; }
printf 'junk\n' > sig.minisig
sv_run "no build" o.txt "$DENY" "$SLOPVAC" plugins publish plug/pd --to "$T" --signature sig.minisig; code
env SOURCE_DATE_EPOCH=1700000000 "$SLOPVAC" plugins build plug/pd --to "$T" --key-id 0123456789abcdef > /dev/null
sv_run "no signature file" o.txt "$DENY" "$SLOPVAC" plugins publish plug/pd --to "$T" --signature missing.minisig; code
sv_run "bad signature" o.txt "$DENY" "$SLOPVAC" plugins publish plug/pd --to "$T" --signature sig.minisig; code
sv_run "other destination" o.txt "$DENY" "$SLOPVAC" plugins publish plug/pd --to oci://ghcr.io/acme/other --signature sig.minisig; code
rc=0; "$DENY" "$SLOPVAC" plugins publish plug/pd --to "$T" --signature sig.minisig --format json > j.json 2> j.err || rc=$?; echo "format json exit=$rc"
rc=0; "$DENY" "$SLOPVAC" plugins publish plug/pd --to "$T" --signature sig.minisig --json > k.json 2> k.err || rc=$?; echo "json exit=$rc"
"$VENV/bin/python" -c 'import json; a=json.load(open("j.json")); print(a["command"], a["error"]["code"], "result" in a)'
cmp j.json k.json && echo "alias equals format json"
sv_run "no to" o.txt "$DENY" "$SLOPVAC" plugins publish plug/pd --signature sig.minisig; code
sv_run "no signature" o.txt "$DENY" "$SLOPVAC" plugins publish plug/pd --to "$T"; code
sv_run "offline" o.txt env SLOPVAC_OFFLINE=1 "$DENY" "$SLOPVAC" plugins publish plug/pd --to "$T" --signature sig.minisig; code
```

- **Expect:** `no build exit=2` with `error[plugin-invalid]`. `no signature file exit=2` with `error[plugin-invalid]`. `bad signature exit=2` with `error[signature-invalid]`. `other destination exit=2` with `error[plugins-publish-destination-differs]`. `format json exit=2` and `json exit=2`, the line `publish signature-invalid False`, and `alias equals format json`. `no to exit=2` and `no signature exit=2`, each with `error[usage]`. `offline exit=2` with `error[signature-invalid]`: the signature check comes before any network need.
- **Expect (negative):** no run pushes anything: every run is under `"$DENY"`, and each refusal comes before the first registry request. The campaign still does not run a push that succeeds (S17).
- **Trace:** `docs/contract/plugins.md` section 8 (`plugins publish`; the trust store must pin the signing key), `crates/slopvac-plugins/src/publish.rs`, `docs/reference/cli.md` (`plugins publish`: `--to`, `--signature`, `--format`, `--json`).

### S32 -- Add from an index, with a namespace, an index name and a version {#S32}

- **Do:** with the network on, in a new project, search the default index for the first-party plugin `J08_INDEX_PLUGIN`, then add it by id alone. Read the config, the lock and the provenance record. In a second project, add it with `--namespace`, `--index` and `--version`, then by its `oci://` source. Then ask for a namespace that does not list it.

```sh
. "$JLIB"
J="$JROOT/work/j08"; cd "$J"; rm -rf net; mkdir -p net/a net/b; cd net/a; git init -q; printf 'schema_version = 3\n' > slopvac.toml
ON() { env -u SLOPVAC_OFFLINE "$SLOPVAC" "$@"; }
ID=${J08_INDEX_PLUGIN:-terms}
ON plugins search "$ID" --format json > s.json 2> s.err; echo "search exit=$?"
"$VENV/bin/python" -c 'import json,sys; d=json.load(open(sys.argv[1])); print([(l["namespace"], l["id"], [x["index"] for x in l["listed_by"]], l["source"].split("/")[2]) for l in d["result"]["listings"] if l["id"] == sys.argv[2]])' s.json "$ID"
ON plugins add "$ID" --format json > a.json 2> a.err; echo "add exit=$?"
"$VENV/bin/python" - "$ID" <<'EOF'
import json, os, sys, tomllib
pid = sys.argv[1]
add = json.load(open("a.json"))["result"]
cfg = [p for p in tomllib.load(open("slopvac.toml", "rb"))["plugins"] if p["id"] == pid]
lock = [p for p in tomllib.load(open(".slopvac/plugins.lock", "rb"))["plugins"] if p["id"] == pid][0]
print(add["id"], add["version_requirement"], add["version"] == lock["version"])
print(len(cfg), lock["source"].startswith("oci://ghcr.io/slopvac/"), sorted(lock["signature"]))
floors = json.load(open(os.path.join(os.environ["XDG_STATE_HOME"], "slopvac", "provenance.json")))["floors"]
print(len(floors), json.dumps(floors).count("ghcr.io") >= 1)
EOF
cd ../b; git init -q; printf 'schema_version = 3\n' > slopvac.toml
ON plugins add "$ID" --namespace slopvac --index slopvac --version '>=0.1' --format json > a.json 2> a.err; echo "pinned exit=$?"
"$VENV/bin/python" -c 'import json; r=json.load(open("a.json"))["result"]; print(r["version_requirement"])'
SRC=$("$VENV/bin/python" -c 'import tomllib; print(tomllib.load(open("../a/.slopvac/plugins.lock","rb"))["plugins"][0]["source"])')
rm -rf ../c; mkdir ../c; cd ../c; git init -q; printf 'schema_version = 3\n' > slopvac.toml
ON plugins add "$ID" --source "$SRC" --format json > a.json 2> a.err; echo "oci exit=$?"
cmp -s ../a/.slopvac/plugins.lock .slopvac/plugins.lock && echo "same lock as by id"
cd ..; rm -rf d; mkdir d; cd d; git init -q; printf 'schema_version = 3\n' > slopvac.toml
rc=0; ON plugins add "$ID" --namespace acme --format json > o.json 2> o.err || rc=$?; echo "other namespace exit=$rc"
"$VENV/bin/python" -c 'import json; a=json.load(open("o.json")); print(a["command"], a["error"]["code"], "result" in a)'
[ ! -e .slopvac/plugins.lock ] && ! grep -q plugins slopvac.toml && echo "config and lock untouched"
```

- **Expect:** `search exit=0` and one listing `('slopvac', '<id>', ['slopvac'], 'ghcr.io')`: the signed default index lists the plugin. `add exit=0`, then `<id> ^<version> True`: `plugins add` without `--source` resolves the id through the index and locks the newest version, with a caret requirement. `1 True ['key_id', 'not_before']`: the config holds one entry for the id, and the lock records the `oci://ghcr.io/slopvac/...` source with its verified signature. `1 True`: the add recorded one provenance floor, on `ghcr.io`. `pinned exit=0` and `>=0.1`. `oci exit=0` and `same lock as by id`. `other namespace exit=2`, then `add plugins-add-not-listed False` and `config and lock untouched`. The refused add runs in a fresh project `d`, because in `c` the id is already configured. `plugins add` refuses a configured id with `config-invalid-value` before it resolves a namespace (`crates/slopvac-plugins/src/cli.rs:2193`), so a retry there would test the wrong refusal.
- **Expect (negative):** no add writes a lock entry without a signature for an `oci://` source, and the refused add writes no lock and adds no `plugins` entry to the config of `d`.
- **Trace:** `docs/contract/plugins.md` section 8 (`plugins add` without `--source`, `plugins-add-not-listed` at lines 175 to 180), `docs/contract/plugin-index.md` sections 5 to 7 (the default index is signed), `docs/reference/cli.md` (`plugins add`: `--source`, `--version`, `--namespace`, `--index`).

### S33 -- Compare two versions with outdated and update {#S33}

- **Do:** with the network on, lock the version `J08_OLD_VERSION` of the plugin of S32, then run `outdated` and `update` in JSON. Run `outdated` again.

```sh
. "$JLIB"
J="$JROOT/work/j08"; cd "$J/net"; rm -rf u; mkdir u; cd u; git init -q; printf 'schema_version = 3\n' > slopvac.toml
ON() { env -u SLOPVAC_OFFLINE "$SLOPVAC" "$@"; }
ID=${J08_INDEX_PLUGIN:-terms}
OLD=${J08_OLD_VERSION:?name a published version of the plugin older than its newest}
ON plugins add "$ID" --version "=$OLD" --format json > a.json 2> a.err; echo "add exit=$?"
"$VENV/bin/python" -c 'import json; print(json.load(open("a.json"))["result"]["version"])'
sed -i.bak "s/^version = \"=$OLD\"/version = \">=$OLD\"/" slopvac.toml; rm slopvac.toml.bak
ON plugins outdated --format json > o.json 2> o.err; echo "outdated exit=$?"
"$VENV/bin/python" -c 'import json,sys; r=json.load(open(sys.argv[1]))["result"]; print([(p["id"], p["locked"], "update" in p) for p in r["plugins"]], r["failed"])' o.json
ON plugins update --format json > u.json 2> u.err; echo "update exit=$?"
"$VENV/bin/python" - "$ID" "$OLD" <<'EOF'
import sys, tomllib
lock = [p for p in tomllib.load(open(".slopvac/plugins.lock", "rb"))["plugins"] if p["id"] == sys.argv[1]][0]
print(lock["version"] != sys.argv[2], sorted(lock["signature"]))
EOF
ON plugins update --json > j.json 2> j.err; echo "again exit=$?"
ON plugins outdated --format json > o.json 2> o.err; echo "outdated exit=$?"
"$VENV/bin/python" -c 'import json,sys; r=json.load(open(sys.argv[1]))["result"]; print(r["plugins"], r["failed"])' o.json
```

- **Expect:** `add exit=0` and `<old>`: the lock holds `J08_OLD_VERSION`, and the config then allows newer ones. `outdated exit=0` and `[('<id>', '<old>', True)] []`: the later version is in range. `update exit=0`, then `True ['key_id', 'not_before']`: the lock moves to the later version with its verified signature. `again exit=0`. `outdated exit=0` and `[] []`.
- **Expect (negative):** `outdated` changes neither the config nor the lock, and `update` does not drop the signature of the entry.
- **Trace:** `docs/contract/plugins.md` section 8 (`plugins outdated`, `plugins update`) and the JSON fields of `outdated` (`plugins`, `locked`, `update`, `failed`), `docs/reference/cli.md`.

### S34 -- Hold and override the provenance floor {#S34}

- **Do:** in the project of S32, drop the `signature` of the verified lock entry and run `sync`, `trust` and `lint`, which all check the floor. Run `sync` with `--allow-provenance-downgrade`. Restore the lock and sync. Every run is under `"$DENY"`: the floor check comes before any fetch.

```sh
. "$JLIB"
J="$JROOT/work/j08"; cd "$J/net/a"
ID=${J08_INDEX_PLUGIN:-terms}
code() { grep -o '^error\[[a-z0-9-]*\]' o.txt | head -1; }
cp .slopvac/plugins.lock lock.good
"$VENV/bin/python" - <<'EOF'
import re
text = open(".slopvac/plugins.lock").read()
text = re.sub(r"\n\[plugins\.signature\]\n(?:[a-z_]+ = .*\n)+", "\n", text, count=1)
open(".slopvac/plugins.lock", "w").write(re.sub(r"\nsignature = \{[^}]*\}\n", "\n", text, count=1))
EOF
"$VENV/bin/python" -c 'import tomllib; print(sum("signature" in p for p in tomllib.load(open(".slopvac/plugins.lock","rb"))["plugins"]))'
sv_run "sync" o.txt "$DENY" "$SLOPVAC" plugins sync; code
sv_run "trust" o.txt "$DENY" "$SLOPVAC" plugins trust "$ID"; code
printf 'Plain words.\n' > d.md
sv_run "lint" o.txt "$DENY" "$SLOPVAC" lint d.md; code
sv_run "allow" o.txt "$DENY" "$SLOPVAC" plugins sync --allow-provenance-downgrade; code
cp lock.good .slopvac/plugins.lock
sv_run "restored" o.txt "$DENY" "$SLOPVAC" plugins sync
```

- **Expect:** `0`: the entry has no signature table. `sync exit=2`, `trust exit=2` and `lint exit=2`, each with `error[lock-provenance-downgrade]`. `allow exit=2` with `error[sync-unsigned]`: the flag waives the floor comparison, not the signature of an `oci://` entry. `restored exit=0`.
- **Expect (negative):** no refused run installs, trusts or lints with the unsigned entry, and no run reaches the network.
- **Trace:** `docs/contract/plugins.md` section 7 (the provenance floor; an entry that drops its signature is a downgrade, not `sync-unsigned`; the flag does not waive a signature), `docs/reference/cli.md` (`--allow-provenance-downgrade` of `sync`, `update` and `trust`).

### S35 -- Rotate a key on a registry host {#S35}

- **Do:** after S32 cached the revocation list, make two minisign keys, and pin the first for the namespace `rotns` on the registry host `example.com`. Write a rotation statement to the second, and sign it with both. Rotate under `"$DENY"`, then replay the same statement, then rotate to a third key with a statement that has the same `notBefore`.

```sh
. "$JLIB"
J="$JROOT/work/j08"; cd "$J/net"; rm -rf rot; mkdir rot; cd rot
TS="$XDG_STATE_HOME/slopvac/trust.json"
for k in old new third; do minisign -G -W -f -p "$k.pub" -s "$k.key" > /dev/null; done
"$VENV/bin/python" - <<'EOF'
import base64, hashlib, json
keys = {}
for name in ("old", "new", "third"):
    line = open(name + ".pub").read().splitlines()[1]
    raw = base64.b64decode(line)
    keys[name] = (line, raw[2:10][::-1].hex().upper(), hashlib.sha256(raw).hexdigest())
    open(name + ".fp", "w").write(keys[name][2])
statement = {"namespace": "rotns", "newKey": keys["new"][0], "newKeyId": keys["new"][1],
             "notBefore": "2026-12-01T00:00:00Z", "oldKeyId": keys["old"][1], "schema_version": 1, "type": "rotation"}
open("rotation.json", "w").write(json.dumps(statement, sort_keys=True, separators=(",", ":")))
again = dict(statement, newKey=keys["third"][0], newKeyId=keys["third"][1], oldKeyId=keys["new"][1])
open("rotation2.json", "w").write(json.dumps(again, sort_keys=True, separators=(",", ":")))
EOF
minisign -S -s old.key -m rotation.json -x old.minisig > /dev/null
minisign -S -s new.key -m rotation.json -x new.minisig > /dev/null
minisign -S -s new.key -m rotation2.json -x new2.minisig > /dev/null
minisign -S -s third.key -m rotation2.json -x third2.minisig > /dev/null
OLDFP=$(cat old.fp); NEWFP=$(cat new.fp); THIRDFP=$(cat third.fp)
sv_run "pin" o.txt "$DENY" "$SLOPVAC" plugins pin rotns "$OLDFP" --key old.pub --registry example.com
sv_run "rotate" o.txt "$DENY" "$SLOPVAC" plugins rotate rotns "$NEWFP" --statement rotation.json --old-signature old.minisig --new-signature new.minisig --registry example.com
"$VENV/bin/python" - "$TS" "$OLDFP" "$NEWFP" <<'EOF'
import json, sys
fp = {sys.argv[2]: "old", sys.argv[3]: "new"}
print(sorted((p["registry"], p["namespace"], fp.get(p["fingerprint"], "other")) for p in json.load(open(sys.argv[1]))["pins"] if p["namespace"] == "rotns"))
EOF
sv_run "replay" o.txt "$DENY" "$SLOPVAC" plugins rotate rotns "$NEWFP" --statement rotation.json --old-signature old.minisig --new-signature new.minisig --registry example.com
grep -o '^error\[[a-z0-9-]*\]' o.txt | head -1
sv_run "rollback" o.txt "$DENY" "$SLOPVAC" plugins rotate rotns "$THIRDFP" --statement rotation2.json --old-signature new2.minisig --new-signature third2.minisig --registry example.com
grep -o '^error\[[a-z0-9-]*\]' o.txt | head -1
```

- **Expect:** `pin exit=0`. `rotate exit=0`, then `[('example.com', 'rotns', 'new')]`: the pin of `example.com` moves to the new key, and no pin of `rotns` on another host appears. `replay exit=2` and `error[rotation-invalid]`: after the first rotation the pin holds the new key, so the statement's `oldKeyId` no longer matches it. `rollback exit=2` and `error[rotation-rollback]`: a statement from the new key to a third key with the same `notBefore` as the rotation that set the pin is a rollback, and a later rotation needs a later `notBefore`.
- **Expect (negative):** the rotation fetches nothing: it runs under `"$DENY"` and uses the revocation list that the online add of S32 cached.
- **Trace:** `docs/contract/plugins.md` section 8 (`plugins rotate`) and section 12 (K19, K20; K19 is the rollback of `rollback`), `docs/contract/threat-model.md` section 5.2 (the rotation statement), `docs/reference/cli.md` (`plugins rotate --registry`).

### S36 -- Serve a reporter hook from a local code plugin {#S36}

- **Do:** write a code plugin that answers the protocol for one reporter hook, with a command that is a Python script. Validate, add and trust it, list the hook in `[hooks]`, and lint with the selector `--format plugin:hookdemo:rep`.

```sh
. "$JLIB"
cd "$JROOT/work/j08"; rm -rf ph; mkdir ph; cd ph; git init -q; printf 'schema_version = 3\n' > slopvac.toml
"$SLOPVAC" plugins new hookdemo --dir plug/hookdemo > /dev/null
rm -f plug/hookdemo/categories/*.json; rmdir plug/hookdemo/categories
printf 'schema_version = 3\nid = "hookdemo"\nversion = "0.1.0"\nslopvac_api = 1\nkind = "code"\ndescription = "A reporter."\n\n[plugin]\nnetwork = false\nhooks = [{ kind = "reporter", id = "rep" }]\nfeatures = { required = [], optional = [] }\ncommand = "run"\n' > plug/hookdemo/slopvac-plugin.toml
printf '#!%s/bin/python\n' "$VENV" > plug/hookdemo/run
cat >> plug/hookdemo/run <<'EOF'
import json, sys
def read():
    length = None
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        if line in (b"\r\n", b"\n"):
            break
        name, _, value = line.decode().partition(":")
        if name.lower() == "content-length":
            length = int(value)
    return json.loads(sys.stdin.buffer.read(length))
def send(obj):
    body = json.dumps(obj).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    sys.stdout.buffer.flush()
hooks = [{"kind": "reporter", "id": "rep"}]
caps = {"hooks": hooks, "features": {"required": [], "optional": []}, "requiresNetwork": False}
limits = {"maxMessageBytes": 65536, "maxBatchDocuments": 64, "maxInFlight": 1}
while True:
    msg = read()
    if msg is None or msg.get("method") == "exit":
        break
    method = msg.get("method")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": msg["id"], "result": {"protocolVersion": 1, "pluginInfo": {"name": "hookdemo", "version": "0.1.0"}, "capabilities": caps, "limits": limits}})
    elif method == "reporter/render":
        send({"jsonrpc": "2.0", "id": msg["id"], "result": {"output": "hookdemo-report\n", "media_type": "text/plain"}})
    elif method == "shutdown":
        send({"jsonrpc": "2.0", "id": msg["id"], "result": None})
EOF
chmod 755 plug/hookdemo/run
sv_run "validate" o.txt "$SLOPVAC" plugins validate plug/hookdemo
sv_run "add" o.txt "$DENY" "$SLOPVAC" plugins add hookdemo --source plug/hookdemo
sv_run "trust" o.txt "$DENY" "$SLOPVAC" plugins trust hookdemo
printf 'Hello there.\n' > d.md
printf '\n[hooks]\nreporters = ["hookdemo:rep"]\n' >> slopvac.toml
sv_run "lint" o.txt "$DENY" "$SLOPVAC" lint d.md --format plugin:hookdemo:rep; cat o.txt
```

- **Expect:** `validate exit=0`, `add exit=0` and `trust exit=0`. On 3.0, `lint exit=0` and the output is the one line `hookdemo-report`: the host spawns the trusted plugin once, sends `initialize`, one `reporter/render` request, `shutdown` and `exit`, and prints the `output` of the result.
- **Expect (negative):** the plugin starts only after `plugins trust`: the hash covers the declaration, so a plugin that lists another hook than its manifest declares fails with `plugin-declaration-mismatch` (S28 covers the refusals that need no spawn).
- **Trace:** `docs/contract/plugin-protocol.md` sections 2 to 5 (framing, lifecycle, declaration, `reporter/render`), `docs/contract/config.md` section 1.3.4 (`[hooks]`), PR #1616 (the reporter selector). This step is the success case that S28 lacks.

### S37 -- Read the JSON alias of each plugin command {#S37}

- **Do:** under `"$DENY"`, run `plugins list`, `outdated`, `update`, `sync` and `add` with `--format json` and with `--json`, each pair in a project of its own. Compare the standard output of the two runs byte for byte.

```sh
. "$JLIB"
J="$JROOT/work/j08"; cd "$J"; rm -rf pa; mkdir pa; cd pa; git init -q; printf 'schema_version = 3\n' > slopvac.toml
"$SLOPVAC" plugins new pd --dir plug/pd > /dev/null
pair() {
  a="$1"; shift
  rc1=0; "$DENY" "$SLOPVAC" plugins "$@" --format json > "$a.f.json" 2> "$a.f.err" || rc1=$?
  rc2=0; "$DENY" "$SLOPVAC" plugins "$@" --json > "$a.j.json" 2> "$a.j.err" || rc2=$?
  echo "$a exit=$rc1/$rc2"; cmp "$a.f.json" "$a.j.json" && echo "$a: --json equals --format json"
}
pair list list
pair outdated outdated
pair update update
pair sync sync
for f in f j; do
  case $f in f) opt="--format json" ;; *) opt="--json" ;; esac
  cd "$J"; rm -rf "pb$f"; mkdir "pb$f"; cd "pb$f"; git init -q; printf 'schema_version = 3\n' > slopvac.toml; cp -R ../pa/plug .
  rc=0; "$DENY" "$SLOPVAC" plugins add pd --source plug/pd $opt > add.json 2> add.err || rc=$?; echo "add $f exit=$rc"
done
cmp "$J/pbf/add.json" "$J/pbj/add.json" && echo "add: --json equals --format json"
"$VENV/bin/python" -c 'import json; d=json.load(open("add.json")); print(d["command"], d["result"]["id"])'
```

- **Expect:** the pairs print `list exit=0/0`, `outdated exit=2/2`, `update exit=2/2` and `sync exit=0/0`, each followed by `<command>: --json equals --format json`. `outdated` and `update` exit 2 because the offline guard of the recipe refuses them (the JSON document holds the error `offline-network-needed`). `add f exit=0` and `add j exit=0`, `add: --json equals --format json`, and the line `add pd`.
- **Expect (negative):** the alias gives no field that `--format json` lacks, and no run reaches the network.
- **Trace:** `docs/reference/cli.md` (`--json`: alias for `--format json` of `plugins list`, `add`, `search`, `sync`, `outdated`, `update` and `publish`). S29 and S31 cover `search` and `publish`.

### S38 -- Refuse a revoked plugin from a cached revocation list {#S38}

- **Do:** add the fixture plugin by path and trust it, so that both gates are open. Then place the signed revocation list of the fixture in the state directory as the cache, and run `plugins sync` and `lint` offline. Put the earlier cache back.

```sh
. "$JLIB"
: "${J08_REVOKED_FIXTURE:?see P8}"
J="$JROOT/work/j08"; cd "$J"; rm -rf rv; mkdir rv; cd rv; git init -q; printf 'schema_version = 3\n' > slopvac.toml
cp -R "$J08_REVOKED_FIXTURE/plugin" plug
printf 'Utilize the tool.\n' > u.md
CACHE="$XDG_STATE_HOME/slopvac/revocations.json"; mkdir -p "$(dirname "$CACHE")"
[ -e "$CACHE" ] && cp "$CACHE" cache.keep
sv_run "add" a.json "$DENY" "$SLOPVAC" plugins add revoked-demo --source plug --format json
sv_run "trust" t.txt "$DENY" "$SLOPVAC" plugins trust revoked-demo
"$VENV/bin/python" - "$J08_REVOKED_FIXTURE/revocations.json" <<'EOF2'
import json, sys, tomllib
lock = [p for p in tomllib.load(open(".slopvac/plugins.lock", "rb"))["plugins"] if p["id"] == "revoked-demo"][0]
cache = json.load(open(sys.argv[1]))
named = json.loads(cache["statement"])["digests"]
print(sorted(cache), lock["digest"] in named)
EOF2
cp "$J08_REVOKED_FIXTURE/revocations.json" "$CACHE"; cp "$CACHE" cache.placed
rc=0; "$DENY" "$SLOPVAC" plugins sync --format json > s.json 2> s.err || rc=$?; echo "sync exit=$rc"
"$VENV/bin/python" -c 'import json; d=json.load(open("s.json")); print(d["command"], d["error"]["code"], "result" in d)'
rc=0; "$DENY" "$SLOPVAC" lint --format json u.md > l.json 2> l.err || rc=$?; echo "lint exit=$rc"
grep -o '^error\[[a-z0-9-]*\]' l.err | head -1
"$VENV/bin/python" -c 'import json; d=json.load(open("l.json")); print([f["rule_id"] for x in d.get("documents", []) for f in x["findings"] if f["rule_id"].startswith("revoked-demo:")])' || echo "no report"
cmp "$CACHE" cache.placed && echo "cache unchanged"
if [ -e cache.keep ]; then cp cache.keep "$CACHE"; else rm -f "$CACHE"; fi
```

- **Expect:** `add exit=0` and `trust exit=0`: the plugin is trusted before the list exists, and `plugins add` of a path source needs no network. The fixture check prints `['fetched_at', 'minisig', 'schema_version', 'statement'] True`: the cache holds the release-signed statement and names the digest that the lock pins. `sync exit=2`, then `sync plugin-revoked False`: a failure document with an `error` object and no `result`. `lint exit=2`, then `error[plugin-revoked]`, then `[]`: no rule of the plugin runs, although the trust store still holds its hash. `cache unchanged`: the offline commands read the cache and write nothing.
- **Expect (negative):** a revoked plugin is not usable because it is trusted, and neither command fetches the list: both run under `"$DENY"`. A list that does not verify gives `revocation-cache-invalid` instead (`docs/contract/policies.md`), so the `plugin-revoked` exit proves that the signature of the fixture verified against the compiled release key.
- **Trace:** `docs/contract/policies.md:601` (`plugin-revoked`: `plugins sync` and the synced-plugin load refuse a locked artifact that the cached list names, "also when its hash is trusted"), `docs/contract/policies.md` section 1.7 and the `revocation-cache-invalid` row (the cache is read offline, never refreshed), `docs/contract/threat-model.md` R3, `crates/slopvac/tests/it/synced_signature.rs:585-640` (the same refusal at the library level). A list that the release root signs is the only one the candidate accepts, so P8 supplies it.

### S39 -- Give each config its own data plugin set {#S39}

- **Do:** put a data plugin in a nested config only, trust it, and lint a document under each config alone and then both in one run.

```sh
. "$JLIB"
J="$JROOT/work/j08"; cd "$J"; rm -rf pc; mkdir pc; cd pc; git init -q; printf 'schema_version = 3\n' > slopvac.toml
mkdir sub other; printf 'Utilize the tool.\n' > sub/u.md; cp sub/u.md other/u.md
"$SLOPVAC" plugins new demo-data --dir sub/plug/demo-data > /dev/null
printf 'schema_version = 3\n' > sub/slopvac.toml
(cd sub && sv_run "add" ../o.txt "$DENY" "$SLOPVAC" plugins add demo-data --source plug/demo-data && sv_run "trust" ../o.txt "$DENY" "$SLOPVAC" plugins trust demo-data)
ls sub/.slopvac/plugins.lock > /dev/null && test ! -e .slopvac && echo "lock under sub only"
for d in sub other; do
  rc=0; "$DENY" "$SLOPVAC" lint $d/u.md --format json > l.json 2> l.err || rc=$?
  "$VENV/bin/python" -c 'import json,sys; d=json.load(open("l.json")); print(sys.argv[1], sys.argv[2], sorted({f["rule_id"] for x in d["documents"] for f in x["findings"] if f["plugin"] == "demo-data"}))' $d $rc
done
rc=0; "$DENY" "$SLOPVAC" lint sub/u.md other/u.md --format json > l.json 2> l.err || rc=$?
"$VENV/bin/python" -c 'import json,sys; d=json.load(open("l.json")); print("both", sys.argv[1], [(x["path"], len([f for f in x["findings"] if f["plugin"] == "demo-data"])) for x in d["documents"]])' $rc
```

- **Expect:** `add exit=0`, `trust exit=0` and `lock under sub only`: the lock sits under the nested config and the root has none. Then `sub 0 ['demo-data:words.utilize']`: a document under the nested config takes the plugin of that config. `other 0 []`: a document under the root config, which lists no plugin, gets no finding of it. `both 0 [('sub/u.md', 1), ('other/u.md', 0)]`: one run over both documents applies the plugin to the first only.
- **Expect (negative):** the plugin of the nested config does not apply to a document outside that config, and no run reaches the network.
- **Trace:** `docs/contract/config.md` section 1.3.5 (a data-plugin run: each input takes `[[plugins]]` from its own effective config and the lock under the root of its nearest config; inputs with one nearest config share one load). Behaviour of 3.0 after #1712 (per-file config slice 3).

### S40 -- Let a nested config that extends the root config use its plugins {#S40}

- **Do:** put a data plugin in the root config, trust it, and give two nested directories their own configs that list no plugin: one extends the root config, the other does not. Lint a document in the root and in each nested directory.

```sh
. "$JLIB"
J="$JROOT/work/j08"; cd "$J" && rm -rf pi && mkdir pi && cd pi && git init -q || exit 1; printf 'schema_version = 3\n' > slopvac.toml
mkdir sub flat; printf 'Utilize the tool.\n' > u.md; cp u.md sub/u.md; cp u.md flat/u.md
"$SLOPVAC" plugins new demo-data --dir plug/demo-data > /dev/null
sv_run "add" o.txt "$DENY" "$SLOPVAC" plugins add demo-data --source plug/demo-data && sv_run "trust" o.txt "$DENY" "$SLOPVAC" plugins trust demo-data
printf 'schema_version = 3\nextends = ["../slopvac.toml"]\n' > sub/slopvac.toml
printf 'schema_version = 3\n' > flat/slopvac.toml
rc=0; "$DENY" "$SLOPVAC" lint u.md sub/u.md flat/u.md --format json > l.json 2> l.err || rc=$?
"$VENV/bin/python" -c 'import json,sys; d=json.load(open("l.json")); print("all", sys.argv[1], [(x["path"], len([f for f in x["findings"] if f["plugin"] == "demo-data"])) for x in d["documents"]])' $rc
```

- **Expect:** `add exit=0`, `trust exit=0` and `all 0 [('u.md', 1), ('sub/u.md', 1), ('flat/u.md', 0)]`: the nested config that extends the root config keeps the plugin list of the root config, and uses its lock. The nested config that does not extend the root config takes none of its plugins.
- **Expect (negative):** a nested config with no `extends` does not inherit the plugins of the root config, and no run reaches the network.
- **Trace:** `docs/contract/config.md` section 1.3.5 ("A nested config can extend the `slopvac.toml` of a directory above its root and keep the effective list of that file" and "A child config that does not extend the root config takes none of its plugins, hooks or formats"), PR #1746 (a nested config that extends the root uses the root's lock), PR #1751 (each input takes its plugins from its own effective config).

## Success criteria

- SC1: The refusals of S3, S14, S15, S16, S24 and S28 give the exit code and the code that each Expect names. 0 files change in the trust store (S14, S15), the plugin directory (S3, S16), or the config and lock (S24).
- SC2: After S13 the user's trust file holds exactly 2 pins, `('example.com', 'acme')` and `('ghcr.io', 'acme')`.
- SC3: S21 to S23 show the trust gate of a data plugin. `lint` exits 2 with `plugin-untrusted` before trust and after untrust, and 0 with the plugin rule after `plugins trust` or with the listed `env_hash` in `SLOPVAC_TRUST`.
- SC4: S16 gives two layouts with the same digest from the same inputs, and both builds exit 0.
- SC5: No step pushes a plugin (S31 runs `plugins publish` only to its refusals), and no step but S32 and S33 reaches the network. Every other step that adds, syncs, trusts or lints with a plugin runs under `"$DENY"`, and S19 ends with exit 2 for `sync`, `search` and `update`.
- SC6: S26 loads a changed path data plugin under its earlier trust in 3 of 3 commands (`sync`, `status`, `lint`) and leaves the lock byte-identical.
- SC9: S38 refuses the revoked, trusted plugin in 2 of 2 commands (`sync`, `lint`) with `plugin-revoked`, from the cache alone and with the network denied.
- SC10: S39 applies a data plugin of a nested config to the documents under that config and to no other document, in 1 run over both and in 2 separate runs.
- SC11: S40 applies the plugin of the root config to 2 of 3 documents: the root's own and the one under a nested config that extends it. The one under a nested config without `extends` gets none.
- SC8: S32 locks the plugin by id with a verified signature and 1 provenance floor, and S33 moves the lock from the old to the later version. S34 refuses the unsigned entry in 3 of 3 commands, and S35 moves 1 pin to the new key.
- SC7: S29 gives 3 listings for the 2 extra indexes with both `acme/terms-plus` entries marked `conflicting`, `--index` limits the result to one index, and `--json` equals `--format json` byte for byte. S30 and S31 exit 2 with the documented code for every refusal, and push nothing.

## Known gaps

- G1: No step runs a `plugins publish` that pushes: the campaign pushes to no registry (S17). S31 covers every refusal that comes before the push. The push itself is open. Unconfirmed.
- G2: Resolved by S35, which rotates a pin on `example.com` with a list that the online add of S32 cached. The failure of a lock entry signed by the old key after a rotation (K16) needs a publisher that signs with the rotated key, and no step covers it. Unconfirmed.
- G3: Resolved by S32: `plugins add` by id from the default index, with `--namespace`, `--index` and `--version`, and by its `oci://` source. The refusals `plugins-add-namespace-ambiguous` and `plugins-add-listing-conflict` need two live indexes that list one id, and no step covers them. Unconfirmed.
- G4: S32 covers the `oci://` source and S33 covers `outdated` and `update` across two published versions. The `https://` and `git+https://` sources need a published archive or a repository whose root is a plugin, and no step covers them. Unconfirmed.
- G5: The offline refusals `offline-network-needed` of `add`, `outdated` and `update` are not run under `"$DENY"` alone: S29 covers `search` offline from a cache, and S30 covers the online runs with egress denied. Unconfirmed.
- G6: S34 covers the provenance floor of `sync`, `trust` and `lint` and the flag on `sync`. The flag on `update` and `trust`, and the declaration diff that `plugins update` prints for a code plugin, need a code plugin with two published versions. The other hook kinds are J18's. Unconfirmed.
- G7: Partly resolved: step S19 runs the online commands under `"$DENY"` with the credential inputs of the OCI client neutralised. It confirms the refusals when the network is down. The retired step S18 read the live revocation list and the default plugin index, and no step confirms that read, because a run with egress denied cannot reach them. Whether the default index is published stays JV-0010. Unconfirmed.
- G8: The retired step S16a built a path plugin in place, then ran `plugins sync` with `target/` present. A replay under `"$DENY"` against `3.0.0rc10` gave `digest-mismatch` again (JV-0009). `docs/contract/plugins.md` section 8 says that `plugins validate` and `plugins build` pass over the top-level `target` directory, and does not say whether the lock digest of a path source covers `target`. Whether it should is a product decision, so no step asserts it. Unconfirmed.
- G9: Resolved by S20, which runs the add of the retired step S5 under `"$DENY"`.
- G10: Resolved by S22, which lints with the plugin rule of the retired step S6 under `"$DENY"`.
- G11: Resolved by S25, which runs the JSON sync of the retired step S7 under `"$DENY"`.
- G12: Resolved by S24, which runs the refused adds of the retired step S8 under `"$DENY"`.
- G13: Resolved by S22 to S24: on 3.0 `plugins trust` and `plugins untrust` take a data plugin (#1608), and S24 covers `plugins-unknown-plugin`, the other refusal of the retired step S9.
- G14: Resolved by S26, which runs the changed-tree checks of the retired step S10 under `"$DENY"`.
- G15: Resolved by S27, which adds a code plugin whose command has mode 0755 under `"$DENY"` (JV-0007).
- G16: Resolved by S27, which adds and trusts a code plugin whose command has mode 0644 under `"$DENY"`.
- G17: The retired step S12a read the help text of `plugins trust`. A help text is wording, so no step reads it. JV-0008 was fixed by #1277.
- G18: No step covers the `plugin-hosts` limit: a config that routes the `lint` hooks of more than 8 code plugins stops the run with `config-budget-exceeded` and `data.budget = "plugin-hosts"` (`docs/contract/config.md` section 1.3.5, PR #1724). The contract reads no lock, manifest or install for this check, so a journey needs only a config with 9 `[[plugins]]` declarations (`p0` to `p8`, each with a `source`) and 9 `[hooks].taggers` routes (`p0:t` to `p8:t`). The declarations alone route no hook and count nothing. It needs no installed plugin, and no step builds it. The Rust test `the_plugin_hosts_limit_is_checked_before_any_plugin_is_read` (`crates/slopvac/tests/it/per_file_plugins.rs`) covers the refusal at 9 and, at 8, the pass of the budget check: the fixture still exits 2 for the missing lock, with no `config-budget-exceeded` notice. So the gap is in the journey only. Unconfirmed.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
- **Δ10** 2026-12-29 · S26 · script-fix
  The sync check of S26 prints `no plugins-sync code` when none appears, and the codes when one does, so the step shows a failure. The old `grep | sort -u` pipeline exited 0 in both cases.
  Evidence: run of S26 on the rc.15 candidate · by: rc.15 cut fixes
- **Δ5** 2026-12-24 · S1 · behavior-change
  `plugins list` reports the compat styles of the core in `core.compat_styles`, not in `provides.styles`.
  Evidence: PR #1690, `docs/contract/plugins.md` (`list`) · by: journey-scribe (intent-gated)
- **Δ2** 2026-12-22 · +S21, +S22, +S23, +S28 · behavior-change A data plugin needs trust before
  its files load. `lint` exits 2 with `plugin-untrusted`, `plugins trust` and `untrust` take
  data plugins, and `plugins sync` notes each untrusted one. `[hooks]` lists the code hooks that
  `lint` may call, and a hook route that no listed plugin declares, or a `--format
  plugin:<plugin>:<hook>` selector that `[hooks]` does not list, exits 2 before any spawn.
  Evidence: PR #1608 (data-plugin trust, `[hooks]`), #1616 (reporter selector), #1621 (fixer
  hook), `docs/contract/plugins.md` section 8, `docs/contract/config.md` section 1.3.4 · by:
  coder agent (intent-gated)
- **Δ3** 2026-12-23 · S32, S33, S34, S35 · behavior-change The index add, the version update,
  the provenance floor and a successful rotation are steps of 3.0 behaviour. They run against
  the signed default index and its revocation list, with the network on. Evidence:
  `docs/contract/plugins.md` sections 7 and 8, `docs/contract/plugin-index.md` section 5 · by:
  journey-scribe (intent-gated)
- **Δ4** 2026-12-24 · S32, +S38 · behavior-change
  S32 tests the namespace refusal in a fresh project, because a configured id is refused before namespace resolution. S38 proves that a cached, release-signed revocation list overrides existing trust offline.
  Evidence: `docs/contract/plugins.md:175-180`, `docs/contract/policies.md:601` · by: journey-scribe (intent-gated)
- **Δ6** 2026-12-25 · +S40 · behavior-change
  A nested config that lists no plugin inherits the plugins of the root config. The step states the 3.0 behaviour; the code does not do this yet.
  Evidence: owner decision 2026-12-25 · by: journey sweep
- **Δ7** 2026-12-28 · S35, S40 · behavior-change
  S35 replays the statement and expects `rotation-invalid`, and adds a same-`notBefore` statement to a third key for `rotation-rollback`. S40 follows the contract: a nested config inherits the root's plugins through `extends`, not by listing none.
  Evidence: `docs/contract/config.md` section 1.3.5, `docs/contract/plugins.md` section 12 (K19), PR #1746, PR #1751 · by: journey sweep
- **Δ5** 2026-12-25 · +S39, S36 · behavior-change
  S39 covers the plugin sets of #1712, one data plugin set for each config. S36 now answers `initialize` with the object form of `pluginInfo` (`name` and `version`) that the schema requires.
  Evidence: `docs/contract/config.md` section 1.3.5, `schemas/v3/plugin-protocol.schema.json` · by: journey-scribe (intent-gated)
- **Δ7** 2026-12-25 · S20, S26 · behavior-change
  A path source that names a project directory is used in place, and the lock holds no digest for it. S20 checks that the entry has no digest. S26 now shows that a changed path data plugin loads with no new trust, where it was refused before.
  Evidence: #1776, `docs/contract/plugins.md` sections 7 and 8, `docs/contract/threat-model.md` section 5.4 · by: agent (intent-gated)
- **Δ9** 2026-12-28 · S23 · behavior-change
  `plugins list --format json` gives a project-directory data plugin its `SLOPVAC_TRUST` value as `env_hash`, and `plugins trust` and `plugins status` print it as `SLOPVAC_TRUST hash: <hash>`. S23 copies `env_hash` into `SLOPVAC_TRUST`, because the hash that `plugins trust` records keys on the location.
  Evidence: #1776, `docs/contract/policies.md` section 1.6, `docs/contract/plugins.md` sections 8 and 8.1 · by: journey sweep 2
