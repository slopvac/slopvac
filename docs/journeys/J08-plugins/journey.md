---
id: J08
title: Add, trust and publish plugins
version: 2
status: draft
last_reviewed: 2026-12-13
actors: [cli-user, plugin-author]
surfaces: [plugins]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory, docs/contract/plugins.md, docs/contract/plugin-index.md, docs/contract/config.md, docs/contract/threat-model.md, docs/contract/policies.md, docs/reference/cli.md, CHANGELOG.md, "#1608", "#1616", "#1621"]
---

## Goal

A user adds data plugins and code plugins to a project, trusts them and lints with them, and a plugin author creates, tests and builds one. Done means the project config, the lock and the trust store hold the documented state after each subcommand that this journey runs; a data plugin loads only after the user trusts it; a changed plugin tree is refused; each refusal reports its documented code with exit 2 (exit 1 for a problem in a plugin file); and no step reaches the network.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test. The steps use `$VENV`, `$SLOPVAC`, `$JROOT`, `$DENY` and `$XDG_STATE_HOME` from that recipe.
- P2: `JLIB` holds the absolute path of `docs/journeys/lib/sv.sh` in the checkout under test. The steps source it. It defines `sv_run LABEL OUT CMD...`, which runs `CMD` with standard output and standard error in the file `OUT`, prints `LABEL exit=N` (`exit=N` for an empty label) and never stops the `set -e` session. A step filters `OUT` after it, so a pipe never hides the exit status of the CLI.
- P3: The steps run in the order of the step list. S5 to S12, S12a, S16a and S18 are retired. The steps share one project directory, `$JROOT/work/j08/p`, which holds a `slopvac.toml` that has only `schema_version = 3`. S19 and S27 use their own directories. This block creates the project:

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
J="$JROOT/work/j08"; rm -rf "$J"; mkdir -p "$J/p"; cd "$J/p"; git init -q
printf 'schema_version = 3\n' > slopvac.toml
```

- P4: No step runs `plugins publish` (S17). Every step that runs `plugins add`, `plugins sync`, `plugins status`, `plugins trust`, `plugins untrust` or a `lint` that loads a plugin runs it as `"$DENY" "$SLOPVAC" ...`, so the result does not depend on the candidate's own offline guard. With `SLOPVAC_OFFLINE=1` these commands read the cached revocation list instead of fetching it (`crates/slopvac-plugins/src/sync/mod.rs:908-912`), and with no cache they print the notice `revocation-list-missing` and go on.
- P5: Structured output: `plugins list`, `add`, `sync`, `search`, `outdated`, `update` and `publish` take `--format json`. The other subcommands print text only, so the steps read their exit code, the stable code in `error[<code>]`, and the files they write: the config and `.slopvac/plugins.lock` with `tomllib`, and the trust store `$XDG_STATE_HOME/slopvac/trust.json` with `json`. No step asserts on the wording of a message or a help text.
- P6: Step state: shared. All steps of this journey run in one session, in the order of the step list, after the setup blocks of the preconditions. A step reads what the setup blocks and earlier steps created, so a step run alone in a new session can fail or give a wrong result. To re-check one step, run the journey again from S1.

## Steps

### S1 — Start with the built-in core only {#S1}

- **Do:** list the plugins of a new project in JSON.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
sv_run "" o.json "$SLOPVAC" plugins list --format json
"$VENV/bin/python" - "$("$SLOPVAC" --version)" <<'EOF'
import json, sys
d = json.load(open("o.json"))
print(d["command"], d["result"]["core"]["version"] == sys.argv[1].split()[1], d["result"]["plugins"], d["result"]["not_locked"])
EOF
test -e .slopvac && echo "LOCK DIR CREATED" || echo "no .slopvac"
```

