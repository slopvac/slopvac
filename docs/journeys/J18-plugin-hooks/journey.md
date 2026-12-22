---
id: J18
title: Route a code plugin through every wired hook kind
version: 1
status: draft
last_reviewed: 2026-12-22
actors: [plugin-author, project-owner]
surfaces: [plugins, config, doctor, lint, setup, output-formats]
interfaces: [cli-rc-wheel]
trace: [docs/contract/config.md#134-plugin-hooks, docs/contract/doctor.md, docs/contract/plugin-protocol.md, docs/contract/plugins.md, docs/contract/lint-report.md, docs/guides/writing-plugins.md, docs/guides/agent-setup.md, CHANGELOG.md]
---

## Goal

A plugin author writes one code plugin with a hook of each kind that slopvac 3.0 calls from `lint` and `setup`: tagger, extractor, scorer, reporter, fixer and recipe. A project owner adds it by path, routes every hook in `[hooks]`, trusts it, and checks the routes with `doctor`, `plugins list` and `setup --list`. Then the owner uses each hook through the command that consumes it. Done means these hold:

- Each hook changes the report, the file or the plan as its Expect states, and an unrouted control shows that the hook caused the change.
- No hook process starts before trust, after a refused check, or for a recipe removal.
- Each refusal gives its documented code and exit 2.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the release under test. The steps use `$VENV`, `$SLOPVAC`, `$JROOT` and `$DENY` from that recipe.
- P2: `JLIB` holds the absolute path of `docs/journeys/lib/sv.sh` in the checkout under test. The steps source it for `sv_run LABEL OUT CMD...`, which prints `LABEL exit=N` and keeps standard output and standard error in `OUT`. Where a step needs the JSON report alone, it writes it with `--out` or reads standard output only.
- P3: The plugin SDK `slopvac-plugin==0.2.0` is installed from PyPI into `$VENV` before the egress denial, so the plugin process imports it from `$VENV/bin/python`. This block installs it and creates the project `$JROOT/work/j18/p`:

```sh
# Run parameters for S12 to S18 (bead slopvac-8l4.23.169); empty until the plugins exist.
VALIDATION_PLUGIN_DIR=${VALIDATION_PLUGIN_DIR:-}
VALIDATION_PLUGIN_TAGGER=${VALIDATION_PLUGIN_TAGGER:-tagger}
VALIDATION_PLUGIN_EXTRACTOR=${VALIDATION_PLUGIN_EXTRACTOR:-extractor}
VALIDATION_PLUGIN_SCORER=${VALIDATION_PLUGIN_SCORER:-scorer}
VALIDATION_PLUGIN_REPORTER=${VALIDATION_PLUGIN_REPORTER:-reporter}
VALIDATION_PLUGIN_FIXER=${VALIDATION_PLUGIN_FIXER:-fixer}
VALIDATION_PLUGIN_RECIPE=${VALIDATION_PLUGIN_RECIPE:-recipe}
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
uv pip install --no-config --no-cache --default-index https://pypi.org/simple \
  --only-binary :all: --python "$VENV/bin/python" "slopvac-plugin==0.2.0"
J="$JROOT/work/j18"; rm -rf "$J"; mkdir -p "$J/p"; cd "$J/p"; git init -q
printf 'schema_version = 3\n' > slopvac.toml
: > "$J/spawn.log"
```

- P4: Every candidate call that starts no plugin runs under `"$DENY"`, with `SLOPVAC_OFFLINE=1` from the recipe: `plugins validate`, `add`, `list` and `trust`, `doctor`, `setup --list`, `setup --remove`, and each refusal that stops before a spawn. The runs that start the plugin, in S5 to S10, run the candidate without `"$DENY"`, because under `"$DENY"` on Linux the host reports `plugin-spawn-failed` and starts no plugin (JV-0014). Those runs rely on `SLOPVAC_OFFLINE=1` and the manifest's `network = false` alone, which G9 records. An exit of 125 from `"$DENY"` means the sandbox failed, and the step is `blocked` with triage `environment`.
- P5: The plugin appends one line to `$JROOT/work/j18/spawn.log` each time its process starts. The steps count those lines to prove when slopvac started the plugin and when it did not.
- P6: S12 to S18 need the validation plugins of bead slopvac-8l4.23.169, which are not published yet. The run names their parent directory in `VALIDATION_PLUGIN_DIR`. Each plugin lives in `$VALIDATION_PLUGIN_DIR/<id>`, and the run names the id of each in `VALIDATION_PLUGIN_TAGGER`, `VALIDATION_PLUGIN_EXTRACTOR`, `VALIDATION_PLUGIN_SCORER`, `VALIDATION_PLUGIN_REPORTER`, `VALIDATION_PLUGIN_FIXER` and `VALIDATION_PLUGIN_RECIPE`. Each one provides one hook named `validate` of its kind and behaves as its step states. Until they are published, S12 to S18 are `blocked` with triage `environment`.
- P7: Step state: shared. All steps of this journey run in one session, in the order of the step list, after the setup block of P3. A step reads what the setup block and earlier steps created, so a step run alone in a new session can fail or give a wrong result. To re-check one step, run the journey again from S1.

## Steps

### S1 — Write a code plugin with one hook of each kind {#S1}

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

@plugin.tagger("mark")
def tag(doc, ctx):
    if doc.text.startswith("%% code\n"):
        return [Tag("code", doc.span(0, len(doc.text)), 1.0, "marked document")]
    return []

@plugin.extractor("lines")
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

@plugin.recipe("files")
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

### S2 — Add the plugin by path and list it {#S2}

- **Do:** add `hk` from its directory with the JSON form, read the project config, list the plugins, and read the routes of `doctor` before the config routes any hook.

```sh
. "$JLIB"
J="$JROOT/work/j18"; cd "$J/p"
"$DENY" "$SLOPVAC" plugins add hk --source ./hk --format json > add.json; echo "add exit=$?"
"$VENV/bin/python" -c 'import json; d=json.load(open("add.json")); r=d["result"]; print(r["id"], r["version_requirement"], r["version"], sorted(n["code"] for n in d["notices"]))'
"$VENV/bin/python" -c 'import tomllib; print(tomllib.load(open("slopvac.toml","rb"))["plugins"])'
"$DENY" "$SLOPVAC" plugins list --json > list.json; echo "list exit=$?"
"$VENV/bin/python" -c 'import json; r=json.load(open("list.json"))["result"]; print([(p["id"], p["kind"], p["state"]) for p in r["plugins"]])'
"$DENY" "$SLOPVAC" doctor --json > doctor.json; echo "doctor exit=$?"
"$VENV/bin/python" -c 'import json; d=json.load(open("doctor.json")); print(d["ok"], d.get("routes", "no routes key"))'
wc -l < "$J/spawn.log"
```

- **Expect:** `add exit=0` and `hk ^0.1.0 0.1.0 ['plugins-add-trust-needed', 'revocation-list-missing']`: the plugin is locked at 0.1.0, and the notice says that a code plugin loads only once trusted. The config holds `[{'id': 'hk', 'source': './hk', 'version': '^0.1.0'}]`. `list exit=0` and `[('hk', 'code', 'installed')]`. `doctor exit=0` and `True no routes key`: with no route the report omits `routes`. The last line is `0`.
- **Expect (negative):** adding and listing a code plugin starts no plugin process.
- **Trace:** `docs/contract/plugins.md` section 8 (`plugins add`, `plugins list`), `docs/contract/doctor.md` section 2.4 (`routes`).

### S3 — Route every hook before trust {#S3}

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
"$DENY" "$SLOPVAC" doctor --json > doctor.json; echo "doctor exit=$?"
"$VENV/bin/python" -c 'import json; d=json.load(open("doctor.json")); print(d["ok"], sorted((r["kind"], r["hook"], r["status"]) for r in d["routes"]))'
"$DENY" "$SLOPVAC" lint a.md --format json > o.json 2> e.txt; echo "lint exit=$?"
"$VENV/bin/python" -c 'import json; d=json.load(open("o.json")); print([n["code"] for n in d["notices"]], d["documents"])'
wc -l < "$J/spawn.log"
```

- **Expect:** `doctor exit=0` and `True` with six routes, each `untrusted`: `('extractor', 'hk:lines')`, `('fixer', 'hk:upper')`, `('recipe', 'hk:files')`, `('reporter', 'hk:echo')`, `('scorer', 'hk:words')` and `('tagger', 'hk:mark')`. An untrusted route needs no repair, so `ok` stays true. `lint exit=2` and `['plugin-untrusted'] []`: the report names the refusal and holds no document. The last line is `0`.
- **Expect (negative):** neither `doctor` nor the refused `lint` starts the plugin.
- **Trace:** `docs/contract/config.md` section 1.3.4 (the checks before any spawn), `docs/contract/doctor.md` section 2.4 (route statuses; `untrusted` keeps `ok` true).

### S4 — Trust the plugin and see every route ready {#S4}

- **Do:** trust `hk`, then read the routes of `doctor` and of `setup --list`.

```sh
. "$JLIB"
J="$JROOT/work/j18"; cd "$J/p"
sv_run "trust" o.txt "$DENY" "$SLOPVAC" plugins trust hk; grep -E '^trusted|Trust is not containment' o.txt | cut -c1-60
"$DENY" "$SLOPVAC" doctor --json > doctor.json; echo "doctor exit=$?"
"$VENV/bin/python" -c 'import json; d=json.load(open("doctor.json")); print(d["ok"], sorted({r["status"] for r in d["routes"]}), len(d["routes"]))'
"$DENY" "$SLOPVAC" setup --list --format json > list.json; echo "setuplist exit=$?"
"$VENV/bin/python" -c 'import json; d=json.load(open("list.json")); print([(h["name"], h["source"], h["hook"], h["status"]) for h in d["harnesses"] if h["source"] == "recipe"])'
wc -l < "$J/spawn.log"
```

- **Expect:** `trust exit=0`, a line that starts with `` trusted `hk` with content hash sha256: ``, and the line that starts with `Trust is not containment`. `plugins trust` has no JSON form. `doctor exit=0` and `True ['ready'] 6`. `setuplist exit=0` and `[('zed', 'recipe', 'files', 'ready')]`: one recipe harness, `zed`, from the hook `files` of `hk`, with the status `ready`. The last line is `0`.
- **Expect (negative):** `doctor` and `setup --list` start no plugin.
- **Trace:** `docs/contract/plugins.md` section 8 (`plugins trust`), `docs/contract/doctor.md` section 2.4 (`ready`), `docs/guides/agent-setup.md` (`setup --list` starts no plugin).

### S5 — Tag a marked document with the tagger {#S5}

- **Do:** lint a prose document whose first line is the marker `%% code`, which no built-in format reads as code. Then lint the same file with an empty `taggers` list as the control, and restore the config.

```sh
. "$JLIB"
J="$JROOT/work/j18"; cd "$J/p"
printf '%%%% code\nWe leverage robust tools.\n' > t.md
n0=$(wc -l < "$J/spawn.log")
sv_run "tagged" o.txt "$SLOPVAC" lint t.md --format json --out o.json
"$VENV/bin/python" -c 'import json; d=json.load(open("o.json"))["documents"][0]; print("code" in d["contexts_seen"], len(d["findings"]) > 0)'
cp slopvac.toml s.bak; sed 's/^taggers = \["hk:mark"\]$/taggers = []/' s.bak > slopvac.toml
sv_run "control" o.txt "$SLOPVAC" lint t.md --format json --out o.json
"$VENV/bin/python" -c 'import json; d=json.load(open("o.json"))["documents"][0]; print("code" in d["contexts_seen"], len(d["findings"]) > 0)'
cp s.bak slopvac.toml
[ "$(wc -l < "$J/spawn.log")" -gt "$n0" ] && echo "started"
```

- **Expect:** `tagged exit=1` and `True True`: the tag `code` from `hk:mark` is among the contexts of the document, and the prose findings stay. `control exit=1` and `False True`: without the route the document has no `code` context. The last line is `started`.
- **Trace:** `docs/contract/config.md` section 1.3.4 (`taggers`), `docs/contract/lint-report.md` (`contexts_seen`), `docs/contract/plugin-protocol.md` (tagger results).

### S6 — Lint an extracted file {#S6}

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

- **Expect:** `lint exit=1`, the path `n.adoc`, and findings on line 2 only: `core:orwell.unsupported-evaluative`, `core:prose-craft.first-person-plural` and `core:prose-inflation.slop-lexicon`. `fix exit=1`, the notice code `fix-extracted-unavailable` among the codes, and `file unchanged`.
- **Expect (negative):** `--fix` writes no byte to a file that an extractor read.
- **Trace:** `docs/contract/config.md` section 1.3.4 (`extractors`: each segment is linted as its own run; an extracted file gets no fix and reports `fix-extracted-unavailable`).

### S7 — Pass and fail the gate on the scorer's `min` {#S7}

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

### S8 — Render the report with the reporter {#S8}

- **Do:** lint `c.md` with the listed reporter to standard output and to a file with `--out`, then with a reporter that `[hooks] reporters` does not list.

```sh
. "$JLIB"
J="$JROOT/work/j18"; cd "$J/p"
n0=$(wc -l < "$J/spawn.log")
"$SLOPVAC" lint c.md --format plugin:hk:echo > out.txt; echo "echo exit=$?"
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

### S9 — Fix findings with the fixer {#S9}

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

### S10 — Set up a harness from the recipe {#S10}

- **Do:** plan `setup hk:zed`, show its diff and check it before and after `--apply`. Remove it under `"$DENY"`, then name a harness that the recipe does not claim.

```sh
. "$JLIB"
J="$JROOT/work/j18"; cd "$J/p"
S() { "$VENV/bin/python" -c 'import json,sys; d=json.load(open(sys.argv[1])); print(d["mode"], d["exit"], [(f["path"], f["action"], f["state"]) for f in d["files"]])' "$1"; }
before=$(ls -A | sort | tr '\n' ' ')
"$SLOPVAC" setup hk:zed --format json > s.json; echo "plan exit=$?"; S s.json
sv_run "diff" o.txt "$SLOPVAC" setup hk:zed --diff; grep -c 'slopvac for zed' o.txt
"$SLOPVAC" setup hk:zed --check --format json > s.json; echo "check exit=$?"; S s.json
[ "$(ls -A | sort | tr '\n' ' ')" = "$before" ] && echo "plan, diff and check wrote nothing"
"$SLOPVAC" setup hk:zed --apply --format json > s.json; echo "apply exit=$?"; S s.json
printf '# slopvac for zed\n' | cmp - .zed/slopvac.md && echo "file written"
"$SLOPVAC" setup hk:zed --check --format json > s.json; echo "check exit=$?"; S s.json
n0=$(wc -l < "$J/spawn.log")
"$DENY" "$SLOPVAC" setup hk:zed --remove --format json > s.json; echo "remove exit=$?"; S s.json
[ "$(wc -l < "$J/spawn.log")" = "$n0" ] && echo "remove started no plugin"
test -e .zed/slopvac.md && echo "FILE LEFT" || echo "file removed"
sv_run "vim" o.txt "$DENY" "$SLOPVAC" setup hk:vim; grep -o '^error\[[a-z-]*\]' o.txt
```

- **Expect:** `plan exit=0` and `plan 0 [('.zed/slopvac.md', 'write', 'planned')]`. `diff exit=0` and the count `1`. The first `check` gives exit 1 and `check 1 [('.zed/slopvac.md', 'write', 'missing')]`. Then `plan, diff and check wrote nothing`. `apply exit=0` and `apply 0 [('.zed/slopvac.md', 'write', 'committed')]`, then `file written`. The second `check` gives `check exit=0` and `check 0 [('.zed/slopvac.md', 'write', 'current')]`. `remove exit=0` and `remove 0 [('.zed/slopvac.md', 'remove', 'removed')]`, then `remove started no plugin` and `file removed`. `vim exit=2` and `error[config-hook-unclaimed]`.
- **Expect (negative):** a plan, a diff and a check write nothing. A removal deletes the recorded file without `--apply` and starts no plugin, so it runs under `"$DENY"`.
- **Trace:** `docs/guides/agent-setup.md` (Set up a harness from a plugin recipe), `docs/contract/config.md` section 1.3.4 (`recipes`), `crates/slopvac/src/setup_recipe.rs` (a removal makes the route checks and spawns nothing).

### S11 — Refuse an options table on a tagger and a changed plugin tree {#S11}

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
"$DENY" "$SLOPVAC" doctor --json > doctor.json; echo "doctor exit=$?"
"$VENV/bin/python" -c 'import json; d=json.load(open("doctor.json")); print(d["ok"], sorted({r["status"] for r in d["routes"]}))'
"$DENY" "$SLOPVAC" lint c.md --format json > o.json 2> e.txt; echo "lint exit=$?"
"$VENV/bin/python" -c 'import json; d=json.load(open("o.json")); print([n["code"] for n in d["notices"]], d["documents"])'
[ "$(wc -l < "$J/spawn.log")" = "$n0" ] && echo "no spawn"
cp p.bak hk/plugin.py
"$DENY" "$SLOPVAC" doctor --json > doctor.json; echo "restored exit=$?"
"$VENV/bin/python" -c 'import json; d=json.load(open("doctor.json")); print(d["ok"], sorted({r["status"] for r in d["routes"]}))'
```

- **Expect:** `options exit=2` and `error[config-hook-options-invalid]`: a config error stops the run before any report, so the step reads the code from standard error. `doctor exit=2` and `False ['hash-mismatch']`. `lint exit=2` and `['plugin-tampered'] []`. Then `no spawn`. `restored exit=0` and `True ['ready']`.
- **Expect (negative):** neither refusal starts the plugin, and a changed tree never runs under the old trust.
- **Trace:** `docs/contract/config.md` section 1.3.4 (`config-hook-options-invalid`; at spawn the host hashes the tree again), `docs/contract/doctor.md` section 2.4 (`hash-mismatch` makes `ok` false).

### S12 — Add, trust and route the validation plugins {#S12}

- **Do:** in a new project, add and trust each validation plugin of P6, route its `validate` hook, and read the routes of `doctor`.

```sh
. "$JLIB"
: "${VALIDATION_PLUGIN_DIR:?the validation plugins of bead slopvac-8l4.23.169 are not published yet}"
J="$JROOT/work/j18"; rm -rf "$J/v"; mkdir -p "$J/v"; cd "$J/v"; git init -q
printf 'schema_version = 3\n' > slopvac.toml
VT=${VALIDATION_PLUGIN_TAGGER:?} VE=${VALIDATION_PLUGIN_EXTRACTOR:?} VS=${VALIDATION_PLUGIN_SCORER:?}
VR=${VALIDATION_PLUGIN_REPORTER:?} VF=${VALIDATION_PLUGIN_FIXER:?} VC=${VALIDATION_PLUGIN_RECIPE:?}
for id in "$VT" "$VE" "$VS" "$VR" "$VF" "$VC"; do
  "$DENY" "$SLOPVAC" plugins add "$id" --source "$VALIDATION_PLUGIN_DIR/$id" --format json > add.json; echo "$id add exit=$?"
  sv_run "$id trust" o.txt "$DENY" "$SLOPVAC" plugins trust "$id"
done
cat >> slopvac.toml <<EOF

[hooks]
taggers = ["$VT:validate"]
reporters = ["$VR:validate"]
recipes = ["$VC:validate"]

[hooks.extractors]
".vtxt" = "$VE:validate"

[[hooks.scorers]]
hook = "$VS:validate"
min = 1

[[hooks.fixers]]
hook = "$VF:validate"
rules = ["core:prose-inflation.slop-lexicon"]
EOF
"$DENY" "$SLOPVAC" doctor --json > doctor.json; echo "doctor exit=$?"
"$VENV/bin/python" -c 'import json; d=json.load(open("doctor.json")); print(d["ok"], sorted((r["kind"], r["status"]) for r in d["routes"]))'
```

- **Expect:** each `<id> add exit=0` and `<id> trust exit=0`. `doctor exit=0` and `True` with six routes, one per kind, each `ready`.
- **Trace:** bead slopvac-8l4.23.169 (the validation plugins), `docs/contract/doctor.md` section 2.4.

### S13 — Tag through the validation tagger {#S13}

- **Do:** lint a document whose first line is `%% validation`, and the same text without that line.

```sh
J="$JROOT/work/j18"; cd "$J/v"
printf '%%%% validation\nWe leverage robust tools.\n' > t.md; printf 'We leverage robust tools.\n' > u.md
"$SLOPVAC" lint t.md u.md --format json > o.json; echo "lint exit=$?"
"$VENV/bin/python" -c 'import json; d=json.load(open("o.json")); print([(x["path"], "validation" in x["contexts_seen"]) for x in d["documents"]])'
```

- **Expect:** `lint exit=1` and `[('t.md', True), ('u.md', False)]`: the validation tagger tags only the marked document with `validation`.
- **Trace:** `docs/contract/config.md` section 1.3.4 (`taggers`).

### S14 — Extract through the validation extractor {#S14}

- **Do:** lint a `.vtxt` file whose second line holds padded wording.

```sh
J="$JROOT/work/j18"; cd "$J/v"
printf 'Plain line one.\nWe leverage robust tools.\n' > n.vtxt
"$SLOPVAC" lint n.vtxt --format json > o.json; echo "lint exit=$?"
"$VENV/bin/python" -c 'import json; d=json.load(open("o.json"))["documents"][0]; print(d["path"], sorted({f["line"] for f in d["findings"]}))'
```

- **Expect:** `lint exit=1` and `n.vtxt [2]`: the extractor returns each non-empty line as one prose segment, and the findings map back to line 2 of the file.
- **Trace:** `docs/contract/config.md` section 1.3.4 (`extractors`).

### S15 — Gate through the validation scorer {#S15}

- **Do:** lint a document with no finding and a document with findings. The validation scorer returns the number of findings.

```sh
J="$JROOT/work/j18"; cd "$J/v"
printf 'The parser reads 40 files per second.\n' > c.md
for f in c.md u.md; do
  "$SLOPVAC" lint "$f" --format json > o.json; echo "$f exit=$?"
  "$VENV/bin/python" -c 'import json; d=json.load(open("o.json"))["documents"][0]; print([(s["status"], s["min"]) for s in d["plugin_scores"]])'
done
```

- **Expect:** `c.md exit=1` and `[('below-min', 1.0)]`: a score of 0 is less than `min = 1` and fails a document that passes every core threshold. `u.md exit=1` and `[('scored', 1.0)]`.
- **Trace:** `docs/contract/config.md` section 1.3.4 (`[[hooks.scorers]]`).

### S16 — Render through the validation reporter {#S16}

- **Do:** lint `u.md` with the validation reporter.

```sh
J="$JROOT/work/j18"; cd "$J/v"
"$SLOPVAC" lint u.md --format "plugin:$VALIDATION_PLUGIN_REPORTER:validate" > out.txt; echo "render exit=$?"
printf 'validation-report passed=False\n' | cmp - out.txt && echo "reporter output exact"
```

- **Expect:** `render exit=1` and `reporter output exact`: the reporter writes `validation-report passed=<summary.passed>` and a newline.
- **Trace:** `docs/contract/config.md` section 1.3.4 (`reporters`).

### S17 — Fix through the validation fixer {#S17}

- **Do:** fix `u.md` and compare its bytes.

```sh
J="$JROOT/work/j18"; cd "$J/v"
"$SLOPVAC" lint u.md --fix > o.txt; echo "fix exit=$?"
printf 'We LEVERAGE ROBUST tools.\n' | cmp - u.md && echo "file fixed"
```

- **Expect:** `fix exit=0` and `file fixed`: the fixer replaces each routed finding's span with its upper case.
- **Trace:** `docs/contract/config.md` section 1.3.4 (`[[hooks.fixers]]`).

### S18 — Set up through the validation recipe {#S18}

- **Do:** apply the recipe for the harness `validation`, then remove it under `"$DENY"`.

```sh
J="$JROOT/work/j18"; cd "$J/v"
H="$VALIDATION_PLUGIN_RECIPE:validation"
"$SLOPVAC" setup "$H" --apply --format json > s.json; echo "apply exit=$?"
printf '# validation\n' | cmp - .validation/slopvac.md && echo "file written"
"$DENY" "$SLOPVAC" setup "$H" --remove --format json > s.json; echo "remove exit=$?"
"$VENV/bin/python" -c 'import json; print([(f["path"], f["state"]) for f in json.load(open("s.json"))["files"]])'
```

- **Expect:** `apply exit=0` and `file written`: the recipe plans one write of `.validation/slopvac.md` with the content `# validation` and a newline. `remove exit=0` and `[('.validation/slopvac.md', 'removed')]`.
- **Trace:** `docs/guides/agent-setup.md` (Set up a harness from a plugin recipe).

## Success criteria

- SC1: After S4 `doctor --json` reports exactly 6 routes, one per hook kind, all `ready`, and `ok` is true.
- SC2: `spawn.log` holds 0 lines after S1 to S4. The refused runs of S3, S8 and S11 and the removal of S10 add 0 lines.
- SC3: S5 to S10 each give the exit code and the report, file or plan state that their Expect names. The tag appears only with its route (S5). The findings fall on line 2 only of the extracted file (S6). The gate passes at `min = 7` and fails at `min = 8` on the same score (S7). The reporter output, on standard output and with `--out`, equals the expected bytes (S8). The fix gives the expected bytes (S9). The recipe states go `planned`, `missing`, `committed`, `current` and `removed` (S10).
- SC4: Every refusal (S3, S8, S10, S11) exits 2 with the code that its Expect names.
- SC5: Every candidate call that starts no plugin runs under `"$DENY"`, and every refusal of S3, S8, S10 and S11 and the removal of S10 are among them.
- SC6: S12 to S18 give their Expect with the validation plugins of P6.

## Known gaps

- G1: S12 to S18 need the validation plugins from bead slopvac-8l4.23.169, which are not published yet. Each step names the behaviour that its plugin must have: the marker `%% validation`, the suffix `.vtxt`, a score equal to the finding count, the reporter line, the upper-case fix, and the recipe file `.validation/slopvac.md`. Unconfirmed.
- G2: The review provider (`[review] provider`) and binary extractor (`[formats]`) routes are covered by J10 and J13, not here. Out of scope.
- G3: A plugin installed from an OCI, archive or git source, with a signature and a pinned key, is not covered: the steps add `hk` by path only. The lifecycle commands `search`, `outdated`, `update`, `pin`, `rotate`, `build` and `publish`, and their flags, belong to J08. Unconfirmed.
- G4: Data plugin trust and `SLOPVAC_TRUST` in CI are not covered. The local lifecycle commands `plugins new`, `add --version`, `untrust`, `status`, `sync` and `doctor --config` are not covered either. Unconfirmed.
- G5: The fixer refusals are not covered: `fix-plugin-budget`, `plugin-output-invalid` for an invalid or overlapping edit, `fix-plugin-protected`, and a refused preview. Neither are the `rules` wildcard and first-match order of `[[hooks.fixers]]`. Unconfirmed.
- G6: The recipe path policy (`--allow-path`), `--root`, a stale removal and `--remove` of a file edited after `--apply` are not covered. The built-in harness flags belong to J06 and J10. Unconfirmed.
- G7: A `[hooks]` route of a kind that slopvac does not call (`config-hook-unsupported`) cannot be built: every hook kind of the manifest in 3.0 is wired. Unconfirmed.
- G8: The route refusals for an absent, wrong-kind or revoked plugin, and for a plugin that declares `network = true` (`offline-refused`), are not covered. Neither are duplicate scorer hooks, `[hooks.extractors]` suffix specificity or a built-in suffix, layer replacement of `[hooks]`, and `[hooks.options]` on a recipe. Unconfirmed.
- G9: The runs of S5 to S10 that start the plugin do not run under `"$DENY"` (JV-0014). Their only guard against the network is the candidate's own offline mode, so no step confirms that a hook run opens no connection. Unconfirmed.
- G10: Protocol faults, such as a timeout or a malformed reply, belong to the conformance tests of `slopvac-plugin-conformance`, not to this journey. Out of scope.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
