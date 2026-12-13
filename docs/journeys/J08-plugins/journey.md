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

A user adds data plugins and code plugins to a project, and a plugin author creates, tests and builds one. Done means the config, the lock, the plugin store and the trust store hold the documented state after each subcommand, and each refusal reports its documented code and exit 2 (exit 1 for a problem in a plugin file).

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test. The steps use `$VENV`, `$SLOPVAC` and `$JROOT` from that recipe.
- P2: `JLIB` holds the absolute path of `docs/journeys/lib/sv.sh` in the checkout under test. The steps source it. It defines `sv_run LABEL OUT CMD...`, which runs `CMD` with standard output and standard error in the file `OUT`, prints `LABEL exit=N` (`exit=N` for an empty label) and never stops the `set -e` session. A step filters `OUT` after it, so a pipe never hides the exit status of the CLI.
- P3: Steps S1 to S18 run in order and share one project directory, `$JROOT/work/j08/p`, which holds a `slopvac.toml` that has only `schema_version = 3`. This block creates it:

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
J="$JROOT/work/j08"; rm -rf "$J"; mkdir -p "$J/p"; cd "$J/p"; git init -q
printf 'schema_version = 3\n' > slopvac.toml
```

- P4: Only S18 reaches the network. It unsets `SLOPVAC_OFFLINE` for its own commands and only reads: it fetches the revocation list and reads the plugin index. No step runs `plugins publish` (S17).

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

### S5 — Add the data plugin from a path {#S5}

- **Do:** add the plugin with `--source`, then read the config and the lock.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
sv_run add o.txt "$SLOPVAC" plugins add demo-data --source plug/demo-data; cat o.txt
cat slopvac.toml; cat .slopvac/plugins.lock
"$VENV/bin/python" -c 'import tomllib; d=tomllib.load(open(".slopvac/plugins.lock","rb")); e=d["plugins"][0]; print(d["schema_version"], e["id"], e["kind"], e["version"], e["source"], e["digest"][:7], len(e["digest"]))'
test -e "$XDG_STATE_HOME/slopvac/trust.json" && echo "TRUST STORE WRITTEN" || echo "no trust store"
```

- **Expect:** `add exit=0`. The first line says that `demo-data` was added to `slopvac.toml` with the version requirement `^0.1.0` and locked at 0.1.0. `slopvac.toml` keeps `schema_version = 3` and gains one `[[plugins]]` table with `id = "demo-data"`, `source = "plug/demo-data"` and `version = "^0.1.0"`. The lock holds one entry, sorted by id, with `kind = "data"`, `version = "0.1.0"`, `slopvac_api = 1`, the same source and a digest. The Python line is `3 demo-data data 0.1.0 plug/demo-data sha256: 71`. The last line is `no trust store`.
- **Expect (negative):** `plugins add` records no trust.
- **Trace:** `docs/contract/plugins.md` section 7 (the lock entry fields, a path source relative to the project root) and section 8 (`plugins add` writes one `[[plugins]]` entry, locks `^X.Y.Z`, records no trust).

### S6 — Lint with the plugin {#S6}

- **Do:** lint a document that holds the word that the plugin's rule flags.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
printf 'We utilize the cache.\n' > a.md
sv_run lint o.txt "$SLOPVAC" lint a.md --format text; cat o.txt
grep -c 'demo-data:words.utilize' o.txt
```

- **Expect:** `lint exit=0`. One finding line names the rule `demo-data:words.utilize`, and the count is `1`. The rule id has the plugin id as its prefix.
- **Trace:** `docs/contract/plugins.md` section 2 (rule ids take the plugin id as their prefix: `<plugin>:<category>.<rule>`).

### S7 — List, status and sync {#S7}

- **Do:** list the plugins, show their status, sync in text and in JSON, and compare the lock before and after.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
before=$(shasum -a 256 .slopvac/plugins.lock)
sv_run list o.txt "$SLOPVAC" plugins list; cat o.txt
sv_run status o.txt "$SLOPVAC" plugins status; cat o.txt
sv_run sync o.txt "$SLOPVAC" plugins sync; cat o.txt
sv_run "" js.json "$SLOPVAC" plugins sync --json; head -1 js.json
"$VENV/bin/python" -c 'import json; d=json.load(open("js.json")); r=d["result"]["plugins"][0]; print(d["schema_version"], d["command"], r["id"], r["version"], r["change"], r["repaired"], "error" in d)'
[ "$before" = "$(shasum -a 256 .slopvac/plugins.lock)" ] && echo "lock unchanged"
```