- **Expect:** `exit=0` and the line `list True [] []`: the core version equals the version of the binary, and the project lists no plugin. The last line is `no .slopvac`.
- **Expect (negative):** a list run writes no lock file and no `.slopvac` directory.
- **Trace:** `docs/contract/plugins.md` section 9 (the built-in core is never in the lockfile; `plugins list` shows it with the binary's version), `crates/slopvac-plugins/src/cli.rs:2018-2061`.

### S2 — Create, validate and test a data plugin {#S2}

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

### S3 — Refuse invalid authoring inputs {#S3}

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

### S4 — Report a failing case and an unreadable rule file {#S4}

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
- **Trace:** `docs/contract/plugins.md` section 8 (a pin binds a key to the pair of host and namespace; the same key twice changes nothing; a pair with another key gives `namespace-bound`) and section 12 (K10, K14), `crates/slopvac-plugins/src/cli.rs:3287`.

### S14 — Refuse invalid pins {#S14}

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

### S15 — Refuse invalid rotations {#S15}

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

### S16 — Build the artifact {#S16}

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
sv_run "sync" sv.out OC plugins sync; grep -o '^error\[[a-z0-9-]*\]' sv.out | head -1
sv_run "search" sv.out OC plugins search terms; grep -o '^notice\[[a-z0-9-]*\]' sv.out | head -1
sv_run "outdated" sv.out OC plugins outdated; wc -c < sv.out | tr -d ' '
sv_run "update" sv.out OC plugins update; grep -c '^error\[' sv.out
test -e .slopvac && echo "STATE WRITTEN" || echo "no .slopvac"
```

- **Expect:** `sync exit=2` with `error[revocation-list-unavailable]`, because the revocation list cannot be fetched and no cache exists. `search exit=2` with `notice[index-revocations-unavailable]`. `outdated exit=0` and 0 bytes, because the project pins no plugin. `update exit=2` and a count of at least 1 `error[` line. The last line is `no .slopvac`. An exit of 125 means the sandbox failed, and the step is `blocked` with triage `environment`.
- **Expect (negative):** no run exits 0 with a listing, installs a plugin, or leaves `.slopvac` in the project. No run reaches a registry.
- **Trace:** `docs/contract/plugins.md` section 4 (`plugins update`, the revocation refresh), `docs/contract/policies.md` (`revocation-list-unavailable`, `index-revocations-unavailable`), `docs/contract/plugin-index.md` section 9.

### S20 — Add a path data plugin with egress denied {#S20}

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
print(len(lock["plugins"]), e["id"], e["kind"], e["version"], e["source"], e["digest"].startswith("sha256:"))
print([r["name"] for r in json.load(open(sys.argv[1])).get("records", [])])
EOF
```

- **Expect:** the first line is `u.md exists`: the fixture of the later steps is a real document that this step wrote, not a product of a step that can be `blocked`. `add exit=0`, and the JSON of `add.out` parses: the line `add demo-data 0.1.0 ['in-place']` comes from its `command`, `result.id`, `result.version` and the `change` of each plugin. The config line is `[{'id': 'demo-data', 'source': 'plug/demo-data', 'version': '^0.1.0'}]`. The lock line is `1 demo-data data 0.1.0 plug/demo-data True`. The trust line is `[]`: `add` records no trust.
- **Expect (negative):** the add runs with egress denied, records no trust and starts no plugin process.
- **Trace:** `docs/contract/plugins.md` section 8 (`plugins add` writes one `[[plugins]]` entry and locks it), policies.md N8 (only `plugins trust` and `SLOPVAC_TRUST` record trust), `crates/slopvac-plugins/src/cli.rs:2393`. Retired S5 (G9).

### S21 — Refuse an untrusted data plugin {#S21}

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
- **Trace:** `docs/contract/plugins.md` section 8 (lines 195-202: "A data plugin loads only after the user trusts its content hash"; `plugins sync` prints `plugins-sync-untrusted`), `docs/contract/config.md` section 1.3.4, `crates/slopvac-plugins/src/cli.rs:2675`. Behaviour of 3.0 after #1608.

### S22 — Trust the data plugin and lint with it {#S22}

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

### S23 — Untrust, and trust through SLOPVAC_TRUST {#S23}

- **Do:** untrust the plugin, untrust it again, lint without trust, then lint with its hash in `SLOPVAC_TRUST` and with an invalid `SLOPVAC_TRUST`.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
TS="$XDG_STATE_HOME/slopvac/trust.json"
code() { grep -o '^error\[[a-z0-9-]*\]' "$1" | head -1; }
sv_run "untrust" o.txt "$DENY" "$SLOPVAC" plugins untrust demo-data
"$VENV/bin/python" -c 'import json,sys; print([r["name"] for r in json.load(open(sys.argv[1]))["records"]])' "$TS"
sv_run "again" o.txt "$DENY" "$SLOPVAC" plugins untrust demo-data; code o.txt
sv_run "lint" o.txt "$DENY" "$SLOPVAC" lint u.md; code o.txt
rc=0; env SLOPVAC_TRUST="$(cat demo.hash)" "$DENY" "$SLOPVAC" lint u.md --format json > e.json 2> e.err || rc=$?; echo "env exit=$rc"
"$VENV/bin/python" -c 'import json; d=json.load(open("e.json")); print(sorted({f["rule_id"] for f in d["documents"][0]["findings"] if f["plugin"] == "demo-data"}))'
sv_run "envbad" o.txt env SLOPVAC_TRUST=bogus "$DENY" "$SLOPVAC" lint u.md; code o.txt
"$VENV/bin/python" -c 'import json,sys; print([r["name"] for r in json.load(open(sys.argv[1]))["records"]])' "$TS"
```

- **Expect:** `untrust exit=0` and the record list `[]`. `again exit=2` with `error[plugins-untrust-not-trusted]`. `lint exit=2` with `error[plugin-untrusted]`. `env exit=0` and the plugin rule line `['demo-data:words.utilize']`: the hash in `SLOPVAC_TRUST` authorizes the plugin, and its rule runs. `envbad exit=2` with `error[trust-env-invalid]`. The last record list is `[]`: `SLOPVAC_TRUST` records nothing.
- **Expect (negative):** an invalid `SLOPVAC_TRUST` trusts nothing, and no run writes a trust record.
- **Trace:** `docs/contract/policies.md` (line 176: `SLOPVAC_TRUST` names the hashes to trust; `trust-env-invalid` refuses the whole variable), `crates/slopvac-plugins/src/cli.rs:3354-3364`. Behaviour of 3.0 after #1608.

### S24 — Refuse invalid adds and an unknown plugin {#S24}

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

### S25 — Sync a plugin that is in place {#S25}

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

### S26 — Refuse a changed plugin tree {#S26}

- **Do:** change a file of the locked plugin. Run `plugins sync`, `plugins status` and `lint`. Restore the file and sync again.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
test -s u.md && grep -q 'utilize' u.md && echo "u.md exists"
code() { grep -o '^error\[[a-z0-9-]*\]' o.txt | head -1; }
cp plug/demo-data/CHANGELOG.md changelog.keep; printf '\nchanged\n' >> plug/demo-data/CHANGELOG.md
lock=$(shasum -a 256 .slopvac/plugins.lock)
sv_run "sync" o.txt "$DENY" "$SLOPVAC" plugins sync; code
sv_run "status" o.txt "$DENY" "$SLOPVAC" plugins status
sv_run "lint" o.txt "$DENY" "$SLOPVAC" lint u.md; code
[ "$lock" = "$(shasum -a 256 .slopvac/plugins.lock)" ] && echo "lock unchanged"
cp changelog.keep plug/demo-data/CHANGELOG.md
sv_run "restored" o.txt "$DENY" "$SLOPVAC" plugins sync
```

- **Expect:** `u.md exists` first: S20 wrote the document. `sync exit=2` with `error[digest-mismatch]`. `status exit=2`. `lint exit=2` with `error[plugin-tampered]`: `lint` checks the installed files before it asks for trust (`docs/contract/policies.md` line 176). `lock unchanged`. `restored exit=0`.
- **Expect (negative):** no run lints with the changed tree or moves the lock to it.
- **Trace:** `docs/contract/plugins.md` section 7 (a path source is locked by digest), `crates/slopvac-plugins/src/sync/error.rs:380`. Retired S10 (G14).

### S27 — Add and trust a code plugin {#S27}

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
- **Trace:** `docs/contract/plugins.md` section 2 ("A git or directory plugin keeps the modes of its source, which its digest covers") and section 8, `docs/contract/threat-model.md` section 5.4. Retired S11 and S12 (G15, G16), JV-0007.

### S28 — Refuse hook routes that no plugin serves {#S28}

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

## Success criteria

- SC1: The refusals of S3, S14, S15, S16, S24 and S28 give the exit code and the code that each Expect names, and 0 files change in the trust store (S14, S15), the plugin directory (S3, S16), or the config and lock (S24).
- SC2: After S13 the user's trust file holds exactly 2 pins, `('example.com', 'acme')` and `('ghcr.io', 'acme')`.
- SC3: S21 to S23 show the trust gate of a data plugin: `lint` exits 2 with `plugin-untrusted` before trust and after untrust, and 0 with the plugin rule after `plugins trust` or with the hash in `SLOPVAC_TRUST`.
- SC4: S16 gives two layouts with the same digest from the same inputs, and both builds exit 0.
- SC5: No step runs `plugins publish`, and no step reaches the network. Every step that adds, syncs, trusts or lints with a plugin runs under `"$DENY"`, and S19 ends with exit 2 for `sync`, `search` and `update`.
- SC6: S26 refuses a changed plugin tree in 3 of 3 commands (`sync`, `status`, `lint`) and leaves the lock byte-identical.

## Known gaps

- G1: `plugins publish` is never run: the campaign pushes to no registry (S17). The refusals before the network, and the push itself, are open. Unconfirmed.
- G2: A successful `plugins rotate` needs a rotation statement that two minisign keys sign, and a cached revocation list. S15 covers refusals only. Unconfirmed.
- G3: `plugins add` without `--source` (an id from an index), `--namespace`, `--index` and `[[index.extra]]` indexes need a plugin that an index lists. The default index lists none that this journey can name. Unconfirmed.
- G4: The `oci://`, `https://` and `git+https://` sources, and `plugins update` and `plugins outdated` against a newer version, need a remote plugin. No step covers them. Unconfirmed.
- G5: The refusals of `search`, `outdated`, `update` and `add` in offline mode (`offline-network-needed`) are not run: their only protection from the network is the candidate's own offline guard. Unconfirmed.
- G6: The provenance floor (`lock-provenance-downgrade`), `--allow-provenance-downgrade`, the declaration diff of `plugins update`, and a code plugin that serves a hook (a tagger, scorer, extractor, fixer, reporter or recipe) are not covered. A code hook needs the Python runtime of a code plugin and a plugin that answers the protocol. S28 covers the route refusals that need no spawn. Unconfirmed.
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

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
- **Δ2** 2026-12-22 · +S21, +S22, +S23, +S28 · behavior-change
  A data plugin needs trust before its files load: `lint` exits 2 with `plugin-untrusted`, `plugins trust` and `untrust` take data plugins, and `plugins sync` notes each untrusted one. `[hooks]` lists the code hooks that `lint` may call, and a hook route that no listed plugin declares, or a `--format plugin:<plugin>:<hook>` selector that `[hooks]` does not list, exits 2 before any spawn.
  Evidence: PR #1608 (data-plugin trust, `[hooks]`), #1616 (reporter selector), #1621 (fixer hook), `docs/contract/plugins.md` section 8, `docs/contract/config.md` section 1.3.4 · by: coder agent (intent-gated)
