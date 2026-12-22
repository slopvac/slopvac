---
id: J18
title: Route a code plugin through every wired hook kind
version: 1
status: draft
last_reviewed: 2026-12-22
actors: [plugin-author, project-owner]
surfaces: [plugins, config, doctor, lint, setup, output-formats]
interfaces: [cli-rc-wheel]
trace: [docs/contract/config.md#134-plugin-hooks, docs/contract/doctor.md, docs/contract/plugin-protocol.md, docs/contract/plugins.md, docs/guides/writing-plugins.md, docs/guides/agent-setup.md, CHANGELOG.md]
---

## Goal

A plugin author writes one code plugin with a hook of each kind that slopvac 3.0 calls from `lint` and `setup`: tagger, extractor, scorer, reporter, fixer and recipe. A project owner adds it by path, routes every hook in `[hooks]`, trusts it, checks the routes with `doctor`, `plugins list` and `setup --list`, and then uses each hook. Done means each hook changes the report, the file or the plan as its Expect states, no hook process starts before trust or after a refused check, and each refusal gives its documented code and exit 2.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test. The steps use `$VENV`, `$SLOPVAC`, `$JROOT` and `$DENY` from that recipe.
- P2: `JLIB` holds the absolute path of `docs/journeys/lib/sv.sh` in the checkout under test. The steps source it for `sv_run LABEL OUT CMD...`, which prints `LABEL exit=N` and keeps the output in `OUT`.
- P3: The plugin SDK `slopvac-plugin==0.2.0` is installed from PyPI into `$VENV` before the egress denial, so the plugin process imports it from `$VENV/bin/python`. This block installs it and creates the project `$JROOT/work/j18/p`:

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
uv pip install --no-config --no-cache --default-index https://pypi.org/simple \
  --only-binary :all: --python "$VENV/bin/python" "slopvac-plugin==0.2.0"
J="$JROOT/work/j18"; rm -rf "$J"; mkdir -p "$J/p"; cd "$J/p"; git init -q
printf 'schema_version = 3\n' > slopvac.toml
```

- P4: Every step that does not start the plugin runs the candidate under `"$DENY"`, with `SLOPVAC_OFFLINE=1` from the recipe: `plugins validate`, `add`, `list` and `trust`, `doctor`, `setup --list`, and each refusal that stops before a spawn. The runs that start the plugin (S5 to S10) run the candidate without `"$DENY"`, because under `"$DENY"` on Linux the host reports `plugin-spawn-failed` and starts no plugin (JV-0014). Those runs rely on `SLOPVAC_OFFLINE=1` and the manifest's `network = false` alone, which G9 records. An exit of 125 from `"$DENY"` means the sandbox failed, and the step is `blocked` with triage `environment`.
- P5: The plugin appends one line to `$JROOT/work/j18/spawn.log` each time its process starts. The steps count those lines to prove when slopvac started the plugin and when it did not.
- P6: S12 needs, for each hook kind, the validation plugin for that kind from bead slopvac-8l4.23.169 (not published yet). The run names their parent directory in `VALIDATION_PLUGIN_DIR` and the plugin id of each kind in `VALIDATION_PLUGIN_TAGGER`, `VALIDATION_PLUGIN_EXTRACTOR`, `VALIDATION_PLUGIN_SCORER`, `VALIDATION_PLUGIN_REPORTER`, `VALIDATION_PLUGIN_FIXER` and `VALIDATION_PLUGIN_RECIPE`. Each plugin lives in `$VALIDATION_PLUGIN_DIR/<id>`. Until they are published, S12 is `blocked`.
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
  { kind = "tagger", id = "fences", tags = ["code"] },
  { kind = "extractor", id = "lines", suffixes = [".adoc"] },
  { kind = "scorer", id = "count" },
  { kind = "fixer", id = "upper" },
  { kind = "reporter", id = "plain" },
  { kind = "recipe", id = "files", harnesses = ["zed"] },
]
features = { required = [], optional = [] }
EOF
cat > hk/plugin.py <<EOF
#!$VENV/bin/python
from slopvac_plugin import Edit, Plugin, RecipeFile, Rendered, Segment, Tag
with open("$J/spawn.log", "a") as log:
    log.write("start\n")
plugin = Plugin("hk", "0.1.0")

@plugin.tagger("fences")
def tag(doc, ctx):
    if doc.text.startswith(chr(96) * 3):
        return [Tag("code", doc.span(0, len(doc.text)), 1.0, "fenced document")]
    return []

@plugin.extractor("lines")
def extract(doc, ctx):
    off, segs = 0, []
    for line in doc.text.splitlines(keepends=True):
        segs.append(Segment(doc.span(off, off + len(line)), "prose"))
        off += len(line)
    return segs

@plugin.scorer("count")
def score(doc, findings, ctx):
    return len(findings)

@plugin.fixer("upper")
def fix(doc, findings, ctx):
    return [Edit(i, f.span, doc.slice(f.span).upper()) for i, f in enumerate(findings)]

@plugin.reporter("plain")
def render(report, options, ctx):
    return Rendered("hk-report keys=%d label=%s\n" % (len(report), options.get("label")))

@plugin.recipe("files")
def plan(harness, options, ctx):
    return [RecipeFile(".zed/slopvac.md", "write", "# slopvac for zed\n")]

if __name__ == "__main__":
    plugin.run()
EOF
chmod +x hk/plugin.py
sv_run "validate" o.txt "$DENY" "$SLOPVAC" plugins validate hk; cat o.txt
test -e "$J/spawn.log" && echo "SPAWNED" || echo "not started"
```

- **Expect:** `validate exit=0` and the line `hk 0.1.0 (code) is valid; rules: 0.` The last line is `not started`.
- **Expect (negative):** `plugins validate` accepts the hook claims `tags`, `suffixes` and `harnesses`, and it does not start the plugin.
- **Trace:** `docs/guides/writing-plugins.md` (Write a code plugin), `docs/contract/plugin-protocol.md` (the hook kinds and their manifest claims).

### S2 — Add the plugin by path and list it {#S2}

- **Do:** add `hk` from its directory, then list the plugins in text and JSON, and read the routes of `doctor` before the config routes any hook.

```sh
. "$JLIB"
J="$JROOT/work/j18"; cd "$J/p"
sv_run "add" o.txt "$DENY" "$SLOPVAC" plugins add hk --source ./hk; cat o.txt
grep -c '^\[\[plugins\]\]' slopvac.toml
sv_run "list" o.txt "$DENY" "$SLOPVAC" plugins list; cat o.txt
sv_run "listjson" o.json "$DENY" "$SLOPVAC" plugins list --json
"$VENV/bin/python" -c 'import json; r=json.load(open("o.json"))["result"]; print([(p["id"], p["kind"], p["state"]) for p in r["plugins"]])'
sv_run "doctor" o.json "$DENY" "$SLOPVAC" doctor --json
"$VENV/bin/python" -c 'import json; d=json.load(open("o.json")); print(d["ok"], d.get("routes") or [])'
test -e "$J/spawn.log" && echo "SPAWNED" || echo "not started"
```

- **Expect:** `add exit=0`, with a line that says `hk` was added with the requirement `^0.1.0` and locked at 0.1.0, and a line that says a code plugin loads only once trusted and names `slopvac plugins trust hk`. The count of `[[plugins]]` tables is `1`. `list exit=0` with the lines `core 3.0.0-rc.N: built in` and `hk 0.1.0 (code): installed`. `listjson exit=0` and `[('hk', 'code', 'installed')]`. `doctor exit=0` and `True []`: no route exists yet. The last line is `not started`.
- **Expect (negative):** adding and listing a code plugin starts no plugin process.
- **Trace:** `docs/contract/plugins.md` section 8 (`plugins add`, `plugins list`), `docs/contract/doctor.md` section 2.4 (`routes`).

### S3 — Route every hook before trust {#S3}

- **Do:** list each hook of `hk` in `[hooks]`, with an options table for the reporter. Run `doctor` and `lint` before the plugin is trusted.

```sh
. "$JLIB"
J="$JROOT/work/j18"; cd "$J/p"
cat >> slopvac.toml <<'EOF'

[hooks]
taggers = ["hk:fences"]
reporters = ["hk:plain"]
recipes = ["hk:files"]

[hooks.extractors]
".adoc" = "hk:lines"

[[hooks.scorers]]
hook = "hk:count"
min = 0

[[hooks.fixers]]
hook = "hk:upper"
rules = ["core:prose-inflation.slop-lexicon"]

[hooks.options."hk:plain"]
label = "j18"
EOF
printf 'We leverage robust tools.\n' > a.md
sv_run "doctor" o.json "$DENY" "$SLOPVAC" doctor --json
"$VENV/bin/python" -c 'import json; d=json.load(open("o.json")); print(d["ok"], sorted((r["kind"], r["hook"], r["status"]) for r in d["routes"]))'
sv_run "lint" o.txt "$DENY" "$SLOPVAC" lint a.md; head -1 o.txt
test -e "$J/spawn.log" && echo "SPAWNED" || echo "not started"
```

- **Expect:** `doctor exit=0` and `True` with six routes, each `untrusted`: `('extractor', 'hk:lines')`, `('fixer', 'hk:upper')`, `('recipe', 'hk:files')`, `('reporter', 'hk:plain')`, `('scorer', 'hk:count')` and `('tagger', 'hk:fences')`. An untrusted route needs no repair, so `ok` stays true. `lint exit=2` and the line `error[plugin-untrusted]` that names `hk`. The last line is `not started`.
- **Expect (negative):** neither `doctor` nor the refused `lint` starts the plugin, and the lint writes no report of `a.md`.
- **Trace:** `docs/contract/config.md` section 1.3.4 (the checks before any spawn), `docs/contract/doctor.md` section 2.4 (route statuses; `untrusted` keeps `ok` true).

### S4 — Trust the plugin and see every route ready {#S4}

- **Do:** trust `hk`, then read the routes of `doctor` and `setup --list`.

```sh
. "$JLIB"
J="$JROOT/work/j18"; cd "$J/p"
sv_run "trust" o.txt "$DENY" "$SLOPVAC" plugins trust hk; grep -E '^trusted|Trust is not containment' o.txt | cut -c1-60
sv_run "doctor" o.json "$DENY" "$SLOPVAC" doctor --json
"$VENV/bin/python" -c 'import json; d=json.load(open("o.json")); print(d["ok"], sorted({r["status"] for r in d["routes"]}), len(d["routes"]))'
sv_run "setuplist" o.txt "$DENY" "$SLOPVAC" setup --list; grep '^zed' o.txt
test -e "$J/spawn.log" && echo "SPAWNED" || echo "not started"
```

- **Expect:** `trust exit=0`, a line that starts with `` trusted `hk` with content hash sha256: ``, and the line that starts with `Trust is not containment`. `doctor exit=0` and `True ['ready'] 6`. `setuplist exit=0` and one line for `zed` that names `recipe hk:files ready`. The last line is `not started`.
- **Expect (negative):** `doctor` and `setup --list` start no plugin.
- **Trace:** `docs/contract/plugins.md` section 8 (`plugins trust`), `docs/contract/doctor.md` section 2.4 (`ready`), `docs/guides/agent-setup.md` (`setup --list` starts no plugin).

### S5 — Tag a fenced document with the tagger {#S5}

- **Do:** lint a document that is one fenced block, with padded wording inside the fence.

```sh
. "$JLIB"
J="$JROOT/work/j18"; cd "$J/p"
printf '%s\nWe leverage robust tools.\n%s\n' '```' '```' > f.md
sv_run "lint" o.txt "$SLOPVAC" lint f.md --format json --out o.json
"$VENV/bin/python" -c 'import json; d=json.load(open("o.json"))["documents"][0]; print(d["contexts_seen"], len(d["findings"]))'
test -s "$J/spawn.log" && echo "started" || echo "NOT STARTED"
```

- **Expect:** `lint exit=0` and `['code'] 0`: the tag `code` from `hk:fences` covers the whole document, so no prose rule reports on it. The last line is `started`.
- **Trace:** `docs/contract/config.md` section 1.3.4 (`taggers`), `docs/contract/plugin-protocol.md` (tagger results).

### S6 — Lint an extracted file {#S6}

- **Do:** lint an `.adoc` file, which no built-in format reads, then run `--fix` on it.

```sh
. "$JLIB"
J="$JROOT/work/j18"; cd "$J/p"
printf 'Plain line one.\nWe leverage robust tools.\n' > n.adoc
cp n.adoc n.before
sv_run "lint" o.txt "$SLOPVAC" lint n.adoc --format json --out o.json
"$VENV/bin/python" -c 'import json; d=json.load(open("o.json"))["documents"][0]; print(d["path"], sorted({(f["rule_id"], f["line"]) for f in d["findings"]}))'
sv_run "fix" o.txt "$SLOPVAC" lint n.adoc --fix; grep -o 'notice\[fix-extracted-unavailable\]' o.txt
cmp -s n.adoc n.before && echo "file unchanged"
```

- **Expect:** `lint exit=1`, the path `n.adoc`, and findings on line 2 only: `core:orwell.unsupported-evaluative`, `core:prose-craft.first-person-plural` and `core:prose-inflation.slop-lexicon`. `fix exit=1`, the notice `notice[fix-extracted-unavailable]`, and `file unchanged`.
- **Expect (negative):** `--fix` writes no byte to a file that an extractor read.
- **Trace:** `docs/contract/config.md` section 1.3.4 (`extractors`: each segment is linted as its own run; an extracted file gets no fix and reports `fix-extracted-unavailable`).

### S7 — Score a document and fail the gate on `min` {#S7}

- **Do:** lint `a.md` with `min = 0`, then with `min = 10`.

```sh
. "$JLIB"
J="$JROOT/work/j18"; cd "$J/p"
printf 'We leverage robust tools.\n' > a.md
sv_run "min0" o.txt "$SLOPVAC" lint a.md --format json --out o.json
"$VENV/bin/python" -c 'import json; d=json.load(open("o.json"))["documents"][0]; print(d["plugin_scores"])'
sed 's/^min = 0$/min = 10/' slopvac.toml > s.tmp && mv s.tmp slopvac.toml
sv_run "min10" o.txt "$SLOPVAC" lint a.md --format json --out o.json
"$VENV/bin/python" -c 'import json; d=json.load(open("o.json"))["documents"][0]; print(d["plugin_scores"][0]["status"], [r for r in d["gate"]["reasons"] if "hk:count" in r])'
sed 's/^min = 10$/min = 0/' slopvac.toml > s.tmp && mv s.tmp slopvac.toml
```

- **Expect:** `min0 exit=1` (the core rules fail the gate) and `[{'hook': 'hk:count', 'score': 4.0, 'min': 0.0, 'status': 'scored'}]`: the scorer returns the number of findings. `min10 exit=1`, the status `below-min`, and one gate reason that names the score 4, `hk:count` and the minimum 10.
- **Trace:** `docs/contract/config.md` section 1.3.4 (`[[hooks.scorers]]`: a score less than `min` fails the gate), `docs/contract/lint-report.md` (`plugin_scores`).

### S8 — Render the report with the reporter {#S8}

- **Do:** lint `a.md` with the listed reporter, then with a reporter that `[hooks] reporters` does not list.

```sh
. "$JLIB"
J="$JROOT/work/j18"; cd "$J/p"
n0=$(wc -l < "$J/spawn.log")
sv_run "plain" o.txt "$SLOPVAC" lint a.md --format plugin:hk:plain; cat o.txt
n1=$(wc -l < "$J/spawn.log")
sv_run "unlisted" o.txt "$DENY" "$SLOPVAC" lint a.md --format plugin:hk:nope; head -1 o.txt
[ "$(wc -l < "$J/spawn.log")" = "$n1" ] && [ "$n1" -gt "$n0" ] && echo "only the listed reporter started"
```

- **Expect:** `plain exit=1` (the gate fails) and the one line `hk-report keys=5 label=j18`: the reporter got the report document and the options table of `[hooks.options."hk:plain"]`. `unlisted exit=2` and `error[hook-not-allowed]` that names `hk:nope`. The last line is `only the listed reporter started`.
- **Expect (negative):** the refused selector starts no plugin process.
- **Trace:** `docs/contract/config.md` section 1.3.4 (`reporters`, `[hooks.options]`, `hook-not-allowed`).

### S9 — Fix findings with the fixer {#S9}

- **Do:** preview the plugin fix of `a.md` with `--dry-run`, then apply it and lint again.

```sh
. "$JLIB"
J="$JROOT/work/j18"; cd "$J/p"
printf 'We leverage robust tools.\n' > a.md
sv_run "dry" o.txt "$SLOPVAC" lint a.md --fix --dry-run; grep -E '^[-+][^-+]' o.txt
grep -qx 'We leverage robust tools.' a.md && echo "file unchanged"
sv_run "fix" o.txt "$SLOPVAC" lint a.md --fix; tail -1 o.txt
cat a.md
sv_run "again" o.txt "$SLOPVAC" lint a.md; tail -1 o.txt
```

- **Expect:** `dry exit=1` and the diff lines `-We leverage robust tools.` and `+We LEVERAGE ROBUST tools.`, then `file unchanged`. `fix exit=0` and a summary that ends with `PASS`. The file holds `We LEVERAGE ROBUST tools.` `again exit=0` and a summary that ends with `PASS`.
- **Expect (negative):** `--dry-run` writes no file.
- **Trace:** `docs/contract/config.md` section 1.3.4 (`[[hooks.fixers]]`, `lint --fix --dry-run`), `docs/guides/writing-plugins.md` (Fix findings with a plugin).

### S10 — Set up a harness from the recipe {#S10}

- **Do:** plan `setup hk:zed`, show its diff, apply it, check it and remove it. Then name a harness that the recipe does not claim.

```sh
. "$JLIB"
J="$JROOT/work/j18"; cd "$J/p"
sv_run "plan" o.txt "$SLOPVAC" setup hk:zed; cat o.txt
test -e .zed && echo "PLAN WROTE" || echo "plan wrote nothing"
sv_run "diff" o.txt "$SLOPVAC" setup hk:zed --diff; grep -c 'slopvac for zed' o.txt
sv_run "apply" o.txt "$SLOPVAC" setup hk:zed --apply; cat .zed/slopvac.md
sv_run "check" o.txt "$SLOPVAC" setup hk:zed --check; cat o.txt
sv_run "remove" o.txt "$SLOPVAC" setup hk:zed --remove; cat o.txt
test -e .zed/slopvac.md && echo "FILE LEFT" || echo "file removed"
sv_run "vim" o.txt "$DENY" "$SLOPVAC" setup hk:vim; head -1 o.txt | cut -c1-31
```

- **Expect:** `plan exit=0`, the line `write .zed/slopvac.md (18 bytes)`, and `plan wrote nothing`. `diff exit=0` and the count `1`. `apply exit=0` and the file holds `# slopvac for zed`. `check exit=0` and the line `current .zed/slopvac.md (18 bytes)`. `remove exit=0`, the line `remove .zed/slopvac.md`, and `file removed`. `vim exit=2` and `error[config-hook-unclaimed]`.
- **Expect (negative):** without `--apply` setup writes nothing.
- **Trace:** `docs/guides/agent-setup.md` (Set up a harness from a plugin recipe), `docs/contract/config.md` section 1.3.4 (`recipes`).

### S11 — Refuse an options table on a tagger and a changed plugin tree {#S11}

- **Do:** add an options table for the tagger and lint. Remove it, append a line to `hk/plugin.py`, and run `doctor` and `lint`. Restore the file and run `doctor` again.

```sh
. "$JLIB"
J="$JROOT/work/j18"; cd "$J/p"
printf 'We leverage robust tools.\n' > a.md
cp slopvac.toml s.bak; cp hk/plugin.py p.bak
printf '\n[hooks.options."hk:fences"]\nx = 1\n' >> slopvac.toml
n0=$(wc -l < "$J/spawn.log")
sv_run "options" o.txt "$DENY" "$SLOPVAC" lint a.md; head -1 o.txt | cut -c1-36
cp s.bak slopvac.toml
printf '# changed\n' >> hk/plugin.py
sv_run "doctor" o.json "$DENY" "$SLOPVAC" doctor --json
"$VENV/bin/python" -c 'import json; d=json.load(open("o.json")); print(d["ok"], sorted({r["status"] for r in d["routes"]}))'
sv_run "lint" o.txt "$DENY" "$SLOPVAC" lint a.md; head -1 o.txt | cut -c1-23
[ "$(wc -l < "$J/spawn.log")" = "$n0" ] && echo "no spawn"
cp p.bak hk/plugin.py
sv_run "restored" o.json "$DENY" "$SLOPVAC" doctor --json
"$VENV/bin/python" -c 'import json; d=json.load(open("o.json")); print(d["ok"], sorted({r["status"] for r in d["routes"]}))'
```

- **Expect:** `options exit=2` and `error[config-hook-options-invalid]`. `doctor exit=2` and `False ['hash-mismatch']`. `lint exit=2` and `error[plugin-tampered]`. Then `no spawn`. `restored exit=0` and `True ['ready']`.
- **Expect (negative):** neither refusal starts the plugin, and a changed tree never runs under the old trust.
- **Trace:** `docs/contract/config.md` section 1.3.4 (`config-hook-options-invalid`; at spawn the host hashes the tree again), `docs/contract/doctor.md` section 2.4 (`hash-mismatch` makes `ok` false).

### S12 — Run the validation plugins of each hook kind {#S12}

- **Do:** for each hook kind, take the validation plugin for that kind from bead slopvac-8l4.23.169 (not published yet), named by its `VALIDATION_PLUGIN_<KIND>` id, and run `plugins test` on it. Then add, trust and route each one as S2 to S4 do for `hk`, and run `doctor`.

```sh
. "$JLIB"
: "${VALIDATION_PLUGIN_DIR:?the validation plugins of bead slopvac-8l4.23.169 are not published yet}"
for id in "${VALIDATION_PLUGIN_TAGGER:?}" "${VALIDATION_PLUGIN_EXTRACTOR:?}" "${VALIDATION_PLUGIN_SCORER:?}" \
          "${VALIDATION_PLUGIN_REPORTER:?}" "${VALIDATION_PLUGIN_FIXER:?}" "${VALIDATION_PLUGIN_RECIPE:?}"; do
  sv_run "$id-test" o.txt "$DENY" "$SLOPVAC" plugins test "$VALIDATION_PLUGIN_DIR/$id"; tail -1 o.txt
done
```

- **Expect:** each `<id>-test exit=0` with `0 failed, 0 incomplete` in its summary. After the add, trust and route of each plugin, `doctor --json` reports its route `ready`. The exact project config and hook ids follow from the manifests of those plugins, which do not exist yet.
- **Trace:** bead slopvac-8l4.23.169 (the validation plugins). Until they exist this step is `blocked` with triage `environment`, and its Expect stays a Known gap (G1).

## Success criteria

- SC1: After S4 `doctor --json` reports exactly 6 routes, one per hook kind, all `ready`, and `ok` is true.
- SC2: `spawn.log` holds 0 lines after S1 to S4, and the refused runs of S3, S8 and S11 add 0 lines.
- SC3: S5 to S10 each give the exit code and the report, file or plan state that their Expect names: a tag that removes every finding (S5), findings on line 2 only of the extracted file (S6), a score of 4 and a `below-min` gate reason (S7), the reporter line with the option value (S8), the uppercase fix (S9) and a recipe file that `--apply` writes and `--remove` deletes (S10).
- SC4: Every refusal (S3, S8, S10, S11) exits 2 with the code that its Expect names.
- SC5: Every candidate call that starts no plugin runs under `"$DENY"`, and every refusal of S3, S8, S10 and S11 is among them.

## Known gaps

- G1: S12 needs the validation plugins from bead slopvac-8l4.23.169, one per hook kind, which are not published yet. Their manifests decide the routes and the expected output. Unconfirmed.
- G2: The review provider (`[review] provider`) and binary extractor (`[formats]`) routes are covered by J10 and J13, not here. Out of scope.
- G3: A plugin installed from an OCI, archive or git source, with a signature and a pinned key, is not covered: the steps add `hk` by path only. J08 covers pins. Unconfirmed.
- G4: Data plugin trust (a data plugin's data loads only after `plugins trust`) and `SLOPVAC_TRUST` in CI are not covered. Unconfirmed.
- G5: The fixer limits (`fix-plugin-budget`, `plugin-output-invalid`), protected paths (`fix-plugin-protected`), overlapping edits and `--diff` are not covered. Unconfirmed.
- G6: The recipe path policy (`--allow-path`) and `--remove` of a file edited after `--apply` are not covered. Unconfirmed.
- G7: A `[hooks]` route of a kind that slopvac does not call (`config-hook-unsupported`) cannot be built: every hook kind of the manifest in 3.0 is wired. Unconfirmed.
- G8: A plugin that declares `network = true` (`offline-refused`) is not covered. Unconfirmed.
- G9: The runs of S5 to S10 that start the plugin do not run under `"$DENY"` (JV-0014). Their only guard against the network is the candidate's own offline mode, so no step confirms that a hook run opens no connection. Unconfirmed.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
