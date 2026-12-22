---
id: J17
title: Generate the rules reference
version: 1
status: draft
last_reviewed: 2026-12-13
actors: [cli-user]
surfaces: [reference]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory, docs/reference/cli.md, docs/contract/policies.md, docs/reference/rules.md]
---

## Goal

A user generates the rules reference and checks a committed copy against it. Done means `slopvac reference` prints the same page every time, with one entry for each rule that `slopvac rules --json` lists, `--write` writes it to the named file and nothing else, and `--check` exits 1 with `reference-stale` when the file is missing or differs and exits 0 when it is current.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test. The steps use `$SLOPVAC` and `$VENV` from that recipe. The command reads no network.
- P2: `JLIB` holds the absolute path of `docs/journeys/lib/sv.sh`, and `REPO` holds the absolute path of the checkout under test, whose `docs/reference/rules.md` is the committed copy that S5 checks. The block below makes the working directory `$JROOT/work/j17` and the capture directory `$JROOT/work/c17`, which sits outside it. `snap` prints the path and SHA-256 of every file, every link with its target and every directory under the working directory, so a file that slopvac writes there shows in a snapshot.

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
J="$JROOT/work/j17"; rm -rf "$J"; mkdir -p "$J"
C="$JROOT/work/c17"; rm -rf "$C"; mkdir -p "$C"
snap() {
  find . -type f -exec shasum -a 256 {} + > "$JROOT/work/t-J17-1.txt"
  sort -k2 < "$JROOT/work/t-J17-1.txt"
  find . -type l -exec sh -c 'for l; do echo "link $l -> $(readlink "$l")"; done' sh {} + > "$JROOT/work/t-J17-1.txt"
  sort < "$JROOT/work/t-J17-1.txt"
  find . -type d > "$JROOT/work/t-J17-1.txt"
  sort < "$JROOT/work/t-J17-1.txt"
}
```

- P3: Step state: shared. All steps of this journey run in one session, in the order of the step list, after the setup blocks of the preconditions. A step reads what the setup blocks and earlier steps created, so a step run alone in a new session can fail or give a wrong result. To re-check one step, run the journey again from S1.

## Steps

### S1 — Print the reference {#S1}

- **Do:** run `slopvac reference` twice with no option. Then compare the rule headings of each section of the page with the rules that `slopvac rules --json` lists, by kind and by category, and compare the totals that the page states with counts derived from the list.

```sh
. "$JLIB"
cd "$JROOT/work/j17"
snap > "$C/s0.txt"
sv_run "print" "$C/ref1.txt" "$SLOPVAC" reference
snap > "$C/s1.txt"
cmp "$C/s0.txt" "$C/s1.txt"
sv_run "print again" "$C/ref2.txt" "$SLOPVAC" reference
snap > "$C/s2.txt"
cmp "$C/s1.txt" "$C/s2.txt"
cmp "$C/ref1.txt" "$C/ref2.txt"
echo "same bytes, no file written"
sv_run "rules json" "$C/rules.json" "$SLOPVAC" rules --json
PYTHONDONTWRITEBYTECODE=1 "$VENV/bin/python" -c '
import json, re, sys
page = open(sys.argv[1]).read()
rules = json.load(open(sys.argv[2]))["rules"]
checked_at, judged_at = page.index("\n## Checked rules\n"), page.index("\n## Judgement rules\n")
assert checked_at < judged_at
sections = {"checked": page[checked_at:judged_at], "judgement": page[judged_at:]}
want = {"checked": {}, "judgement": {}}
for r in rules:
    want["judgement" if r["kind"] == "judgement" else "checked"][r["id"]] = r["category"]
for name, text in sections.items():
    got, category = {}, None
    for line in text.splitlines():
        head = re.match(r"^### .*\(`([^`]+)`\)$", line)
        if head:
            category = head.group(1)
        rule = re.match(r"^#### `([^`]+)`$", line)
        if rule:
            assert rule.group(1) not in got, "duplicate heading " + rule.group(1)
            got[rule.group(1)] = category.split(":", 1)[1]
    assert got == want[name], (name, sorted(set(got.items()) ^ set(want[name].items()))[:5])