- **Expect:** each of the four runs exits 0. `list` prints the core line and a line `demo-data 0.1.0 (data): installed`. `status` prints that line too. Both `sync` runs report `demo-data 0.1.0` as `in place`. The JSON run prints `{` first, and the Python line is `3 sync demo-data 0.1.0 in-place False False`. The last line is `lock unchanged`.
- **Expect (negative):** the JSON run has no `error` member, and `sync` leaves the lock as it was.
- **Trace:** `docs/contract/plugins.md` section 8 (`list`, `status`, `sync`) and section 8.1 (the JSON document: `schema_version` 3, `command`, `result.plugins` with `id`, `version`, `change` and `repaired`).

### S8 — Refuse invalid adds {#S8}

- **Do:** add the same id again, the id `core`, an invalid id, and a path outside the project. Compare the config and the lock before and after.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
before=$(cat slopvac.toml .slopvac/plugins.lock | shasum -a 256)
sv_run "again" o.txt "$SLOPVAC" plugins add demo-data --source plug/demo-data; head -1 o.txt
sv_run "core" o.txt "$SLOPVAC" plugins add core --source plug/demo-data; head -1 o.txt
sv_run "badid" o.txt "$SLOPVAC" plugins add Bad_Id --source plug/demo-data; head -1 o.txt
sv_run "outside" o.txt "$SLOPVAC" plugins add ghost --source ../outside; head -1 o.txt
[ "$before" = "$(cat slopvac.toml .slopvac/plugins.lock | shasum -a 256)" ] && echo "config and lock unchanged"
```

- **Expect:** `again exit=2` with `error[config-invalid-value]` and the text `already in the config`. `core exit=2` with `error[config-invalid-value]` and the text `reserved`. `badid exit=2` with `error[config-invalid-value]`. `outside exit=2` with `error[plugins-add-source-unsupported]`. The last line is `config and lock unchanged`.
- **Expect (negative):** no refused add changes `slopvac.toml` or `.slopvac/plugins.lock`.
- **Trace:** `docs/contract/plugins.md` section 8 (the refusals of `plugins add` leave the config and the lock as they were).

### S9 — Refuse trust for a data plugin {#S9}

- **Do:** trust and untrust the data plugin, and trust an id that is not in the lock.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
sv_run "trust" o.txt "$SLOPVAC" plugins trust demo-data; head -1 o.txt
sv_run "untrust" o.txt "$SLOPVAC" plugins untrust demo-data; head -1 o.txt
sv_run "unknown" o.txt "$SLOPVAC" plugins trust ghost; head -1 o.txt
test -e "$XDG_STATE_HOME/slopvac/trust.json" && echo "TRUST STORE WRITTEN" || echo "no trust store"
```

- **Expect:** `trust exit=2` and `untrust exit=2`, each with `error[plugin-not-code]`. `unknown exit=2` with an error that names `ghost` as not in the lock (`plugins-unknown-plugin`). The last line is `no trust store`.
- **Expect (negative):** a refused trust call writes no trust record.
- **Trace:** `docs/contract/plugins.md` section 8 (`plugins trust` and `plugins untrust` apply to code plugins only; a data plugin gives `plugin-not-code`).

### S10 — Detect a changed plugin tree {#S10}

