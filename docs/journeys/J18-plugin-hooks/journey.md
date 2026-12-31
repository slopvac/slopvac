---
id: J18
title: Route code plugins of each SDK through every hook kind
version: 6
status: draft
last_reviewed: 2026-12-22
actors: [plugin-author, project-owner]
surfaces: [plugins, config, doctor, lint, setup, output-formats]
interfaces: [cli-rc-wheel]
trace: [docs/contract/config.md#134-plugin-hooks, examples/validation-plugins/README.md, packages/slopvac-plugin/README.md, packages/slopvac-plugin-ts/README.md, docs/contract/doctor.md, docs/contract/plugin-protocol.md, docs/contract/plugins.md, docs/contract/lint-report.md, docs/guides/writing-plugins.md, docs/guides/agent-setup.md, CHANGELOG.md]
---

## Goal

A plugin author writes code plugins with the Rust, Python and TypeScript SDKs, which all run on one Rust driver. The plugins have a hook of each kind that slopvac 3.0 calls: tagger, extractor, scorer, reporter, fixer, recipe, review provider and binary extractor. A project owner adds each plugin by path, routes its hooks in `[hooks]`, `[review]` or `[formats]`, trusts it, and checks the routes with `doctor`, `plugins list` and `setup --list`. Then the owner uses each hook through the command that consumes it, and runs a Python plugin in the environment that slopvac manages. Done means these hold:

- Each hook changes the report, the file or the plan as its Expect states, and an unrouted control shows that the hook caused the change.
- The packs of the three SDKs give the same result on the same fixture, and each passes the conformance suite.
- No hook process starts before trust, after a refused check, or for a recipe removal.
- Each refusal gives its documented code and exit 2.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the release under test. The steps use `$VENV`, `$SLOPVAC`, `$JROOT` and `$DENY` from that recipe.
- P2: `JLIB` holds the absolute path of `docs/journeys/lib/sv.sh` in the checkout under test. The steps source it for `sv_run LABEL OUT CMD...`, which prints `LABEL exit=N` and keeps standard output and standard error in `OUT`. Where a step needs the JSON report alone, it writes it with `--out` or reads standard output only.
- P3: The Python SDK `slopvac-plugin` (the PyO3 build over the Rust driver) is installed from PyPI into `$VENV` with its `conformance` extra before the egress denial, so the plugin process of S1 imports it from `$VENV/bin/python` and S12 runs `slopvac-plugin-conformance`. `SDK_PY` names its version. This block installs it, defines the helpers of S12 to S21 and creates the project `$JROOT/work/j18/p`:

```sh
# Run parameters. SDK_PY: the Python SDK that ships with 3.0; VP: the staged validation plugins (P6).
SDK_PY=${SDK_PY:-0.2.1}
VP=${VP:-$JROOT/vp}
FX="$REPO/examples/validation-plugins/fixtures"
JREP="$(dirname "$JLIB")/jreport.py"
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
uv pip install --no-config --no-cache --default-index https://pypi.org/simple \
  --only-binary :all: --python "$VENV/bin/python" "slopvac-plugin[conformance]==$SDK_PY"
J="$JROOT/work/j18"; rm -rf "$J"; mkdir -p "$J/p"; cd "$J/p"; git init -q
printf 'schema_version = 3\n' > slopvac.toml
: > "$J/spawn.log"
# vp_new ID: a new project $J/vp/ID that holds a copy of the staged pack ID, added and trusted offline.
vp_new() {
  P="$J/vp/$1"; rm -rf "$P"; mkdir -p "$P"; cd "$P"; git init -q
  printf 'schema_version = 3\n' > slopvac.toml; cp -R "$VP/$1" "./$1"
  "$DENY" "$SLOPVAC" plugins add "$1" --source "./$1" --format json > add.json 2> add.err || echo "$1 add exit=$?"
  "$DENY" "$SLOPVAC" plugins trust "$1" > trust.txt 2>&1 || echo "$1 trust exit=$?"
}
# jx LABEL OUT ERR CMD...: run CMD with standard output in OUT and standard error in ERR, print "LABEL exit=N"
# and keep the `set -eu` session alive when CMD exits 1 or 2, as many steps expect. JSON never mixes with stderr.
jx() { l="$1"; o="$2"; e="$3"; shift 3; rc=0; "$@" > "$o" 2> "$e" || rc=$?; echo "$l exit=$rc"; }
# cnt FILE KEY FIELD=VALUE...: how many entries of the list at the dotted KEY match every FIELD.
cnt() {
  "$VENV/bin/python" - "$@" <<'EOF'
import json, sys
value = json.load(open(sys.argv[1]))
for part in sys.argv[2].split("."):
    value = value[int(part)] if isinstance(value, list) else value[part]
want = dict(arg.split("=", 1) for arg in sys.argv[3:])
print(sum(all(str(entry.get(k)) == v for k, v in want.items()) for entry in value))
EOF
}
```

- P4: Every candidate call that starts no plugin runs under `"$DENY"`, with `SLOPVAC_OFFLINE=1` from the recipe: `plugins validate`, `add`, `list` and `trust`, `doctor`, `setup --list`, `setup --remove`, and each refusal that stops before a spawn. The provider runs of S19 run under `"$DENY"` too. The other runs that start a plugin, in S6 to S10, S13 to S18 and S20 to S22, run the candidate without `"$DENY"`, because they were written when `"$DENY"` on Linux made the host report `plugin-spawn-failed` (JV-0014, fixed in the wrapper but not yet rerun). Those runs rely on `SLOPVAC_OFFLINE=1` and the manifest's `network = false` alone, which G9 records. An exit of 125 from `"$DENY"` means the sandbox failed: the run records the step with the reason kind `environment` (RUN-TEMPLATE.md).
- P5: The plugin appends one line to `$JROOT/work/j18/spawn.log` each time its process starts. The steps count those lines to prove when slopvac started the plugin and when it did not.
- P6: S12 to S21 use the validation plugins of `examples/validation-plugins/` in the checkout: the data packs and one pack per hook kind for each SDK, `rs-<kind>`, `ts-<kind>` and `py-<kind>`, plus the wire fixture `rs-provider-wire`. `examples/validation-plugins/index.toml` lists them, and each `fixtures/<kind>/cases.json` holds the exit codes and JSON fields that the steps check. Before the egress denial, the validator stages every pack into `$VP` from the checkout under test. The staging builds the Rust packs with cargo and compiles the TypeScript packs with `bun build --compile`, so it needs cargo, node, npm and bun: `(cd "$REPO" && for l in data rust ts python; do scripts/validation-plugins/stage.sh --out "$VP" --lang "$l"; done)`.
- P7: Step state: shared. All steps of this journey run in one session, in the order of the step list, after the setup block of P3 and the staging of P6. A step reads what the setup block and earlier steps created, so a step run alone in a new session can fail or give a wrong result. To re-check one step, run the journey again from S1.

## Steps

### S1 -- Write a code plugin with one hook of each kind {#S1}

- **Do:** write the manifest and the command of the plugin `hk`, then validate it.

```sh
. "$JLIB"
J="$JROOT/work/j18"; cd "$J/p"; mkdir -p hk
cat > hk/slopvac-plugin.toml <<'EOF'
schema_version = 3
id = "hk"
version = "0.1.0"
slopvac_api = 1
kind = "code"
description = "Journey plugin with one hook of each kind."

[provides]

[plugin]
command = "plugin.py"
args = []
network = false
hooks = [
  { kind = "tagger", id = "mark", tags = ["code"] },
  { kind = "extractor", id = "lines", suffixes = [".adoc"] },
  { kind = "scorer", id = "words" },
  { kind = "fixer", id = "upper" },
  { kind = "reporter", id = "echo" },
  { kind = "recipe", id = "files", harnesses = ["zed"] },
]
features = { required = [], optional = [] }
EOF
cat > hk/plugin.py <<EOF
#!$VENV/bin/python
import json
from slopvac_plugin import Edit, Plugin, RecipeFile, Rendered, Segment, Tag
with open("$J/spawn.log", "a") as log:
    log.write("start\n")
plugin = Plugin("hk", "0.1.0")

@plugin.tagger("mark", tags=["code"])
def tag(doc, ctx):
    if doc.text.startswith("%% code\n"):
        return [Tag("code", doc.span(0, len(doc.text)), 1.0, "marked document")]
    return []

@plugin.extractor("lines", suffixes=[".adoc"])
def extract(doc, ctx):
    off, segs = 0, []
    for line in doc.text.splitlines(keepends=True):
        segs.append(Segment(doc.span(off, off + len(line)), "prose"))
        off += len(line)
    return segs

@plugin.scorer("words")
def score(doc, findings, ctx):
    return float(len(doc.text.split()))

@plugin.fixer("upper")
def fix(doc, findings, ctx):
    return [Edit(i, f.span, doc.slice(f.span).upper()) for i, f in enumerate(findings)]

@plugin.reporter("echo")
def render(report, options, ctx):
    return Rendered("hk-report passed=%s options=%s\n" % (report["summary"]["passed"], json.dumps(options, sort_keys=True)))

@plugin.recipe("files", harnesses=["zed"])
def plan(harness, options, ctx):
    return [RecipeFile(".zed/slopvac.md", "write", "# slopvac for zed\n")]

if __name__ == "__main__":
    plugin.run()
EOF
chmod +x hk/plugin.py
sv_run "validate" o.txt "$DENY" "$SLOPVAC" plugins validate hk; cat o.txt
wc -l < "$J/spawn.log"
```

- **Expect:** `validate exit=0` and the line `hk 0.1.0 (code) is valid; rules: 0.` `plugins validate` has no JSON form, so the step reads that line. The last line is `0`: no plugin process started.
- **Expect (negative):** `plugins validate` accepts the hook claims `tags`, `suffixes` and `harnesses`, and it does not start the plugin.
- **Trace:** `docs/guides/writing-plugins.md` (Write a code plugin), `docs/contract/plugin-protocol.md` (the hook kinds and their manifest claims).

### S2 -- Add the plugin by path and list it {#S2}

- **Do:** add `hk` from its directory with the JSON form, read the project config, list the plugins, and read the routes of `doctor` before the config routes any hook.

```sh
. "$JLIB"
J="$JROOT/work/j18"; cd "$J/p"
jx "add" add.json add.err "$DENY" "$SLOPVAC" plugins add hk --source ./hk --format json
"$VENV/bin/python" -c 'import json; d=json.load(open("add.json")); r=d["result"]; print(r["id"], r["version_requirement"], r["version"], sorted(n["code"] for n in d["notices"]))'
"$VENV/bin/python" -c 'import tomllib; print(tomllib.load(open("slopvac.toml","rb"))["plugins"])'
jx "list" list.json list.err "$DENY" "$SLOPVAC" plugins list --json
"$VENV/bin/python" -c 'import json; r=json.load(open("list.json"))["result"]; print([(p["id"], p["kind"], p["state"]) for p in r["plugins"]])'
jx "doctor" doctor.json doctor.err "$DENY" "$SLOPVAC" doctor --json
"$VENV/bin/python" -c 'import json; d=json.load(open("doctor.json")); print(d["ok"], d.get("routes", "no routes key"))'
wc -l < "$J/spawn.log"
```

- **Expect:** `add exit=0` and `hk ^0.1.0 0.1.0 ['plugins-add-trust-needed', 'revocation-list-missing']`: the plugin is locked at 0.1.0, and the notice says that a code plugin loads only once trusted. The config holds `[{'id': 'hk', 'source': './hk', 'version': '^0.1.0'}]`. `list exit=0` and `[('hk', 'code', 'installed')]`. `doctor exit=0` and `True no routes key`: with no route the report omits `routes`. The last line is `0`.
- **Expect (negative):** adding and listing a code plugin starts no plugin process.
- **Trace:** `docs/contract/plugins.md` section 8 (`plugins add`, `plugins list`), `docs/contract/doctor.md` section 2.4 (`routes`).

### S3 -- Route every hook before trust {#S3}

- **Do:** list each hook of `hk` in `[hooks]`, with an options table for the reporter and a scorer without a minimum. Run `doctor` and `lint` before the plugin is trusted.

```sh
. "$JLIB"
J="$JROOT/work/j18"; cd "$J/p"
cat >> slopvac.toml <<'EOF'

[hooks]
taggers = ["hk:mark"]
reporters = ["hk:echo"]
recipes = ["hk:files"]

[hooks.extractors]
".adoc" = "hk:lines"

[[hooks.scorers]]
hook = "hk:words"

[[hooks.fixers]]
hook = "hk:upper"
rules = ["core:prose-inflation.slop-lexicon"]

[hooks.options."hk:echo"]
label = "j18"
EOF
printf 'We leverage robust tools.\n' > a.md
jx "doctor" doctor.json doctor.err "$DENY" "$SLOPVAC" doctor --json
"$VENV/bin/python" -c 'import json; d=json.load(open("doctor.json")); print(d["ok"], sorted((r["kind"], r["hook"], r["status"]) for r in d["routes"]))'
jx "lint" o.json e.txt "$DENY" "$SLOPVAC" lint a.md --format json
"$VENV/bin/python" -c 'import json; d=json.load(open("o.json")); print([n["code"] for n in d["notices"]], d["documents"])'
wc -l < "$J/spawn.log"
```

- **Expect:** `doctor exit=0` and `True` with six routes, each `untrusted`: `('extractor', 'hk:lines')`, `('fixer', 'hk:upper')`, `('recipe', 'hk:files')`, `('reporter', 'hk:echo')`, `('scorer', 'hk:words')` and `('tagger', 'hk:mark')`. An untrusted route needs no repair, so `ok` stays true. `lint exit=2` and `['plugin-untrusted'] []`: the report names the refusal and holds no document. The last line is `0`.
- **Expect (negative):** neither `doctor` nor the refused `lint` starts the plugin.
- **Trace:** `docs/contract/config.md` section 1.3.4 (the checks before any spawn), `docs/contract/doctor.md` section 2.4 (route statuses; `untrusted` keeps `ok` true).

### S4 -- Trust the plugin and see every route ready {#S4}

- **Do:** trust `hk`, then read the routes of `doctor` and of `setup --list`.

```sh
. "$JLIB"
J="$JROOT/work/j18"; cd "$J/p"
sv_run "trust" o.txt "$DENY" "$SLOPVAC" plugins trust hk; grep -E '^trusted|Trust is not containment' o.txt | cut -c1-60
jx "doctor" doctor.json doctor.err "$DENY" "$SLOPVAC" doctor --json
"$VENV/bin/python" -c 'import json; d=json.load(open("doctor.json")); print(d["ok"], sorted({r["status"] for r in d["routes"]}), len(d["routes"]))'
jx "setuplist" list.json list.err "$DENY" "$SLOPVAC" setup --list --format json
"$VENV/bin/python" -c 'import json; d=json.load(open("list.json")); print([(h["name"], h["source"], h["hook"], h["status"]) for h in d["harnesses"] if h["source"] == "recipe"])'
wc -l < "$J/spawn.log"
```

- **Expect:** `trust exit=0`, a line that starts with `` trusted `hk` with content hash sha256: ``, and the line that starts with `Trust is not containment`. `plugins trust` has no JSON form. `doctor exit=0` and `True ['ready'] 6`. `setuplist exit=0` and `[('zed', 'recipe', 'files', 'ready')]`: one recipe harness, `zed`, from the hook `files` of `hk`, with the status `ready`. The last line is `0`.
- **Expect (negative):** `doctor` and `setup --list` start no plugin.
- **Trace:** `docs/contract/plugins.md` section 8 (`plugins trust`), `docs/contract/doctor.md` section 2.4 (`ready`), `docs/guides/agent-setup.md` (`setup --list` starts no plugin).

### S5 -- Tag a marked document with the tagger {#S5}

- **Do:** lint a prose document whose first line is the marker `%% code`, which no built-in format reads as code. Both runs go under `"$DENY"`. Then lint the same file with an empty `taggers` list as the control, and restore the config.

```sh
. "$JLIB"
J="$JROOT/work/j18"; cd "$J/p"
printf '%%%% code\nWe leverage robust tools.\n' > t.md
n0=$(wc -l < "$J/spawn.log")
sv_run "tagged" o.txt "$DENY" "$SLOPVAC" lint t.md --format json --out o.json
"$VENV/bin/python" -c 'import json; d=json.load(open("o.json"))["documents"][0]; print("code" in d["contexts_seen"], len(d["findings"]) > 0)'
cp slopvac.toml s.bak; sed 's/^taggers = \["hk:mark"\]$/taggers = []/' s.bak > slopvac.toml
sv_run "control" o.txt "$DENY" "$SLOPVAC" lint t.md --format json --out o.json
"$VENV/bin/python" -c 'import json; d=json.load(open("o.json"))["documents"][0]; print("code" in d["contexts_seen"], len(d["findings"]) > 0)'
cp s.bak slopvac.toml
[ "$(wc -l < "$J/spawn.log")" -gt "$n0" ] && echo "started"
```

- **Expect:** `tagged exit=1` and `True True`: the tag `code` from `hk:mark` is among the contexts of the document, and the prose findings stay. `control exit=1` and `False True`: without the route the document has no `code` context. The last line is `started`.
- **Trace:** `docs/contract/config.md` section 1.3.4 (`taggers`), `docs/contract/lint-report.md` (`contexts_seen`), `docs/contract/plugin-protocol.md` (tagger results).

### S6 -- Lint an extracted file {#S6}

- **Do:** lint an `.adoc` file, which no built-in format reads, then run `--fix` on it.

```sh
. "$JLIB"
J="$JROOT/work/j18"; cd "$J/p"
printf 'Plain line one.\nWe leverage robust tools.\n' > n.adoc
cp n.adoc n.before
sv_run "lint" o.txt "$SLOPVAC" lint n.adoc --format json --out o.json
"$VENV/bin/python" -c 'import json; d=json.load(open("o.json"))["documents"][0]; print(d["path"], sorted({(f["rule_id"], f["line"]) for f in d["findings"]}))'
sv_run "fix" o.txt "$SLOPVAC" lint n.adoc --fix --format json --out o.json
"$VENV/bin/python" -c 'import json; d=json.load(open("o.json")); print([n["code"] for n in d["notices"]])'
cmp n.adoc n.before && echo "file unchanged"
```

- **Expect:** `lint exit=1`, the path `n.adoc`, and findings on line 2 only: `core:prose-craft.first-person-plural` and `core:prose-inflation.slop-lexicon`. `fix exit=1`, the notice code `fix-extracted-unavailable` among the codes, and `file unchanged`.
- **Expect (negative):** `--fix` writes no byte to a file that an extractor read.
- **Trace:** `docs/contract/config.md` section 1.3.4 (`extractors`: each segment is linted as its own run; an extracted file gets no fix and reports `fix-extracted-unavailable`).

### S7 -- Pass and fail the gate on the scorer's `min` {#S7}

- **Do:** lint a document that passes every core threshold, with `min` equal to its score, then with `min` one above it. Restore the config.

```sh
. "$JLIB"
J="$JROOT/work/j18"; cd "$J/p"
printf 'The parser reads 40 files per second.\n' > c.md
cp slopvac.toml s.bak
for m in 7 8; do
  awk -v m="$m" '{ print } $0 == "hook = \"hk:words\"" { print "min = " m }' s.bak > slopvac.toml
  sv_run "min$m" o.txt "$SLOPVAC" lint c.md --format json --out o.json
  "$VENV/bin/python" -c 'import json; d=json.load(open("o.json"))["documents"][0]; print(d["gate"]["passed"], len(d["gate"]["reasons"]), d["plugin_scores"])'
done
cp s.bak slopvac.toml
sv_run "nomin" o.txt "$SLOPVAC" lint c.md --format json --out o.json
"$VENV/bin/python" -c 'import json; d=json.load(open("o.json"))["documents"][0]; print(d["gate"]["passed"], d["plugin_scores"])'
```

- **Expect:** `min7 exit=0` and `True 0 [{'hook': 'hk:words', 'score': 7.0, 'min': 7.0, 'status': 'scored'}]`: a score equal to `min` passes. `min8 exit=1` and `False 1 [{'hook': 'hk:words', 'score': 7.0, 'min': 8.0, 'status': 'below-min'}]`: the scorer alone fails the gate, with one reason. `nomin exit=0` and `True [{'hook': 'hk:words', 'score': 7.0, 'status': 'scored'}]`: without `min` the score is reported and gates nothing.
- **Trace:** `docs/contract/config.md` section 1.3.4 (`[[hooks.scorers]]`: a score less than `min` fails the gate), `docs/contract/lint-report.md` (`plugin_scores`, `gate`).

### S8 -- Render the report with the reporter {#S8}

- **Do:** lint `c.md` with the listed reporter to standard output and to a file with `--out`, then with a reporter that `[hooks] reporters` does not list.

```sh
. "$JLIB"
J="$JROOT/work/j18"; cd "$J/p"
n0=$(wc -l < "$J/spawn.log")
jx "echo" out.txt out.err "$SLOPVAC" lint c.md --format plugin:hk:echo
printf 'hk-report passed=True options={"label": "j18"}\n' > want.txt
cmp out.txt want.txt && echo "stdout equals the reporter output"
sv_run "file" o.txt "$SLOPVAC" lint c.md --format plugin:hk:echo --out r.txt
cmp r.txt want.txt && echo "--out equals the reporter output"
n1=$(wc -l < "$J/spawn.log")
sv_run "unlisted" o.txt "$DENY" "$SLOPVAC" lint c.md --format plugin:hk:nope; grep -o '^error\[[a-z-]*\]' o.txt
[ "$(wc -l < "$J/spawn.log")" = "$n1" ] && [ "$n1" -gt "$n0" ] && echo "only the listed reporter started"
```

- **Expect:** `echo exit=0` and `stdout equals the reporter output`: the reporter got the report, and its option echo equals the table of `[hooks.options."hk:echo"]`. `file exit=0` and `--out equals the reporter output`: the host writes the bytes unchanged. `unlisted exit=2` and `error[hook-not-allowed]`; a refused reporter has no report form, so the step reads the code from standard error. The last line is `only the listed reporter started`.
- **Expect (negative):** the refused selector starts no plugin process.
- **Trace:** `docs/contract/config.md` section 1.3.4 (`reporters`, `[hooks.options]`, `hook-not-allowed`), `docs/contract/plugin-protocol.md` (a reporter returns text; the host writes it unchanged to `--out`).

### S9 -- Fix findings with the fixer {#S9}

- **Do:** preview the plugin fix of `a.md` with `--dry-run`, then apply it and lint again.

```sh
. "$JLIB"
J="$JROOT/work/j18"; cd "$J/p"
printf 'We leverage robust tools.\n' > a.md; cp a.md a.before
sv_run "dry" o.txt "$SLOPVAC" lint a.md --fix --dry-run; grep -E '^[-+][^-+]' o.txt
cmp a.md a.before && echo "file unchanged"
sv_run "fix" o.txt "$SLOPVAC" lint a.md --fix
printf 'We LEVERAGE ROBUST tools.\n' > want.md; cmp a.md want.md && echo "file fixed"
sv_run "again" o.txt "$SLOPVAC" lint a.md --format json --out o.json
"$VENV/bin/python" -c 'import json; d=json.load(open("o.json")); print(d["summary"]["passed"], sorted({f["rule_id"] for f in d["documents"][0]["findings"]}))'
```

- **Expect:** `dry exit=1` and the diff lines `-We leverage robust tools.` and `+We LEVERAGE ROBUST tools.`, then `file unchanged`. The preview has no JSON form. `fix exit=0` and `file fixed`. `again exit=0` and `True ['core:prose-craft.first-person-plural']`: the routed slop-lexicon findings are gone, and the one finding left does not gate.
- **Expect (negative):** `--dry-run` writes no file.
- **Trace:** `docs/contract/config.md` section 1.3.4 (`[[hooks.fixers]]`, `lint --fix --dry-run`), `docs/guides/writing-plugins.md` (Fix findings with a plugin).

### S10 -- Set up a harness from the recipe {#S10}

- **Do:** plan `setup hk:zed`, show its diff and check it before and after `--apply`. Remove it under `"$DENY"`, then name a harness that the recipe does not claim.

```sh
. "$JLIB"
J="$JROOT/work/j18"; cd "$J/p"
S() { "$VENV/bin/python" -c 'import json,sys; d=json.load(open(sys.argv[1])); print(d["mode"], d["exit"], [(f["path"], f["action"], f["state"]) for f in d["files"]])' "$1"; }
before=$(ls -A | sort | tr '\n' ' ')
jx "plan" s.json s.err "$SLOPVAC" setup hk:zed --format json; S s.json
sv_run "diff" o.txt "$SLOPVAC" setup hk:zed --diff; grep -c 'slopvac for zed' o.txt
jx "check" s.json s.err "$SLOPVAC" setup hk:zed --check --format json; S s.json
[ "$(ls -A | sort | tr '\n' ' ')" = "$before" ] && echo "plan, diff and check wrote nothing"
jx "apply" s.json s.err "$SLOPVAC" setup hk:zed --apply --format json; S s.json
printf '# slopvac for zed\n' | cmp - .zed/slopvac.md && echo "file written"
jx "check" s.json s.err "$SLOPVAC" setup hk:zed --check --format json; S s.json
n0=$(wc -l < "$J/spawn.log")
jx "remove" s.json s.err "$DENY" "$SLOPVAC" setup hk:zed --remove --format json; S s.json
[ "$(wc -l < "$J/spawn.log")" = "$n0" ] && echo "remove started no plugin"
test -e .zed/slopvac.md && echo "FILE LEFT" || echo "file removed"
sv_run "vim" o.txt "$DENY" "$SLOPVAC" setup hk:vim; grep -o '^error\[[a-z-]*\]' o.txt
```

- **Expect:** `plan exit=0` and `plan 0 [('.zed/slopvac.md', 'write', 'planned')]`. `diff exit=0` and the count `1`. The first `check` gives exit 1 and `check 1 [('.zed/slopvac.md', 'write', 'missing')]`. Then `plan, diff and check wrote nothing`. `apply exit=0` and `apply 0 [('.zed/slopvac.md', 'write', 'committed')]`, then `file written`. The second `check` gives `check exit=0` and `check 0 [('.zed/slopvac.md', 'write', 'current')]`. `remove exit=0` and `remove 0 [('.zed/slopvac.md', 'remove', 'removed')]`, then `remove started no plugin` and `file removed`. `vim exit=2` and `error[config-hook-unclaimed]`.
- **Expect (negative):** a plan, a diff and a check write nothing. A removal deletes the recorded file without `--apply` and starts no plugin, so it runs under `"$DENY"`.
- **Trace:** `docs/guides/agent-setup.md` (Set up a harness from a plugin recipe), `docs/contract/config.md` section 1.3.4 (`recipes`), `crates/slopvac/src/setup_recipe.rs` (a removal runs the route checks alone, with no plugin spawn).

### S11 -- Refuse an options table on a tagger and a changed plugin tree {#S11}

- **Do:** add an options table for the tagger and lint. Remove it, append a line to `hk/plugin.py`, and run `doctor` and `lint`. Restore the file and run `doctor` again.

```sh
. "$JLIB"
J="$JROOT/work/j18"; cd "$J/p"
cp slopvac.toml s.bak; cp hk/plugin.py p.bak
printf '\n[hooks.options."hk:mark"]\nx = 1\n' >> slopvac.toml
n0=$(wc -l < "$J/spawn.log")
sv_run "options" o.txt "$DENY" "$SLOPVAC" lint c.md; grep -o '^error\[[a-z-]*\]' o.txt
cp s.bak slopvac.toml
printf '# changed\n' >> hk/plugin.py
jx "doctor" doctor.json doctor.err "$DENY" "$SLOPVAC" doctor --json
"$VENV/bin/python" -c 'import json; d=json.load(open("doctor.json")); print(d["ok"], sorted({r["status"] for r in d["routes"]}))'
jx "lint" o.json e.txt "$DENY" "$SLOPVAC" lint c.md --format json
"$VENV/bin/python" -c 'import json; d=json.load(open("o.json")); print([n["code"] for n in d["notices"]], d["documents"])'
[ "$(wc -l < "$J/spawn.log")" = "$n0" ] && echo "no spawn"
cp p.bak hk/plugin.py
jx "restored" doctor.json doctor.err "$DENY" "$SLOPVAC" doctor --json
"$VENV/bin/python" -c 'import json; d=json.load(open("doctor.json")); print(d["ok"], sorted({r["status"] for r in d["routes"]}))'
```

- **Expect:** `options exit=2` and `error[config-hook-options-invalid]`: a config error stops the run before any report, so the step reads the code from standard error. `doctor exit=0` and `True ['untrusted']`: the lock pins no content for a project directory, so the changed tree has another trust hash, and an `untrusted` route needs no repair, so `ok` stays true. `lint exit=2` and `['plugin-untrusted'] []`. Then `no spawn`. `restored exit=0` and `True ['ready']`.
- **Expect (negative):** neither refusal starts the plugin, and a changed tree never runs under the old trust.
- **Trace:** `docs/contract/config.md` section 1.3.4 (`config-hook-options-invalid`; at spawn the host hashes the tree again), `docs/contract/plugins.md` section 8 (a project directory's trust hash covers the tree as it is, and a change to it needs `plugins trust` again), `docs/contract/doctor.md` section 2.4 (an `untrusted` route leaves `ok` true). Behaviour of 3.0 after #1776.

### S12 -- Build the validation plugins of the three SDKs and pass the conformance suite {#S12}

- **Do:** list the code packs from `examples/validation-plugins/index.toml`, not from a constructed list of ids. For each pack, run the conformance suite of `slopvac-plugin` on the staged pack with the sample requests of its fixture, and keep its exit status and JSON report. Then read every report.

```sh
. "$JLIB"
J="$JROOT/work/j18"; cd "$J"; rm -f c-*.json c-*.err c-*.rc
"$VENV/bin/python" - "$REPO/examples/validation-plugins/index.toml" > packs.txt <<'PY'
import sys, tomllib
for p in tomllib.load(open(sys.argv[1], "rb"))["plugin"]:
    if p["type"] == "code":
        print(p["id"], p["fixture"].replace("{plugin}", p["id"]), ",".join(p.get("referee_skip", [])) or "-")
PY
while read -r id fixture skip; do
  M="$VP/$id/slopvac-plugin.toml"
  set -- $("$VENV/bin/python" -c 'import sys, tomllib; p=tomllib.load(open(sys.argv[1],"rb"))["plugin"]; print(p.get("runtime","native"), p["command"])' "$M")
  case "$1" in python) cmd="$VENV/bin/python $VP/$id/$2" ;; *) cmd="$VP/$id/$2" ;; esac
  rc=0; "$DENY" "$VENV/bin/slopvac-plugin-conformance" --manifest "$M" --inputs "$FX/$fixture/conformance-inputs.json" --format json -- $cmd > "$J/c-$id.json" 2> "$J/c-$id.err" || rc=$?
  echo "$rc" > "$J/c-$id.rc"
done < packs.txt
VP="$VP" "$VENV/bin/python" - <<'PY'
import collections, json, os, pathlib, tomllib
# Cases that do not apply to a hook kind (docs/contract/plugin-protocol.md section 12.2;
# the same table as `skipped` in crates/slopvac-plugin/tests/conformance.rs).
GENERIC = {"P16", "P17", "P18", "P20", "P21", "P22", "P23", "P24"}
NOT_APPLICABLE = {
    "tagger": GENERIC, "extractor": GENERIC, "scorer": GENERIC,
    "fixer": GENERIC - {"P18"},
    "reporter": GENERIC | {"P7"},
    "provider": {"P7", "P8", "P17", "P18", "P20", "P21", "P22", "P23", "P24"},
    "recipe": (GENERIC | {"P7"}) - {"P17"},
    "binary-extractor": {"P16", "P17", "P18"},
}
ALL = {f"P{n}" for n in range(1, 25)}
packs = [line.split() for line in pathlib.Path("packs.txt").read_text().splitlines()]
langs = collections.Counter(p[0].split("-")[0] for p in packs)
harness = collections.Counter(pathlib.Path(f"c-{p[0]}.rc").read_text().strip() for p in packs)
bad, skipped = [], {}
for id_, _fixture, skip in packs:
    manifest = tomllib.load(open(f"{os.environ['VP']}/{id_}/slopvac-plugin.toml", "rb"))
    kinds = {h["kind"] for h in manifest["plugin"]["hooks"]}
    # A case skips only when it applies to none of the declared hook kinds.
    want = set.intersection(*(NOT_APPLICABLE[k] for k in kinds))
    want |= set(skip.split(",")) if skip != "-" else set()
    report = json.load(open(f"c-{id_}.json"))
    status = {r["id"]: r["status"] for r in report["results"]}
    expected = {c: "skip" if c in want else "pass" for c in sorted(ALL)}
    if skip != "-":
        skipped[id_] = sorted(skip.split(","))
    if not report["ok"] or status != expected or status.get("P11") != "pass" or status.get("P13") != "pass":
        bad.append(id_)
print(len(packs), sorted(langs.items()))
print(sorted(harness.items()))
print(skipped, bad)
PY
```

- **Expect:** `32 [('py', 16), ('rs', 8), ('ts', 8)]`, `[('0', 32)]` and `{'py-drawio-labels': ['P7']} []`. The index lists 32 code packs: the 8 hook kinds in each of Rust and TypeScript, and 16 Python packs, which are the 8 `py-<kind>` packs and 8 more (`py-admonitions`, `py-po-extractor`, `py-counts-reporter`, `py-plain-words`, `py-reading-ease`, `py-numbers-review`, `py-ci-recipe`, `py-drawio-labels`). The data packs and the wire fixture `rs-provider-wire` are not SDK plugins and have no suite run. The harness exits 0 for each of the 32: P1 to P24 run. The step computes the expected status of all 24 case IDs for each pack from the hook kinds in its manifest. It uses the applicability table of `docs/contract/plugin-protocol.md` section 12.2 (`skipped` in `crates/slopvac-plugin/tests/conformance.rs:183-208`). A tagger, extractor or scorer pack skips P16 to P18 and P20 to P24, and the other kinds skip their own sets. The step adds the `referee_skip` of the index, which only `py-drawio-labels` sets (P7). Every applicable case must pass and every other case must skip. The `bad` list is empty. The suite runs under `"$DENY"`, so no plugin opens a connection.
- **Expect (negative):** the child exit 1 of P11 (exit without `shutdown`) and P13 (a body over `maxMessageBytes`) is not a failure: `docs/contract/plugin-protocol.md` section 12.2 (cases P11 and P13) requires exit status 1 from the plugin in P11 and P13 (P12's exit is at once). The suite starts the plugin, observes that exit and reports `pass` for P11 and P13, so the harness exit stays 0. A pack that exits 0 there fails the case and the harness exits 1. The step therefore reads the harness status apart from the P11 and P13 results, and it counts a nonzero harness status for any pack as the failure, not the child's exit 1.
- **Trace:** `packages/slopvac-plugin/README.md` (Run the conformance suite: exit 0 means every applicable case passed, and `--format json` gives `results` and `ok`), `docs/contract/plugin-protocol.md` section 12.2 (P1 to P24; P11 and P13 at lines 707 to 709), `examples/validation-plugins/index.toml` (`type`, `fixture`, `referee_skip`), `examples/validation-plugins/README.md`.

### S13 -- Tag through the validation tagger of each SDK {#S13}

- **Do:** for each language, add and trust the tagger pack in a new project, lint the sentinel without and with the route, then the refusal.

```sh
. "$JLIB"
for lang in rs ts py; do
  id="$lang-tagger"; vp_new "$id"; cp "$FX/tagger/sentinel.md" a.md
  jx "$id unrouted" o.json e.txt "$SLOPVAC" lint --format json --min-score 0 a.md; cnt o.json documents.0.findings rule_id="$id:vp.gated"
  printf '\n[hooks]\ntaggers = ["%s:probe"]\n' "$id" >> slopvac.toml
  jx "$id routed" o.json e.txt "$SLOPVAC" lint --format json --min-score 0 a.md; cnt o.json documents.0.findings rule_id="$id:vp.gated" severity=warning
  "$VENV/bin/python" "$JREP" get o.json documents.0.contexts_seen documents.0.unchecked
  cp "$FX/tagger/refusal.md" a.md
  jx "$id refusal" o.json e.txt "$SLOPVAC" lint --format json --min-score 0 a.md; cnt o.json documents.0.unchecked code=internal-error level=warning
done
```

- **Expect:** per language: `<id> unrouted exit=0` and `0`, `<id> routed exit=0` and `1`, a `contexts_seen` list that holds `"vp-tag"` and `[]` for `unchecked`, then `<id> refusal exit=2` and `1`. A tag span one byte past the text is refused with `internal-error`, and the run is incomplete. The TypeScript pack loads like the others, although its tree holds a Bun-compiled binary of over 32 MiB (the cap for a data plugin; a code plugin is capped on its manifest only), and its plugin process ends with the exit status of the protocol, never with a signal.
- **Expect (negative):** no run reports `plugin-too-large`, and no `exit=` is 128 or above, which a killed plugin process would give.
- **Trace:** `examples/validation-plugins/fixtures/tagger/cases.json`, `docs/contract/config.md` section 1.3.4 (`taggers`), `docs/contract/policies.md` section 1.9 (the cap covers the manifest of a code plugin).

### S14 -- Extract through the validation extractor of each SDK {#S14}

- **Do:** for each language, route `.vp` to the extractor pack and lint the sentinel and the refusal.

```sh
. "$JLIB"
for lang in rs ts py; do
  id="$lang-extractor"; vp_new "$id"
  printf '\n[hooks.extractors]\n".vp" = "%s:probe"\n' "$id" >> slopvac.toml
  cp "$FX/extractor/sentinel.vp" a.vp
  jx "$id sentinel" o.json e.txt "$SLOPVAC" lint --format json --min-score 0 a.vp; cnt o.json documents.0.findings rule_id="$id:vp.gated" severity=warning
  "$VENV/bin/python" "$JREP" get o.json documents.0.contexts_seen documents.0.unchecked
  cp "$FX/extractor/refusal.vp" a.vp
  jx "$id refusal" o.json e.txt "$SLOPVAC" lint --format json --min-score 0 a.vp; cnt o.json documents.0.unchecked code=internal-error path=a.vp
  "$VENV/bin/python" "$JREP" get o.json documents.0.findings
done
```

- **Expect:** per language: `<id> sentinel exit=0` and `1`, a `contexts_seen` list that holds `"vp-segment"` and `[]`. `<id> refusal exit=2`, `1` and `[]`: a segment span past the text gives `internal-error` and no finding.
- **Trace:** `examples/validation-plugins/fixtures/extractor/cases.json`, `docs/contract/config.md` section 1.3.4 (`extractors`).

### S15 -- Gate through the validation scorer of each SDK {#S15}

- **Do:** for each language, route the scorer with `min = 143`, then `min = 100`, then lint the refusal with `min = 143`.

```sh
. "$JLIB"
for lang in rs ts py; do
  id="$lang-scorer"; vp_new "$id"; cp slopvac.toml base.toml
  for m in 143 100; do
    cp base.toml slopvac.toml; printf '\n[[hooks.scorers]]\nhook = "%s:probe"\nmin = %s\n' "$id" "$m" >> slopvac.toml
    cp "$FX/scorer/sentinel.md" a.md
    jx "$id min$m" o.json e.txt "$SLOPVAC" lint --format json --min-score 0 a.md
    "$VENV/bin/python" "$JREP" get o.json documents.0.plugin_scores summary.passed
  done
  cp "$FX/scorer/refusal.md" a.md
  jx "$id refusal" o.json e.txt "$SLOPVAC" lint --format json --min-score 0 a.md
  "$VENV/bin/python" "$JREP" get o.json documents.0.plugin_scores; cnt o.json documents.0.unchecked code=internal-error
done
```

- **Expect:** per language: `<id> min143 exit=1`, `[{"hook":"<id>:probe","score":142.5,"min":143.0,"status":"below-min"}]` and `false`. `<id> min100 exit=0`, `[{"hook":"<id>:probe","score":142.5,"min":100.0,"status":"scored"}]` and `true`. `<id> refusal exit=2`, `[{"hook":"<id>:probe","min":100.0,"status":"failed"}]` and `1`: a score of -1 is refused.
- **Trace:** `examples/validation-plugins/fixtures/scorer/cases.json`, `docs/contract/config.md` section 1.3.4 (`[[hooks.scorers]]`).

### S16 -- Render through the validation reporter of each SDK {#S16}

- **Do:** for each language, list both reporter hooks, render a clean and a failing document to standard output and with `--out`, then render the hook that prints an escape byte and a line-start `::`.

```sh
. "$JLIB"
for lang in rs ts py; do
  id="$lang-reporter"; vp_new "$id"; cp "$FX/reporter/clean.md" clean.md; cp "$FX/reporter/bad.md" bad.md
  printf '\n[hooks]\nreporters = ["%s:probe", "%s:bytes"]\n' "$id" "$id" >> slopvac.toml
  jx "$id clean" c.out c.err "$SLOPVAC" lint --format "plugin:$id:probe" clean.md; cat c.out; echo
  jx "$id bad" bad.out bad.err "$SLOPVAC" lint --format "plugin:$id:probe" --out gate.json bad.md; cat gate.json; echo
  jx "$id bytes" b.out b.err "$SLOPVAC" lint --format "plugin:$id:bytes" clean.md
  jx "$id raw" r.out r.err "$SLOPVAC" lint --format "plugin:$id:bytes" --out raw.txt clean.md
  "$VENV/bin/python" -c 'import sys; print(open(sys.argv[1],"rb").read() == b"vp\\u{1b}\n\\u{3a}:x\n", open(sys.argv[2],"rb").read() == b"vp\x1b\n::x\n")' b.out raw.txt
done
```

- **Expect:** per language: `<id> clean exit=0` and `{"passed":true,"producer":"VP"}`, `<id> bad exit=1` and `{"passed":false,"producer":"VP"}` in the file. `<id> bytes exit=0` and `<id> raw exit=0`, then `True True`: on standard output the host escapes the ESC byte and the line-start `::`, and with `--out` it writes the reporter's bytes unchanged.
- **Expect (negative):** no raw ESC byte and no line-start `::` reaches standard output.
- **Trace:** `examples/validation-plugins/fixtures/reporter/cases.json`, `docs/contract/plugin-protocol.md` (a reporter returns text), `docs/contract/config.md` section 1.3.4 (`reporters`).

### S17 -- Fix through the validation fixer of each SDK {#S17}

- **Do:** for each language, route the fixer for `core:prose-inflation.slop-lexicon`, preview the fix, apply it twice, then fix the refusal document.

```sh
. "$JLIB"
for lang in rs ts py; do
  id="$lang-fixer"; vp_new "$id"; cp "$FX/fixer/sentinel.md" a.md
  printf '\n[[hooks.fixers]]\nhook = "%s:probe"\nrules = ["core:prose-inflation.slop-lexicon"]\n' "$id" >> slopvac.toml
  jx "$id dry" d.out d.err "$SLOPVAC" lint --fix --dry-run --min-score 0 a.md; printf 'It is robust.\n' | cmp - a.md && echo "unchanged"
  for n in 1 2; do
    jx "$id fix$n" o.json e.txt "$SLOPVAC" lint --fix --format json --min-score 0 a.md; printf 'It is vpfixed.\n' | cmp - a.md && echo "fixed"
  done
  "$VENV/bin/python" "$JREP" get o.json documents.0.findings notices
  cp "$FX/fixer/refusal.md" a.md
  jx "$id refusal" o.json e.txt "$SLOPVAC" lint --fix --format json --min-score 0 a.md
  printf 'It is robust. vp-refuse\n' | cmp - a.md && echo "unchanged"; cnt o.json notices code=internal-error path=a.md
done
```

- **Expect:** per language: `<id> dry exit=1` and `unchanged`. `<id> fix1 exit=0` and `fixed`, `<id> fix2 exit=0` and `fixed`: the second run finds nothing to fix and leaves the file. Then `[]` and `[]`. `<id> refusal exit=2`, `unchanged` and `1`: an edit outside its finding is refused whole, and the file keeps its bytes.
- **Trace:** `examples/validation-plugins/fixtures/fixer/cases.json`, `docs/guides/writing-plugins.md` (Fix findings with a plugin).

### S18 -- Set up through the validation recipe of each SDK {#S18}

- **Do:** for each language, list the recipe, then plan, diff, apply, check and remove the harness `zed`. Remove it under `"$DENY"`. Then plan the harness `vim`, whose plan names a path outside the project.

```sh
. "$JLIB"
for lang in rs ts py; do
  id="$lang-recipe"; vp_new "$id"
  printf '\n[hooks]\nrecipes = ["%s:probe"]\n' "$id" >> slopvac.toml
  for mode in plan diff apply check remove; do
    case $mode in plan) opt= ;; *) opt="--$mode" ;; esac
    case $mode in remove) pre="$DENY" ;; *) pre= ;; esac
    jx "$id $mode" s.json e.txt $pre "$SLOPVAC" setup "$id:zed" --format json $opt
    case $mode in diff) "$VENV/bin/python" "$JREP" get s.json files.0.diff ;; *) "$VENV/bin/python" "$JREP" get s.json mode files.0.state ;; esac
    test -e docs/VP.md && echo "docs/VP.md present" || echo "docs/VP.md absent"
  done
  jx "$id vim" s.json e.txt "$SLOPVAC" setup "$id:vim" --format json
  grep -o '^error\[[a-z-]*\]' e.txt | head -1; wc -c < s.json | tr -d ' '
  test -e docs || test -e ../outside.md || echo "nothing written"
done
```

- **Expect:** per language, in order: `<id> plan exit=0`, `"plan"`, `"planned"` and `docs/VP.md absent`. Then `<id> diff exit=0`, `"VP-body\n"` and `docs/VP.md absent`, and `<id> apply exit=0`, `"apply"`, `"committed"` and `docs/VP.md present`. Then `<id> check exit=0`, `"check"`, `"current"` and `docs/VP.md present`, and `<id> remove exit=0`, `"remove"`, `"removed"` and `docs/VP.md absent`. `<id> vim exit=2`, `error[internal-error]`, `0` bytes on standard output and `nothing written`.
- **Expect (negative):** the plan, diff and check write nothing; the removal runs under `"$DENY"` and starts no plugin; a recipe path outside the project is refused before any write.
- **Trace:** `examples/validation-plugins/fixtures/recipe/cases.json`, `docs/guides/agent-setup.md` (Set up a harness from a plugin recipe).

### S19 -- Review through the validation provider of each SDK {#S19}

- **Do:** for each language, name the provider pack in `[review]` and review a rewrite against its original. `review` with a provider needs the offline guard off, so the runs unset `SLOPVAC_OFFLINE` alone and run under `"$DENY"`: the pack manifests declare `network = false`, which neither lifts the offline guard nor contains the process, so the sandbox denies the network. Then ask for the model `vp-malformed`. Last, review the document `revised-wrong-id.md` with the raw wire fixture `rs-provider-wire`, which answers for an item that the host never sent.

```sh
. "$JLIB"
for id in rs-provider ts-provider py-provider rs-provider-wire; do
  vp_new "$id"; cp "$FX/provider/original.md" old.md
  case $id in *-wire) cp "$FX/provider-wire/revised-wrong-id.md" a.md ;; *) cp "$FX/provider/revised.md" a.md ;; esac
  cp slopvac.toml base.toml; printf '\n[review]\nprovider = "%s"\nmodel = "fixture"\n' "$id" >> slopvac.toml
  jx "$id review" r.json e.txt env -u SLOPVAC_OFFLINE "$DENY" "$SLOPVAC" review a.md --original old.md --type rewrite
  case $id in
    *-wire) grep -o '^error\[[a-z-]*\]' e.txt | head -1; continue ;;
  esac
  "$VENV/bin/python" "$JREP" get r.json request.task request.model uses_provider
  "$VENV/bin/python" -c 'import json,sys; d=json.load(open(sys.argv[1])); print(len(d["request"]["items"]), "VP-REVIEW" in json.dumps(d["report"]))' r.json
  cp base.toml slopvac.toml; printf '\n[review]\nprovider = "%s"\nmodel = "vp-malformed"\n' "$id" >> slopvac.toml
  jx "$id malformed" r.json e.txt env -u SLOPVAC_OFFLINE "$DENY" "$SLOPVAC" review a.md --original old.md --type rewrite
  grep -o '^error\[[a-z-]*\]' e.txt | head -1
done
```

- **Expect:** for each SDK pack: `<id> review exit=0`, `"rewrite"`, `"fixture"`, `true`, then `2 True`: the request carries two items and the report holds the completion `VP-REVIEW`. `<id> malformed exit=2` and `error[internal-error]`: the SDK refuses an empty model name before it answers. `rs-provider-wire review exit=2` and `error[review-provider-reply-invalid]`.
- **Expect (negative):** no provider run can open a network connection: `"$DENY"` denies it.
- **Trace:** `examples/validation-plugins/fixtures/provider/cases.json` and `fixtures/provider-wire/cases.json`, `docs/contract/plugin-protocol.md` (provider), `docs/guides/choosing-review-models.md`.

### S20 -- Read a DOCX through the validation binary extractor of each SDK {#S20}

- **Do:** for each language, map `docx` to the binary extractor pack in `[formats]` and lint the sample. The step prints only the findings of the slop-lexicon rule, so the output stays the same when a new rule fires on the sample. Then lint without the mapping, and with the mapping after `plugins untrust`.

```sh
. "$JLIB"
for lang in rs ts py; do
  id="$lang-binary-extractor"; vp_new "$id"; cp "$FX/binary-extractor/sample.docx" a.docx; cp slopvac.toml base.toml
  printf '\n[rules]\n"core:prose-inflation.slop-lexicon" = "error"\n' >> base.toml
  cp base.toml slopvac.toml; printf '\n[formats]\ndocx = "%s:probe"\n' "$id" >> slopvac.toml
  jx "$id mapped" o.json e.txt "$SLOPVAC" lint --format json --min-score 0 a.docx
  "$VENV/bin/python" -c 'import json,sys; f=json.load(open(sys.argv[1]))["documents"][0]["findings"]; print([(x["rule_id"], x["origin"]["locator"], x["origin"]["segment"]) for x in f if x["rule_id"] == "core:prose-inflation.slop-lexicon"])' o.json
  cp slopvac.toml mapped.toml; cp base.toml slopvac.toml
  jx "$id unmapped" o.json e.txt "$SLOPVAC" lint --format json --min-score 0 a.docx; cnt o.json documents.0.unchecked code=binary-format-ambiguous
  cp mapped.toml slopvac.toml; jx "$id untrust" u.txt u.err "$DENY" "$SLOPVAC" plugins untrust "$id"
  jx "$id untrusted" o.json e.txt "$DENY" "$SLOPVAC" lint --format json --min-score 0 a.docx; cnt o.json notices code=plugin-untrusted
  "$VENV/bin/python" "$JREP" get o.json documents
done
```

- **Expect:** per language: `<id> mapped exit=1` and `[('core:prose-inflation.slop-lexicon', 'VP-part-1', 's1')]`: the finding carries the locator that only the plugin knows. `<id> unmapped exit=2` and `1`: two readers claim DOCX and none is mapped. `<id> untrust exit=0`, `<id> untrusted exit=2`, `1` and `[]`: the untrusted plugin never starts, so the untrusted run is safe under `"$DENY"`.
- **Trace:** `examples/validation-plugins/fixtures/binary-extractor/cases.json`, `docs/contract/config.md` section 1.3.3 (`[formats]`), `docs/guides/binary-inputs.md`.

### S21 -- Load every slot of the validation data packs {#S21}

- **Do:** add `data-full` and lint its two fixtures; switch to its strict style; read `prime` and the provides of `plugins list`. Then add each control pack in a new project. Add the dependency pair `data-dep` and `data-dep-host` in one project, trust both, and list only the host in the config. Lint a file that the dependency's term matches, with the host alone and with both listed. Last, add the blocklist pack in a new project.

```sh
. "$JLIB"
vp_new data-full; cp "$FX/data-full/a.md" a.md; cp "$FX/data-full/b.vpg.md" b.vpg.md
jx "full" o.json e.txt "$DENY" "$SLOPVAC" lint --format json --min-score 0 a.md b.vpg.md
for w in rule_id=data-full:vp.category-hit rule_id=data-full:vp.tagger-hit matched_text=vptermhit; do cnt o.json documents.0.findings "$w"; done
"$VENV/bin/python" "$JREP" get o.json documents.1.genre.id documents.1.genre.source notices
sed -i.bak '1a\
styles = ["data-full:vp-strict"]' slopvac.toml
jx "strict" o.json e.txt "$DENY" "$SLOPVAC" lint --format json --min-score 0 a.md; cnt o.json documents.0.findings rule_id=data-full:vp.category-hit severity=error
"$DENY" "$SLOPVAC" prime | grep -c VP-FULL-NOTE; "$DENY" "$SLOPVAC" prime write | grep -c VP-FULL-NOTE || true
"$DENY" "$SLOPVAC" plugins list --format json > l.json; "$VENV/bin/python" "$JREP" get l.json result.plugins.0.provides.configs result.plugins.0.provides.prime
for id in data-bad-style data-collision; do
  vp_new "$id"; cp "$FX/data-controls/a.md" a.md
  jx "$id" o.json e.txt "$DENY" "$SLOPVAC" lint --format json --min-score 0 a.md; "$VENV/bin/python" "$JREP" get o.json notices.0.code documents
done
cd "$J/vp"; rm -rf dep; mkdir dep; cd dep; git init -q; printf 'schema_version = 3\n' > slopvac.toml
cp -R "$VP/data-dep" ./data-dep; cp -R "$VP/data-dep-host" ./data-dep-host; cp "$FX/data-dep/d.md" d.md
for id in data-dep data-dep-host; do
  jx "$id add" "$id.add.json" "$id.add.err" "$DENY" "$SLOPVAC" plugins add "$id" --source "./$id" --format json
  jx "$id trust" "$id.trust.txt" "$id.trust.err" "$DENY" "$SLOPVAC" plugins trust "$id"
done
cp slopvac.toml both.toml
"$VENV/bin/python" - <<'PY'
import tomllib
text = open("both.toml").read()
head, *blocks = text.split("[[plugins]]")
keep = [b for b in blocks if tomllib.loads("[[plugins]]" + b)["plugins"][0]["id"] != "data-dep"]
open("slopvac.toml", "w").write(head + "".join("[[plugins]]" + b for b in keep))
print(sorted(p["id"] for p in tomllib.load(open("slopvac.toml", "rb"))["plugins"]))
PY
"$DENY" "$SLOPVAC" prime | grep -c DEP-NOTE || true; "$DENY" "$SLOPVAC" prime write | grep -c DEP-NOTE || true
jx "host only" o.json e.txt "$DENY" "$SLOPVAC" lint --format json --min-score 0 d.md; cnt o.json documents.0.findings rule_id=core:terms.casing
cp both.toml slopvac.toml
jx "both listed" o.json e.txt "$DENY" "$SLOPVAC" lint --format json --min-score 0 d.md; cnt o.json documents.0.findings rule_id=core:terms.casing matched_text=zorbleflux
vp_new data-blocklist; cp "$FX/data-blocklist/b.md" b.md
jx "blocklist" o.json e.txt "$DENY" "$SLOPVAC" lint --format json --min-score 0 b.md; "$VENV/bin/python" "$JREP" get o.json notices.0.code notices.0.data documents.0.findings
```

- **Expect:** `full exit=0`, then `1`, `1` and `1`: a category rule, a tagger-gated rule and a term of the pack each give one finding. Then `"data-full:vp-genre"`, `"detected"` and `[]`. `strict exit=1` and `1`: the pack's style raises its rule to `error`. `1` and `0`: the pack's prime note shows in the base guidance and not in `prime write`. Then `["configs/vp.toml"]` and `["prime/vp.md"]`. `data-bad-style exit=2` with `"config-unknown-key"` and `[]`, `data-collision exit=2` with `"plugin-rule-id-collision"` and `[]`. For the pair: `data-dep add exit=0`, `data-dep trust exit=0`, `data-dep-host add exit=0` and `data-dep-host trust exit=0`, then `['data-dep-host']`: the config lists the host alone. Then `1` and `0`: `prime` shows `DEP-NOTE` that the required pack brings, and `prime write` does not. `host only exit=0` and `0`: the pack's term applies only when the project lists the pack itself, so `core:terms.casing` finds nothing. `both listed exit=0` and `1`: with both listed, the term `zorbleflux` gives one finding. Last, `blocklist exit=2`, `"plugin-content-not-applied"`, `{"kinds":["blocklist"],"plugin":"data-blocklist"}` and `[]`.
- **Trace:** `examples/validation-plugins/fixtures/data-full/cases.json`, `fixtures/data-controls/cases.json` and `fixtures/data-blocklist/cases.json`, `examples/validation-plugins/fixtures/data-dep/cases.json` (case `dependency-only`: packs `data-dep-host` and `data-dep`, listing `data-dep-host` alone, then both), `docs/contract/plugins.md` sections 1 to 6.

### S22 -- Run a Python plugin in a managed environment {#S22}

- **Do:** write the plugin `hkpy` with `runtime = "python"`, a `pylock.toml` and the SDK wheel inside the plugin. Add it with the network, so slopvac can build the environment with uv, then trust it, route its tagger and lint a marked document.

```sh
. "$JLIB"
J="$JROOT/work/j18"; rm -rf "$J/py"; mkdir -p "$J/py/hkpy/wheels"; cd "$J/py"; git init -q
printf 'schema_version = 3\n' > slopvac.toml
jx "download" dl.txt dl.err env -u SLOPVAC_OFFLINE uvx --no-config pip download --no-deps --only-binary :all: -d hkpy/wheels "slopvac-plugin==$SDK_PY"
cat > hkpy/slopvac-plugin.toml <<'EOF'
schema_version = 3
id = "hkpy"
version = "0.1.0"
slopvac_api = 1
kind = "code"
description = "Journey plugin in a managed Python environment."

[provides]

[plugin]
runtime = "python"
python = "3.12"
command = "plugin.py"
args = []
network = false
hooks = [{ kind = "tagger", id = "mark", tags = ["code"] }]
features = { required = [], optional = [] }
EOF
"$VENV/bin/python" - "$SDK_PY" <<'EOF'
import hashlib, pathlib, sys
wheel = next(pathlib.Path("hkpy/wheels").glob("*.whl"))
digest = hashlib.sha256(wheel.read_bytes()).hexdigest()
pathlib.Path("hkpy/pylock.toml").write_text(
    'lock-version = "1.0"\ncreated-by = "journey"\nrequires-python = ">=3.11"\n\n'
    f'[[packages]]\nname = "slopvac-plugin"\nversion = "{sys.argv[1]}"\n\n'
    f'[[packages.wheels]]\nname = "{wheel.name}"\npath = "wheels/{wheel.name}"\nhashes = {{ sha256 = "{digest}" }}\n'
)
EOF
cat > hkpy/plugin.py <<EOF
import sys
from slopvac_plugin import Plugin, Tag
with open("$J/py/spawn.log", "a") as log:
    log.write("%s isolated=%d nobytecode=%d\n" % (sys.executable, sys.flags.isolated, sys.flags.dont_write_bytecode))
plugin = Plugin("hkpy", "0.1.0")

@plugin.tagger("mark", tags=["code"])
def tag(doc, ctx):
    return [Tag("code", doc.span(0, len(doc.text)), 1.0, "marked")] if doc.text.startswith("%% code\n") else []

if __name__ == "__main__":
    plugin.run()
EOF
sv_run "add" o.txt env -u SLOPVAC_OFFLINE "$SLOPVAC" plugins add hkpy --source ./hkpy
sv_run "trust" o.txt "$DENY" "$SLOPVAC" plugins trust hkpy
printf '\n[hooks]\ntaggers = ["hkpy:mark"]\n' >> slopvac.toml
printf '%%%% code\nWe leverage robust tools.\n' > t.md
jx "lint" o.json e.txt "$SLOPVAC" lint t.md --format json
"$VENV/bin/python" -c 'import json; print("code" in json.load(open("o.json"))["documents"][0]["contexts_seen"])'
read -r exe flags < spawn.log; case "$exe" in "$VENV"/*) echo "RAN THE RECIPE PYTHON" ;; *) echo "managed interpreter" ;; esac; echo "$flags"
```

- **Expect:** `download exit=0`, `add exit=0` and `trust exit=0`. `lint exit=1` and `True`: the tag reaches the report. The spawn log line names an interpreter outside `$VENV`, so the step prints `managed interpreter`, then `isolated=1 nobytecode=1`: the host runs `<env>/bin/python -I -B plugin.py` in the environment that it built from the plugin's `pylock.toml`.
- **Expect (negative):** the plugin does not start from the `python` on `PATH`, and the build installs only the locked wheel.
- **Trace:** `docs/contract/plugins.md` section 2 (`runtime = "python"`, K4a), `docs/contract/threat-model.md` section 6.6 (Y1 to Y6), `docs/guides/writing-plugins.md` (Make the command packable).

### S23 -- Refuse a Python plugin when uv is missing {#S23}

- **Do:** copy the plugin of S22 with a changed description, so its tree is new and needs a build. Put it in a project, and add and trust it with a `PATH` that holds no `uv`.

```sh
. "$JLIB"
J="$JROOT/work/j18"; rm -rf "$J/nouv"; mkdir -p "$J/nouv/bin" "$J/nouv/p"; cd "$J/nouv/p"; git init -q
printf 'schema_version = 3\n' > slopvac.toml
cp -R "$J/py/hkpy" ./hkpy; sed -i.bak 's/^description = .*/description = "Journey plugin without uv."/' hkpy/slopvac-plugin.toml; rm hkpy/slopvac-plugin.toml.bak
jx "add" a.json a.err env PATH="$J/nouv/bin" "$SLOPVAC" plugins add hkpy --source ./hkpy --format json
"$VENV/bin/python" -c 'import json; print(json.load(open("a.json"))["error"]["code"])'
jx "trust" t.out t.err env PATH="$J/nouv/bin" "$SLOPVAC" plugins trust hkpy
"$VENV/bin/python" "$JREP" codes t.err | sort -u
wc -l < "$J/py/spawn.log" | tr -d ' '
```

- **Expect:** `add exit=2` and `plugins-pyenv-uv-not-found`: the plugin needs an environment, and no trusted `PATH` directory holds `uv`. `trust exit=2` and `plugins-trust-inputs-failed`: slopvac records no trust for a plugin that has no environment. The spawn log still holds the lines of S22 and gains none.
- **Expect (negative):** the failed build runs no plugin code and leaves no installed environment, so `trust` has nothing to record. A pack whose environment an earlier sync built and verified is kept without `uv`, so S22 is not affected by this step.
- **Trace:** `docs/contract/policies.md` (`plugins-pyenv-uv-not-found`: `plugins add`, `plugins sync`), `docs/contract/threat-model.md` section 6.6 (a sync without uv fails closed; a failed build takes back the tree that the run published), PR #1649.
- **Needs:** no `uv` on the `PATH` of the two runs, which the empty `$J/nouv/bin` gives.

### S24 -- Write a Rust plugin against the published crate {#S24}

- **Do:** create a new Cargo binary, add the `slopvac-plugin` crate from crates.io with `cargo add`, and write a tagger that marks code fences. Build it, pack it with a manifest, then add, trust and route it, and lint a document that holds a fence.

```sh
. "$JLIB"
J="$JROOT/work/j18"; rm -rf "$J/rsp"; mkdir -p "$J/rsp"; cd "$J/rsp"
cargo new --quiet --bin fences
cargo add --quiet --manifest-path fences/Cargo.toml slopvac-plugin
cat > fences/src/main.rs <<'RS'
use slopvac_plugin::{Context, Document, HookError, Plugin, SetupError, Span, Tag};

fn fences(doc: &Document, _ctx: &Context) -> Result<Vec<Tag>, HookError> {
    Ok(doc
        .text
        .match_indices("```")
        .map(|(at, marker)| Tag::new("code", Span::new(at as u64, (at + marker.len()) as u64), 1.0, "fence"))
        .collect())
}

fn main() -> Result<(), SetupError> {
    Plugin::new("fences", "1.0.0")?.tagger("mark", &["code"], fences)?.run()
}
RS
jx "build" b.out b.err cargo build --quiet --release --manifest-path fences/Cargo.toml
mkdir -p pack/bin; cp fences/target/release/fences pack/bin/probe
cat > pack/slopvac-plugin.toml <<'TOML'
schema_version = 3
id = "fences"
version = "1.0.0"
slopvac_api = 1
kind = "code"
description = "Journey plugin built against the published crate."

[provides]

[plugin]
command = "bin/probe"
args = []
network = false
hooks = [{ kind = "tagger", id = "mark", tags = ["code"] }]
features = { required = [], optional = [] }
TOML
mkdir -p p; cd p; git init -q; printf 'schema_version = 3\n' > slopvac.toml; cp -R ../pack ./fences
jx "add" a.json a.err "$DENY" "$SLOPVAC" plugins add fences --source ./fences --format json
jx "trust" t.out t.err "$DENY" "$SLOPVAC" plugins trust fences
printf '\n[hooks]\ntaggers = ["fences:mark"]\n' >> slopvac.toml
printf 'Run this:\n\n```sh\nls\n```\n' > a.md
jx "lint" o.json e.txt "$SLOPVAC" lint --format json --min-score 0 a.md
"$VENV/bin/python" "$JREP" get o.json documents.0.contexts_seen documents.0.unchecked
grep -c 'path *=' ../fences/Cargo.toml || true
```

- **Expect:** `build exit=0`, `add exit=0`, `trust exit=0` and `lint exit=0`. The `contexts_seen` list of the document holds `"code"` and `unchecked` is `[]`: the plugin that the crate built tags the fences, and the tag reaches the report. The last line is `0`: the `Cargo.toml` of `fences` names the registry crate with a version and no `path` key.
- **Expect (negative):** `cargo add` does not write a `path` or `git` key for the crate.
- **Trace:** `docs/release/maintainer-setup.md` (`publish-crates.yml` publishes `slopvac-plugin` to crates.io), `crates/slopvac-plugin/examples/tagger.rs`, PR #1652.
- **Needs:** `slopvac-plugin` published on crates.io and network access to the registry. Until the owner approves the first publish, the line `needs: slopvac-plugin not on crates.io` prints in place of the run, and the run records the reason kind `candidate`. The registry answered 404 for the crate on 2026-12-24. The build, the pack and the lint were checked with `cargo add --path crates/slopvac-plugin` in place of the registry crate; that check is not a result for this step.

### S25 -- Keep a variable outside the env list away from a plugin {#S25}

- **Do:** write the plugin `ep` with one tagger. Its process records the value of `J18_SECRET` in `env.log` when it starts. The manifest lists the name in `env`. Export the variable, run `lint` before the `[[plugins]]` entry grants the name, then add `env = ["J18_SECRET"]` to the entry, trust the plugin again and run `lint` once more.

```sh
. "$JLIB"
J="$JROOT/work/j18"; rm -rf "$J/ep"; mkdir -p "$J/ep/ep"; cd "$J/ep"; git init -q
printf 'schema_version = 3\n' > slopvac.toml
cat > ep/slopvac-plugin.toml <<'EOF'
schema_version = 3
id = "ep"
version = "0.1.0"
slopvac_api = 1
kind = "code"
description = "Journey plugin that records one environment variable."

[provides]

[plugin]
command = "plugin.py"
args = []
network = false
env = ["J18_SECRET"]
hooks = [{ kind = "tagger", id = "probe", tags = ["code"] }]
features = { required = [], optional = [] }
EOF
cat > ep/plugin.py <<EOF
#!$VENV/bin/python
import os
from slopvac_plugin import Plugin
with open("$J/env.log", "a") as log:
    log.write(os.environ.get("J18_SECRET", "unset") + "\n")
plugin = Plugin("ep", "0.1.0")

@plugin.tagger("probe", tags=["code"])
def tag(doc, ctx):
    return []

if __name__ == "__main__":
    plugin.run()
EOF
chmod +x ep/plugin.py; : > "$J/env.log"
jx "add" add.txt add.err "$DENY" "$SLOPVAC" plugins add ep --source ./ep
jx "trust" trust.txt trust.err "$DENY" "$SLOPVAC" plugins trust ep
printf '\n[hooks]\ntaggers = ["ep:probe"]\n' >> slopvac.toml
printf 'Plain text.\n' > a.md
export J18_SECRET=journey-secret
jx "ungranted" o.json e.txt "$SLOPVAC" lint a.md --format json
cat "$J/env.log"
"$VENV/bin/python" -c 'import pathlib; p = pathlib.Path("slopvac.toml"); p.write_text(p.read_text().replace("id = \"ep\"\n", "id = \"ep\"\nenv = [\"J18_SECRET\"]\n"))'
jx "retrust" trust.txt trust.err "$DENY" "$SLOPVAC" plugins trust ep
jx "granted" o.json e.txt "$SLOPVAC" lint a.md --format json
cat "$J/env.log"
unset J18_SECRET
```

- **Expect:** `add exit=0` and `trust exit=0`. `ungranted exit=0`, and `env.log` holds `unset`: the manifest lists `J18_SECRET` and the process sets it, but the `[[plugins]]` entry does not grant it, so the plugin never sees it. After the grant, `retrust exit=0` and `granted exit=0`, and `env.log` holds a second line, `journey-secret`: the plugin gets a variable only when both lists name it.
- **Expect (negative):** the first run does not leak the variable, so the first line of `env.log` is never `journey-secret`.
- **Trace:** `docs/contract/config.md` section 1.3.1 (`env` in `[[plugins]]`: a plugin gets a variable only when its name is in this list, its manifest lists it in `env`, and the slopvac process sets it), `docs/contract/plugins.md` section 2 (`env` in the manifest), `docs/guides/configuration.md` (Use plugins).

## Success criteria

- SC1: After S4 `doctor --json` reports exactly 6 routes, one per hook kind, all `ready`, and `ok` is true.
- SC2: `spawn.log` holds 0 lines after S1 to S4. The refused runs of S3, S8 and S11 and the removal of S10 add 0 lines.
- SC3: S5 to S10 each give the exit code and the report, file or plan state that their Expect names. The tag appears only with its route (S5). The findings fall on line 2 only of the extracted file (S6). The gate passes at `min = 7` and fails at `min = 8` on the same score (S7). The reporter output, on standard output and with `--out`, equals the expected bytes (S8). The fix gives the expected bytes (S9). The recipe states go `planned`, `missing`, `committed`, `current` and `removed` (S10).
- SC4: Every refusal (S3, S8, S10, S11) exits 2 with the code that its Expect names.
- SC5: Every candidate call that starts no plugin runs under `"$DENY"`, and every refusal of S3, S8, S10 and S11 and the removal of S10 are among them.
- SC6: S12 gives 32 of 32 conformance runs with harness exit 0, and P11 and P13 pass in each. S13 to S20 give the same exit codes and JSON fields for the Rust, TypeScript and Python pack of each hook kind, 3 of 3, and no run reports `plugin-too-large`.
- SC7: S21 loads 7 of the 8 `provides` slots of `data-full`, runs the dependency pair with 1 finding once both are listed, and refuses the 3 control packs with their codes. S22 runs the plugin with an interpreter outside `$VENV`, with `isolated=1` and `nobytecode=1`.
- SC8: S23 refuses 2 of 2 calls without `uv` with exit 2 and their codes, and starts 0 plugin processes.
- SC9: S24 builds a plugin from the published crate and lints with its tag in the report: 1 of 1, once the crate is on crates.io.
- SC10: S25 shows `unset` in `env.log` for the run that the `[[plugins]]` entry does not grant, and `journey-secret` for the run after the grant.

## Known gaps

- G1: Resolved by S21, which installs `data-dep` and `data-dep-host` together and lists the host alone, as the case `dependency-only` does.
- G2: A provider that answers with the network on, and a binary extractor for a PNG diagram, are not covered: S19 and S20 route offline packs and DOCX only. Unconfirmed.
- G3: A plugin installed from an OCI, archive or git source, with a signature and a pinned key, is not covered: the steps add `hk` by path only. The lifecycle commands `search`, `outdated`, `update`, `pin`, `rotate`, `build` and `publish`, and their flags, belong to J08. Unconfirmed.
- G4: Data plugin trust and `SLOPVAC_TRUST` in CI are not covered. The local lifecycle commands `plugins new`, `add --version`, `untrust`, `status`, `sync` and `doctor --config` are not covered either. Unconfirmed.
- G5: The fixer refusals are not covered: `fix-plugin-budget`, `plugin-output-invalid` for an invalid or overlapping edit, `fix-plugin-protected`, and a refused preview. Neither are the `rules` wildcard and first-match order of `[[hooks.fixers]]`. Unconfirmed.
- G6: The recipe path policy (`--allow-path`), `--root`, a stale removal and `--remove` of a file edited after `--apply` are not covered. The built-in harness flags belong to J06 and J10. Unconfirmed.
- G7: A `[hooks]` route of a kind that slopvac does not call (`config-hook-unsupported`) cannot be built: every hook kind of the manifest in 3.0 is wired. Unconfirmed.
- G8: The route refusals for an absent, wrong-kind or revoked plugin, and for a plugin that declares `network = true` (`offline-refused`), are not covered. Neither are duplicate scorer hooks, `[hooks.extractors]` suffix specificity or a built-in suffix, layer replacement of `[hooks]`, and `[hooks.options]` on a recipe. Unconfirmed.
- G9: The runs of S6 to S10, S13 to S18 and S20 to S22 that start a plugin do not yet run under `"$DENY"`. S19 does. S5 does too: its tagged and control calls run under `"$DENY"`, rerun against a build of `origin/main` at `8fb4516e2`. JV-0014 (the Linux wrapper mapped root-owned directories to `nobody`) is fixed by the wrapper change of bead `slopvac-8l4.23.201`, but these steps have not been rerun under the new wrapper. Until they are, their only guard against the network is the candidate's own offline mode. Unconfirmed.
- G10: Protocol faults other than the wrong item id of `rs-provider-wire` (S19), such as a timeout, belong to the conformance suite that S12 runs. Out of scope.
- G11: S22 builds the managed environment online, because uv may need to download the interpreter. S23 covers the refusal without uv. The offline build from a cached interpreter (`--offline --no-python-downloads`), the interpreter-directory refusal `plugins-pyenv-python-dir-untrusted` and the spawn check of an environment edited after trust (threat-model.md, Y5) are not covered. A first try of the offline build in a fresh data directory exited 2 with `sync-failed` while the same sync online and with `UV_OFFLINE=1` exited 0, and no step pins that result (bead filed in the report). Unconfirmed.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
- **Δ6** 2026-12-29 · S6, S17 · behavior-change
  `core:orwell.unsupported-evaluative` merged into `core:prose-inflation.slop-lexicon`: S6 lists no `orwell` finding, and S17 routes the fixer to the new id.
  Evidence: PR #1763, `docs/reference/rules.md` · by: rc.13 cut sweep (intent-gated)
- **Δ4** 2026-12-24 · S13, +S23, +S24 · behavior-change
  A Python plugin whose environment needs a build is refused with `plugins-pyenv-uv-not-found` when no trusted `PATH` directory holds uv, and no trust is recorded. A TypeScript plugin over 32 MiB loads under the manifest-only cap and exits with the protocol status.
  A Rust plugin author takes the SDK from crates.io with `cargo add slopvac-plugin` (S24). The core checks every hook reply the same way for each SDK, so the refusals of S13 to S20 match across languages.
  Evidence: PR #1649, PR #1648, PR #1652, PR #1661, `docs/contract/policies.md`, `docs/contract/threat-model.md` section 6.6 · by: journey-scribe (intent-gated)
- **Δ2** 2026-12-23 · S1, S12, S13, S14, S15, S16, S17, S18, +S19, +S20, +S21, +S22 ·
  behavior-change S12 to S18 run the validation plugins of the Rust, TypeScript and Python SDKs.
  Each runs through the conformance suite and its fixture. New steps cover the provider and
  binary extractor hooks, the data packs and a Python plugin in a managed environment. Evidence:
  PR #1641, #1642, #1646, #1649, bead slopvac-8l4.9.215.6, bead slopvac-8l4.9.216.23 · by:
  journey-scribe (intent-gated)
- **Δ3** 2026-12-24 · S1 to S22 · behavior-change
  The steps that expect a non-zero exit capture it with `jx`, which keeps JSON apart from stderr. S12 reads the 32 code packs from `examples/validation-plugins/index.toml`, including the 16 Python packs, and tells the harness exit 0 from the child exit 1 of P11 and P13. S21 runs the dependency pair.
  Evidence: PR #1613, #1646, #1647, #1648, `docs/contract/plugin-protocol.md` section 12.2 (P11, P13) · by: journey-scribe (intent-gated)
- **Δ5** 2026-12-28 · S11 · behavior-change
  A changed tree of a path code plugin is `untrusted`, not `hash-mismatch`: the lock pins no content for a project directory. `doctor` exits 0, as an `untrusted` route needs no repair, and `lint` refuses with `plugin-untrusted`.
  Evidence: #1776, `docs/contract/plugins.md` section 8, `docs/contract/doctor.md` section 2.4 · by: journey sweep 2