checked, judged = len(want["checked"]), len(want["judgement"])
cats = len(set(want["checked"].values()))
stated = re.search(r"\*\*(\d+) checked rules?\*\* in \*\*(\d+) categor(?:y|ies)\*\*, and \*\*(\d+) judgement rules?\*\*", page)
assert stated and tuple(map(int, stated.groups())) == (checked, cats, judged), (stated and stated.groups(), checked, cats, judged)
print("derived", checked, cats, judged)
print("each section lists the rules of its kind under their categories; page totals match")
' "$C/ref1.txt" "$C/rules.json"
ls -A
```

- **Expect:** both runs print `exit=0`. `same bytes, no file written` prints. `rules json exit=0` prints, then `derived` with three counts that the step computes from the rule list: checked rules, categories that hold a checked rule and judgement rules. Then `each section lists the rules of its kind under their categories; page totals match` prints: the headings of `## Checked rules` are exactly the ids of the non-judgement rules, each under the category that the list gives it, the headings of `## Judgement rules` are exactly the ids of the judgement rules, no id has two headings, and the three totals that the page states equal the derived counts. `ls -A` prints nothing.
- **Expect (negative):** the command writes no file by itself: the snapshot of the working directory before the first run equals the snapshots after each run, and standard output carries the page. The step pins no title, no inventory size and no wording of the page: a new rule changes the counts on both sides of the comparison.
- **Trace:** `docs/reference/cli.md` (`slopvac reference`: generate or check the rules reference; without `--write` the page goes to standard output), `docs/reference/rules.md` (the generated header states the checked, category and judgement totals), `crates/slopvac/src/reference.rs` (the page lists checked and judgement rules by category), `docs/reference/cli.md` (`slopvac rules`: `--json`).

### S2 — Write the reference to a file {#S2}

- **Do:** run `slopvac reference --write ref.md`, and compare the file with the printed page. Then name a directory and a symbolic link as the target.

```sh
. "$JLIB"
cd "$JROOT/work/j17"
snap > "$C/a0.txt"
sv_run "write" "$C/w.txt" "$SLOPVAC" reference --write ref.md
cmp ref.md "$C/ref1.txt"
echo "file equals the printed page"
snap > "$C/a1.txt"
mkdir adir
snap > "$C/a2.txt"
sv_run "write dir" "$C/w.txt" "$SLOPVAC" reference --write adir
grep -o 'error\[output-failed\]' "$C/w.txt"
snap > "$C/a3.txt"
cmp "$C/a2.txt" "$C/a3.txt"
echo "write dir changed nothing"
printf 'keep\n' > target.txt
ln -s target.txt link.md
snap > "$C/a4.txt"
sv_run "write link" "$C/w.txt" "$SLOPVAC" reference --write link.md
grep -o 'error\[output-failed\]' "$C/w.txt"
snap > "$C/a5.txt"
cmp "$C/a4.txt" "$C/a5.txt"
echo "write link changed nothing"
cat target.txt
```

- **Expect:** `write exit=0` prints, then `file equals the printed page`. `write dir exit=2` prints, then `error[output-failed]` and `write dir changed nothing`. `write link exit=2` prints, then `error[output-failed]`, `write link changed nothing` and `keep`: the target of the link keeps its text.
- **Expect (negative):** each refused write leaves the snapshot of the working directory, with its paths, hashes, links and directories, as it was before the run.
- **Trace:** `docs/reference/cli.md` (`--write`: write the reference to this file instead of standard output), `docs/contract/policies.md` (reference: below the working directory `--write` refuses a link at the file; a refused write exits 2 with `output-failed` and leaves the target unchanged).

### S3 — Check a current file {#S3}

- **Do:** run `slopvac reference --write ref.md --check`, and then `--check` alone.

```sh
. "$JLIB"
cd "$JROOT/work/j17"
snap > "$C/b0.txt"
sv_run "check current" "$C/c.txt" "$SLOPVAC" reference --write ref.md --check
snap > "$C/b1.txt"
cmp "$C/b0.txt" "$C/b1.txt"
echo "check current changed nothing"
sv_run "check alone" "$C/c.txt" "$SLOPVAC" reference --check
grep -o 'error\[usage\]' "$C/c.txt"
snap > "$C/b2.txt"
cmp "$C/b1.txt" "$C/b2.txt"
echo "check alone changed nothing"
```