- **Do:** append a line to a file of the locked plugin, then sync, read the status and lint. Then restore the file and sync again.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
cp plug/demo-data/CHANGELOG.md "$JROOT/work/j08/CHANGELOG.orig"
printf 'tampered\n' >> plug/demo-data/CHANGELOG.md
sv_run "sync" o.txt "$SLOPVAC" plugins sync; head -1 o.txt
sv_run "status" o.txt "$SLOPVAC" plugins status; grep -c 'changed since it was locked' o.txt
sv_run "lint" o.txt "$SLOPVAC" lint a.md --format text; head -1 o.txt
cp "$JROOT/work/j08/CHANGELOG.orig" plug/demo-data/CHANGELOG.md
sv_run "restored" o.txt "$SLOPVAC" plugins sync; grep -c 'in place' o.txt
```

- **Expect:** `sync exit=2` with `error[digest-mismatch]`, which names the locked digest and the content digest. `status exit=2` and the count is `1`. `lint exit=2` with `error[plugin-tampered]`. After the restore, `restored exit=0` and the count is `1`.
- **Expect (negative):** the lint run of the changed plugin reports no finding from it.
- **Trace:** `docs/contract/plugins.md` section 7 (a run recomputes the digest of each loaded plugin; a mismatch is an error with exit 2) and section 8 (`plugins status` reports the install state).

### S11 — Add a code plugin whose command is executable {#S11}

- **Do:** create a code plugin by hand, with a `run` script of mode 0755, and add it from its path. Read the config.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
mkdir -p plug/demo-code
printf 'schema_version = 3\nid = "demo-code"\nversion = "0.3.1"\nslopvac_api = 1\nkind = "code"\n\n[plugin]\ncommand = "run"\nnetwork = false\nhooks = []\nfeatures = { required = [], optional = [] }\n' > plug/demo-code/slopvac-plugin.toml
printf '#!/bin/sh\nexit 0\n' > plug/demo-code/run; chmod 755 plug/demo-code/run
sv_run "validate" o.txt "$SLOPVAC" plugins validate plug/demo-code; head -1 o.txt
sv_run "add" o.txt "$SLOPVAC" plugins add demo-code --source plug/demo-code; cat o.txt
if grep -q 'id = "demo-code"' slopvac.toml; then echo "config has demo-code"; else echo "config lacks demo-code"; fi
```

- **Expect:** `validate exit=0`. `add exit=0`, a line that adds `demo-code` with the version requirement `^0.3.1` and a notice that a code plugin loads only once trusted, with the command `slopvac plugins trust demo-code`. The last line is `config has demo-code`.
- **Trace:** `docs/contract/plugins.md` section 2 (a git or directory plugin keeps the modes of its source, which its digest covers) and section 8 (`plugins add` ends with a notice to run `plugins trust` for a code plugin).

### S12 — Trust and untrust a code plugin {#S12}

- **Do:** create a second code plugin whose script has mode 0644, add it, read its status, trust it, read the status, then untrust it twice.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
mkdir -p plug/demo-trust
sed 's/demo-code/demo-trust/' plug/demo-code/slopvac-plugin.toml > plug/demo-trust/slopvac-plugin.toml
printf '#!/bin/sh\nexit 0\n' > plug/demo-trust/run; chmod 644 plug/demo-trust/run
sv_run "add" o.txt "$SLOPVAC" plugins add demo-trust --source plug/demo-trust; head -1 o.txt
sv_run "status" o.txt "$SLOPVAC" plugins status; grep 'demo-trust' o.txt
sv_run "trust" o.txt "$SLOPVAC" plugins trust demo-trust; cat o.txt
sv_run "status2" o.txt "$SLOPVAC" plugins status; grep 'demo-trust' o.txt
"$VENV/bin/python" -c 'import json,os; d=json.load(open(os.environ["XDG_STATE_HOME"]+"/slopvac/trust.json")); print(len(d["records"]), d["pins"])'
sv_run "untrust" o.txt "$SLOPVAC" plugins untrust demo-trust; head -1 o.txt
sv_run "again" o.txt "$SLOPVAC" plugins untrust demo-trust; head -1 o.txt
```

- **Expect:** `add exit=0`. The first `status` line for `demo-trust` says `(code)`, `installed` and `not trusted`. `trust exit=0` and prints `sha256:` with a content hash, the source (`path plug/demo-trust; unsigned`) and the sentence that trust is not containment. The second status line says `trusted`. The Python line is `1 []`: one trust record and no pin. The first `untrust` exits 0 and the second exits 2 with `error[plugins-untrust-not-trusted]`.
- **Expect (negative):** `plugins add` and `plugins status` record no trust, and the user's trust file gains a record only from `plugins trust`.
- **Trace:** `docs/contract/plugins.md` section 8 (only `plugins trust` records trust; `plugins untrust` removes it), `docs/contract/threat-model.md` section 5.4 (trust per content hash).

### S12a — Read the help of the trust command {#S12a}

- **Do:** print the help of `plugins trust`, and search it for a claim that the command refuses.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
sv_run "help" o.txt "$SLOPVAC" plugins trust --help; head -2 o.txt
grep -c 'refuses' o.txt || true
```