- **Expect:** `check current exit=0` prints, then `check current changed nothing`. `check alone exit=2` prints, then `error[usage]` and `check alone changed nothing`: `--check` needs `--write` to name the file.
- **Expect (negative):** neither `--check` run changes any path or hash under the working directory.
- **Trace:** `docs/reference/cli.md` (`--check`: compare the `--write` file with the reference), `docs/contract/policies.md` (usage: slopvac refuses a combination of options).

### S4 — Check a missing or changed file {#S4}

- **Do:** run `--check` on a file that does not exist, on a copy with one added line and on a file that slopvac cannot read. Then write the file again and check it.

```sh
. "$JLIB"
cd "$JROOT/work/j17"
snap > "$C/d0.txt"
sv_run "check missing" "$C/c.txt" "$SLOPVAC" reference --write none.md --check
grep -o 'error\[reference-stale\]' "$C/c.txt"
snap > "$C/d1.txt"
cmp "$C/d0.txt" "$C/d1.txt"
echo "no file created"
cp ref.md stale.md
printf 'more\n' >> stale.md
snap > "$C/d2.txt"
sv_run "check stale" "$C/c.txt" "$SLOPVAC" reference --write stale.md --check
grep -o 'error\[reference-stale\]' "$C/c.txt"
snap > "$C/d3.txt"
cmp "$C/d2.txt" "$C/d3.txt"
echo "stale file unchanged"
printf 'x' > unread.md
snap > "$C/d4.txt"
chmod 000 unread.md
sv_run "check unreadable" "$C/c.txt" "$SLOPVAC" reference --write unread.md --check
chmod 600 unread.md
grep -o 'error\[input-unreadable\]' "$C/c.txt"
snap > "$C/d5.txt"
cmp "$C/d4.txt" "$C/d5.txt"
echo "unreadable file unchanged"
sv_run "write again" "$C/w.txt" "$SLOPVAC" reference --write stale.md
snap > "$C/d6.txt"
sv_run "check again" "$C/c.txt" "$SLOPVAC" reference --write stale.md --check
snap > "$C/d7.txt"
cmp "$C/d6.txt" "$C/d7.txt"
echo "check again changed nothing"
```

- **Expect:** `check missing exit=1` prints, then `error[reference-stale]` and `no file created`: the snapshot equals the one before the run. `check stale exit=1` prints, then `error[reference-stale]` and `stale file unchanged`. `check unreadable exit=2` prints, then `error[input-unreadable]` and `unreadable file unchanged`. `write again exit=0` and `check again exit=0` print, then `check again changed nothing`.
- **Expect (negative):** no `--check` run creates or changes a path or hash, as the snapshots before and after each run show.
- **Trace:** `docs/contract/policies.md` (`slopvac reference --check` exits 1 with `reference-stale` when the file is missing or differs, compared byte for byte; the message names the file and the first line that differs; a file that slopvac cannot read makes the command exit 2).

### S5 — Check the committed reference of the checkout {#S5}

- **Do:** check that `docs/reference/rules.md` of the checkout is byte-identical to a copy in the sibling scratch directory `$JROOT/work/j17-ext`, which sits outside the `j17` tree. Take a content snapshot (path and SHA-256) of that directory, run `--check` on the copy, and take the snapshot again. The candidate never receives the checkout file.

```sh
. "$JLIB"
cd "$JROOT/work/j17"
X="$JROOT/work/j17-ext"; rm -rf "$X"; mkdir -p "$X"
cp "$REPO/docs/reference/rules.md" "$X/rules.md"
cmp "$REPO/docs/reference/rules.md" "$X/rules.md"
echo "copy equals the committed file"
xsnap() { (cd "$X" && find . -type f -exec shasum -a 256 {} + > "$C/x.tmp" && sort -k2 < "$C/x.tmp"); }
xsnap > "$C/e0.txt"
test -s "$C/e0.txt"
sv_run "check committed" "$C/c.txt" "$SLOPVAC" reference --write "$X/rules.md" --check
xsnap > "$C/e1.txt"
cmp "$C/e0.txt" "$C/e1.txt"
echo "committed copy unchanged"
```