- **Expect:** `help exit=0`. The first line describes recording trust for the content hash of a code plugin. The help does not say that the command refuses, so the count is `0`, because S12 shows that the command records trust.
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
h1=$(cd plug/demo-build/target/plugin && find . -type f | sort | xargs shasum -a 256 | shasum -a 256)
cat plug/demo-build/target/plugin/statement.json; echo
sv_run "rebuild" o.txt env SOURCE_DATE_EPOCH=1700000000 "$SLOPVAC" plugins build plug/demo-build --to "$T" --key-id "$K"; head -1 o.txt
h2=$(cd plug/demo-build/target/plugin && find . -type f | sort | xargs shasum -a 256 | shasum -a 256)
[ "$h1" = "$h2" ] && echo "layout identical"
sv_run "validate" o.txt "$SLOPVAC" plugins validate plug/demo-build; head -1 o.txt
```

- **Expect:** `noepoch exit=2` with `error[plugin-build-epoch-required]`, `core exit=2` and `tag exit=2` with `error[plugin-destination-invalid]`, `keyid exit=2` with `error[plugin-key-id-invalid]`, and the line `no layout yet`. `build exit=0` and the layout holds `oci-layout`, `index.json`, `statement.json` and blobs under `blobs/sha256/`. The statement is one line of JSON with `"namespace":"acme"`, `"keyId":"0123456789ABCDEF"`, `"id":"demo-data"`, `"version":"0.1.0"` and `"notBefore":"2023-11-14T22:13:20Z"`. `rebuild exit=0` and `layout identical`. `validate exit=0` after the build: the `target` directory of the layout is not a file of the plugin.
- **Expect (negative):** a refused build writes no layout, and the build signs nothing: the layout holds no signature file.
- **Trace:** `docs/contract/plugins.md` section 8 (`plugins build`: the refusal table, the statement fields, a byte-identical layout for the same inputs, and `validate` and `build` list files by one rule that passes over `target`).

### S16a — Build in the directory of a locked plugin {#S16a}

- **Do:** build the locked path plugin in place, then sync. Remove its `target` directory and sync again.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
sv_run "build" o.txt env SOURCE_DATE_EPOCH=1700000000 "$SLOPVAC" plugins build plug/demo-data --to oci://ghcr.io/acme/demo-data --key-id 0123456789abcdef; head -1 o.txt
sv_run "sync" o.txt "$SLOPVAC" plugins sync; head -1 o.txt
rm -rf plug/demo-data/target
sv_run "synced" o.txt "$SLOPVAC" plugins sync; head -1 o.txt
```

- **Expect:** `build exit=0`. `sync exit=0`: the output of a build counts for nothing, so the locked digest still holds. After the removal, `synced exit=0`.
- **Expect (negative):** the build changes no file outside `plug/demo-data/target`.
- **Trace:** `docs/contract/plugins.md` section 8 (`plugins build`: the listing passes over the top-level `target` directory, so the output of an earlier build counts for nothing).

### S17 — Publish the artifact {#S17}

- **Do:** this step does not run. `plugins publish` pushes to a registry, and the campaign never pushes.
- **Expect:** none. The step is `blocked` with triage `environment`: publish to a remote is outside the release-validation brief. The refusals of `plugins publish` (`signature-invalid`, `plugins-publish-destination-differs`, `offline-network-needed`) stay a Known gap (G1).
- **Trace:** `docs/contract/plugins.md` section 8 (`plugins publish`).

### S18 — Read the revocation list and the plugin index {#S18}

- **Do:** unset `SLOPVAC_OFFLINE` for each command of this step. Sync, search the default index, list outdated plugins and update, in text and in JSON. Compare the lock before and after.