- **Expect:** `copy equals the committed file` prints. `check committed exit=0` prints, then `committed copy unchanged`: the candidate generates the committed page byte for byte, for a file outside the working directory too.
- **Expect (negative):** the run does not write the copy: the snapshot after the run equals the one before, in every path and hash. The checkout file never reaches the candidate.
- **Trace:** `docs/reference/rules.md` (its header: "Generated by `slopvac reference`. Do not edit: run `slopvac reference --write <path>`").

### S6 — Follow and refuse links by where the path lies {#S6}

- **Do:** below the working directory, write through a directory link. Outside it, write through a directory link, and write to a link at the file. Then check a path that passes through a directory that does not exist and then `..` back to the current `ref.md`.

```sh
. "$JLIB"
cd "$JROOT/work/j17"
Y="$JROOT/work/j17-out"; rm -rf "$Y" "$JROOT/work/j17-outlink"; mkdir -p "$Y"
ln -s "$Y" "$JROOT/work/j17-outlink"
mkdir real
ln -s real ldir
snap > "$C/f0.txt"
sv_run "write below link" "$C/w.txt" "$SLOPVAC" reference --write ldir/r.md
grep -o 'error\[output-failed\]' "$C/w.txt"
snap > "$C/f1.txt"
cmp "$C/f0.txt" "$C/f1.txt"
echo "write below link changed nothing"
sv_run "write outside via link" "$C/w.txt" "$SLOPVAC" reference --write "$JROOT/work/j17-outlink/r.md"
cmp "$Y/r.md" "$C/ref1.txt"
echo "outside file equals the printed page"
printf 'keep\n' > "$Y/target.txt"
ln -s target.txt "$Y/flink.md"
sv_run "write outside file link" "$C/w.txt" "$SLOPVAC" reference --write "$Y/flink.md"
grep -o 'error\[output-failed\]' "$C/w.txt"
cat "$Y/target.txt"
snap > "$C/f2.txt"
sv_run "check missing dir" "$C/c.txt" "$SLOPVAC" reference --write nodir/../ref.md --check
grep -o 'error\[reference-stale\]' "$C/c.txt"
snap > "$C/f3.txt"
cmp "$C/f2.txt" "$C/f3.txt"
echo "check missing dir changed nothing"
```

- **Expect:** `write below link exit=2` prints, then `error[output-failed]` and `write below link changed nothing`. `write outside via link exit=0` prints, then `outside file equals the printed page`. `write outside file link exit=2` prints, then `error[output-failed]` and `keep`. `check missing dir exit=1` prints, then `error[reference-stale]` and `check missing dir changed nothing`, although `ref.md` is current.
- **Expect (negative):** no refused write creates `real/r.md` or changes `target.txt`, and the `--check` run creates no `nodir` directory.
- **Trace:** `docs/contract/policies.md` (a written path refuses a link in any directory and at the file below the working directory; outside it, it follows links in the directories and refuses only a link at the file; a path through a directory that does not exist names no file for `--check`, which reports it as stale at line 1 and exits 1).

## Success criteria

- SC1: S1 prints the same page in 2 runs (0 differing bytes), whose rule headings equal the ids of `rules --json`, partitioned by kind and category, and whose stated totals equal the counts derived from that list.
- SC2: S2 writes 1 file equal to the printed page and refuses 2 targets (a directory and a link) with exit 2.
- SC3: S3 and S4 give exit 0 for 2 current files and exit 1 with `reference-stale` for 2 missing or changed files, and no `--check` run changes a file.
- SC4: S5 exits 0 for the committed `docs/reference/rules.md`.
- SC5: S6 refuses 2 writes through links with exit 2, writes 1 file outside the working directory through a directory link, and reports 1 path through a missing directory as stale with exit 1.

## Known gaps

- G1: S5 holds only while the committed page and the candidate come from the same rule set. A later rule change on main makes it fail for a reason that is not a defect. A maintainer has not confirmed this gap.
- G2: No step covers spelling the working directory in another case on a case-insensitive file system, or a `..` after a link. A maintainer has not confirmed this gap.
- G3: The messages of `--write` and `--check` (the file written, the first line that differs, `<external>/<file name>` for a path outside the working directory) are text, so no step asserts on them. The steps read the exit codes, the error codes and the files. A maintainer has not confirmed this gap.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