```sh
. "$JLIB"
cd "$JROOT/work/j08/p"
before=$(shasum -a 256 .slopvac/plugins.lock)
sv_run "sync" o.txt env -u SLOPVAC_OFFLINE "$SLOPVAC" plugins sync; head -1 o.txt
test -f "$XDG_STATE_HOME/slopvac/revocations.json" && echo "revocation list cached" || echo "no revocation list"
sv_run "search" o.txt env -u SLOPVAC_OFFLINE "$SLOPVAC" plugins search terms; head -3 o.txt
sv_run "searchjson" js.json env -u SLOPVAC_OFFLINE "$SLOPVAC" plugins search terms --json
"$VENV/bin/python" -c 'import json; d=json.load(open("js.json")); print(d["command"], len(d["result"]["listings"]), sorted(n["code"] for n in d["notices"]))'
sv_run "outdated" o.txt env -u SLOPVAC_OFFLINE "$SLOPVAC" plugins outdated --json
"$VENV/bin/python" -c 'import json; d=json.load(open("o.txt")); print(d["command"], d["result"]["plugins"], d["result"]["failed"])'
sv_run "update" o.txt env -u SLOPVAC_OFFLINE "$SLOPVAC" plugins update; head -3 o.txt
[ "$before" = "$(shasum -a 256 .slopvac/plugins.lock)" ] && echo "lock unchanged"
```

- **Expect:** `sync exit=0` and `revocation list cached`. `search exit=0` with no `index-fetch-failed` notice, and `searchjson exit=0` with a Python line that starts with `search` and holds no notice code `index-fetch-failed`. The default index `slopvac` answers and lists the plugins that it holds. `outdated exit=0`, and the Python line is `outdated [] []`. `update exit=0` and names `demo-data` as unchanged at `0.1.0`. The last line is `lock unchanged`.
- **Expect (negative):** the step pushes nothing, and no command of it changes the config or the lock.
- **Trace:** `docs/contract/plugin-index.md` (the default index is the signed artifact `oci://ghcr.io/slopvac/plugin-index`, read by `plugins search`), `docs/contract/plugins.md` sections 8 and 8.1 (`outdated` and `update` over locked sources; the JSON documents), `docs/contract/threat-model.md` section 5.3 (an online `plugins sync` fetches the revocation list).

## Success criteria

- SC1: The refusals of S3, S8, S9, S14, S15 and S16 give the exit code and the code that each Expect names, and 0 files change in the project (S8, S14, S15) or the plugin directory (S3, S16).
- SC2: After S5 the lock holds exactly 1 entry, and after S12 the user's trust file holds exactly 1 record and 0 pins (until S13).
- SC3: S10 detects the changed tree with exit 2 in `sync`, `status` and `lint`, and the restore brings `sync` back to exit 0.
- SC4: S16 gives two layouts with the same digest from the same inputs.
- SC5: No step runs `plugins publish`, and S18 changes neither the config nor the lock.

## Known gaps

- G1: `plugins publish` is never run: the campaign pushes to no registry (S17). The refusals before the network, and the push itself, are open. Unconfirmed.
- G2: A successful `plugins rotate` needs a rotation statement that two minisign keys sign, and a cached revocation list. S15 covers refusals only. Unconfirmed.
- G3: `plugins add` without `--source` (an id from an index), `--namespace`, `--index` and `[[index.extra]]` indexes need a plugin that an index lists. The default index lists none that this journey can name. Unconfirmed.
- G4: The `oci://`, `https://` and `git+https://` sources, and `plugins update` and `plugins outdated` against a newer version, need a remote plugin. The step S18 covers a path source only. Unconfirmed.
- G5: The refusals of `search`, `outdated`, `update` and `add` in offline mode (`offline-network-needed`) are not run: their only protection from the network is the candidate's own offline guard. Unconfirmed.
- G6: The provenance floor (`lock-provenance-downgrade`), `--allow-provenance-downgrade`, the declaration diff of `plugins update`, the Python runtime of a code plugin and the load of a trusted code plugin by `lint` are not covered. Unconfirmed.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
