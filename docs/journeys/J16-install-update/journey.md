---
id: J16
title: Install, update and extend the shell
version: 5
status: draft
last_reviewed: 2026-12-13
actors: [cli-user]
surfaces: [install, completions, man, self-update]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory, README.md, docs/release/candidates.md, docs/release/distribution.md, docs/reference/cli.md, docs/contract/policies.md]
---

## Goal

A user installs the released stable slopvac with `uvx`, `uv tool install` and `pip install`, adds shell completions and man pages, and tries to update it. No install command takes a prerelease flag. Done means each of these three routes runs a binary that prints the released version, and the signed archive of the release and its wheel on PyPI verify against the release key. Every completion script and man page the CLI prints is well formed. `slopvac self update` on a wheel install refuses with `self-update-unmanaged` and leaves the binary unchanged.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the release under test. The steps use `$SLOPVAC`, `$VENV`, `$SLOPVAC_VERSION`, `$SLOPVAC_SEMVER` and `$SLOPVAC_TAG` from that recipe, and the network for PyPI.
- P2: `JLIB` holds the absolute path of `docs/journeys/lib/sv.sh`, and `REPO` holds the absolute path of the checkout under test, which holds `keys/slopvac-release.pub`. The block below keeps every tool directory, cache and Python install directory of uv and pip inside `$JROOT`, and unsets every inherited `PIP_*` variable before it sets the pip values (the recipe already unsets every `UV_*` variable). No route therefore touches `~/.local`, `~/.cargo` or the real uv tool directory. `WANT` is the version line that the release under test prints: `slopvac $SLOPVAC_SEMVER`. `render PAGE` renders a man page as text with `mandoc`, or with `groff -man` when `mandoc` is not installed. S4 and S4a need `minisign` on `PATH`.

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
export UV_CACHE_DIR="$JROOT/uv-cache" UV_TOOL_DIR="$JROOT/uv-tools" UV_TOOL_BIN_DIR="$JROOT/uv-bin"
export UV_PYTHON_INSTALL_DIR="$JROOT/uv-python" UV_NO_CONFIG=1 UV_PYTHON_DOWNLOADS=never
for name in $(env | sed -n 's/^\(PIP_[A-Z0-9_]*\)=.*/\1/p'); do unset "$name"; done
export PIP_CONFIG_FILE=/dev/null PIP_CACHE_DIR="$JROOT/pip-cache" PIP_DISABLE_PIP_VERSION_CHECK=1
J="$JROOT/work/j16"; rm -rf "$J"; mkdir -p "$J"
OUT="$J/out.txt"
WANT="slopvac $SLOPVAC_SEMVER"
SPEC="slopvac${SLOPVAC_PIN:+==$SLOPVAC_PIN}"
render() { if command -v mandoc > /dev/null 2>&1; then mandoc -Tascii "$1"; else groff -man -Tascii "$1"; fi; }
```

- P3: Step state: shared. All steps of this journey run in one session, in the order of the step list, after the setup blocks of the preconditions. A step reads what the setup blocks and earlier steps created, so a step run alone in a new session can fail or give a wrong result. To re-check one step, run the journey again from S1.
- P4: Version selection belongs to the harness, not to the user procedure. Release validation sets `SLOPVAC_VERSION` before the recipe runs (`docs/journeys/README.md`, Run parameters). A run that verifies a candidate also sets `export SLOPVAC_PIN="$SLOPVAC_VERSION"` before the block of P2, so that S1, S2 and S3 run the version under test. A run that verifies a stable release leaves `SLOPVAC_PIN` unset, and S1, S2 and S3 run the README commands as written.

## Steps

### S1 -- Run slopvac with uvx {#S1}

- **Do:** run `uvx slopvac --version`, as the README says, with PyPI as the only index. The command takes no prerelease flag, and `$SPEC` is `slopvac` unless the harness pins the version under test (P4).

```sh
. "$JLIB"
cd "$JROOT/work/j16"
sv_run "uvx" "$OUT" uvx --no-config --default-index https://pypi.org/simple --python "$VENV/bin/python" --from "$SPEC" slopvac --version
test "$sv_rc" -eq 0
L="$(tail -1 "$OUT")"
echo "$L"
if test "$L" = "$WANT"; then echo "version line matches the release under test"; else echo "mismatch: uvx prints $L, the release under test prints $WANT"; fi
```

- **Expect:** `uvx exit=0` prints, then the version line (`slopvac $SLOPVAC_SEMVER`) and `version line matches the release under test`. When uvx runs another version, the step prints `mismatch: uvx prints ...` instead, and the run records that mismatch: it is a result, not a pass of S1.
- **Expect (negative):** the version line is not a 2.x line (`slopvac, version 2.x`).
- **Trace:** `README.md` (Install: `uvx slopvac`).

### S2 -- Install with uv tool install {#S2}

- **Do:** run `uv tool install slopvac`, as the README says, with the tool directory and the executable directory in scratch, and run the installed executable. The command takes no prerelease flag. `$SPEC` is `slopvac` unless the harness of a release-verification run pins the version under test (P4).

```sh
. "$JLIB"
cd "$JROOT/work/j16"
sv_run "uv tool" "$OUT" uv tool install --no-config --default-index https://pypi.org/simple --python "$VENV/bin/python" "$SPEC"
test "$sv_rc" -eq 0
ls "$UV_TOOL_BIN_DIR"
V="$("$UV_TOOL_DIR/slopvac/bin/python" -c 'import importlib.metadata as m; print(m.version("slopvac"))')"
echo "$V"
if test "$V" = "$SLOPVAC_VERSION"; then echo "metadata matches the release under test"; else echo "mismatch: the install is $V, the release under test is $SLOPVAC_VERSION"; fi
L="$("$UV_TOOL_BIN_DIR/slopvac" --version)"
echo "$L"
if test "$L" = "$WANT"; then echo "version line matches the release under test"; else echo "mismatch: the executable prints $L, the release under test prints $WANT"; fi
```

- **Expect:** `uv tool exit=0` prints, then `slopvac` for the directory listing, the wheel version `$SLOPVAC_VERSION` from the metadata of the tool environment and `metadata matches the release under test`, then the version line and `version line matches the release under test`. When the install is another version, the step prints `mismatch: the install is ...` instead, and the run records that mismatch: it is a result, not a pass of S2.
- **Expect (negative):** the executable sits in the scratch directory `$UV_TOOL_BIN_DIR`, and the run installs nothing outside `$JROOT`.
- **Trace:** `README.md` (Install: `uv tool install slopvac`).

### S3 -- Install with pip install {#S3}

- **Do:** create a venv in scratch, run `pip install slopvac` there, as the README says, with PyPI as the only index, and run the installed executable. The command takes no `--pre` flag, and `$SPEC` is set as in S2.

```sh
. "$JLIB"
cd "$JROOT/work/j16"
python3 -m venv "$J/pipvenv"
sv_run "pip" "$OUT" "$J/pipvenv/bin/pip" install --only-binary :all: --no-cache-dir --index-url https://pypi.org/simple "$SPEC"
test "$sv_rc" -eq 0
V="$("$J/pipvenv/bin/python" -c 'import importlib.metadata as m; print(m.version("slopvac"))')"
echo "$V"
if test "$V" = "$SLOPVAC_VERSION"; then echo "metadata matches the release under test"; else echo "mismatch: the install is $V, the release under test is $SLOPVAC_VERSION"; fi
L="$("$J/pipvenv/bin/slopvac" --version)"
echo "$L"
if test "$L" = "$WANT"; then echo "version line matches the release under test"; else echo "mismatch: the executable prints $L, the release under test prints $WANT"; fi
```

- **Expect:** `pip exit=0` prints, then the wheel version `$SLOPVAC_VERSION` from the metadata of the venv and `metadata matches the release under test`, then the version line and `version line matches the release under test`. When the install is another version, the step prints `mismatch: the install is ...` instead, and the run records that mismatch: it is a result, not a pass of S3.
- **Expect (negative):** pip builds nothing from source (`--only-binary :all:` accepts a wheel only).
- **Trace:** `README.md` (Install: `pip install slopvac`).

### S4 -- Verify the release archives and their signatures {#S4}

- **Do:** check that `minisign` is installed. Download the macOS arm64 archive of the release under test and its `.minisig` file from its GitHub release into scratch, and verify them with `minisign -Vm <archive> -p keys/slopvac-release.pub`. Then flip one byte in a scratch copy of the archive and verify the copy against the same signature. The step stops with `needs:` when `minisign` is missing, and it fails when the archive does not answer 200.

```sh
. "$JLIB"
cd "$JROOT/work/j16"
s4=pass
if ! command -v minisign > /dev/null 2>&1; then echo "needs: minisign is not installed"; s4=environment; fi
BASE="https://github.com/slopvac/slopvac/releases/download/$SLOPVAC_TAG"
ARCHIVE=slopvac-aarch64-apple-darwin.tar.gz
if test "$s4" = pass; then
  crc=0
  code="$(curl -s --connect-timeout 15 --max-time 60 -o /dev/null -w '%{http_code}' -I -L "$BASE/$ARCHIVE")" || crc=$?
  if test "$crc" -ne 0; then
    echo "fail: transport error curl exit $crc"; code=000; s4=fail
  else
    echo "archive http $code"
    if test "$code" != 200; then echo "fail: JV-0013 archive http $code"; s4=fail; fi
  fi
fi
if test "$s4" = pass; then
  curl -sSL --connect-timeout 15 --max-time 60 -o "$ARCHIVE" "$BASE/$ARCHIVE" || { echo "fail: archive download"; s4=fail; }
  curl -sSL --connect-timeout 15 --max-time 60 -o "$ARCHIVE.minisig" "$BASE/$ARCHIVE.minisig" || { echo "fail: signature download"; s4=fail; }
  curl -sSL --connect-timeout 15 --max-time 60 -o "$ARCHIVE.sha256" "$BASE/$ARCHIVE.sha256" || { echo "fail: checksum download"; s4=fail; }
  curl -sSL --connect-timeout 15 --max-time 60 -o "$ARCHIVE.sha256.minisig" "$BASE/$ARCHIVE.sha256.minisig" || { echo "fail: checksum signature download"; s4=fail; }
fi
if test "$s4" = pass; then
  sv_run "minisign checksum" "$OUT" minisign -Vm "$ARCHIVE.sha256" -p "$REPO/keys/slopvac-release.pub"
  test "$sv_rc" -eq 0 || { echo "fail: the checksum file did not verify"; s4=fail; }
  sv_run "checksum" "$OUT" shasum -a 256 -c "$ARCHIVE.sha256"
  test "$sv_rc" -eq 0 || { echo "fail: the archive does not match its checksum"; s4=fail; }
fi
if test "$s4" = pass; then
  sv_run "minisign" "$OUT" minisign -Vm "$ARCHIVE" -p "$REPO/keys/slopvac-release.pub"
  TRUSTED="$(sed -n 's/^trusted comment: //p' "$ARCHIVE.minisig")"
  echo "trusted comment field: $TRUSTED"
  if test "$sv_rc" -eq 0 && test "$TRUSTED" = "slopvac-release file:$ARCHIVE version:$SLOPVAC_SEMVER"; then
    echo "verifier accepted; signed comment names the archive and the release"
  else
    echo "fail: the verifier refused or the signed comment is wrong"; s4=fail
  fi
fi
if test "$s4" = pass; then
  "$VENV/bin/python" -c '
import sys
data = bytearray(open(sys.argv[1], "rb").read())
data[len(data) // 2] ^= 1
open(sys.argv[2], "wb").write(data)
' "$ARCHIVE" tampered.tar.gz
  cmp -l "$ARCHIVE" tampered.tar.gz > "$J/cmp.txt" || test "$?" -eq 1
  test "$(wc -l < "$J/cmp.txt" | tr -d ' ')" = 1
  sv_run "minisign tampered" "$OUT" minisign -Vm tampered.tar.gz -x "$ARCHIVE.minisig" -p "$REPO/keys/slopvac-release.pub"
  tampered_rc=$sv_rc
  sv_run "minisign original" "$OUT" minisign -Vm "$ARCHIVE" -x "$ARCHIVE.minisig" -p "$REPO/keys/slopvac-release.pub"
  if test "$tampered_rc" -ne 0 && test "$sv_rc" -eq 0; then echo "one flipped byte is the only difference and the verifier refused it"; else echo "fail: the tampered archive verified, or the original did not"; s4=fail; fi
fi
echo "S4 result: $s4"
```

- **Expect:** `archive http 200` prints, then `minisign checksum exit=0` and `checksum exit=0`: the signed `.sha256` file names the hash of the archive. Then `minisign exit=0` and the `trusted comment` field of the `.minisig` file, `slopvac-release file:slopvac-aarch64-apple-darwin.tar.gz version:$SLOPVAC_SEMVER`, then `verifier accepted; signed comment names the archive and the release`. The step reads the verifier's exit status and the signed field, and no sentence of the verifier. `minisign tampered exit=` prints a non-zero number and `minisign original exit=0` prints, then `one flipped byte is the only difference and the verifier refused it`. The last line is `S4 result: pass`. The step never ends the session: a missing `minisign` prints `needs: minisign is not installed` and `S4 result: environment`, and an archive that does not answer 200 prints `fail: JV-0013 archive http <code>` and `S4 result: fail`. A transport error of curl (every transfer has a 15 second connect limit and a 60 second limit) prints `fail: transport error curl exit <n>` and `S4 result: fail`, so a missing asset and a transport failure stay apart. S4a to S8 then still run in the same session.
- **Expect (negative):** the changed archive does not verify (`docs/release/distribution.md`, Signatures), and the step downloads nothing outside the scratch directory.
- **Trace:** `README.md` (Install: release archives on the GitHub releases page), `docs/release/distribution.md` (What a release contains; Signatures: the verify command and the trusted comment).

### S4a -- Verify the PyPI wheel against its release signature {#S4a}

- **Do:** download the Linux x86_64 wheel of the release under test from PyPI, and its `.minisig` file from the GitHub release. Verify the wheel with `minisign -Vm <wheel> -p keys/slopvac-release.pub`. The step stops with `needs:` when `minisign` is missing.

```sh
. "$JLIB"
cd "$JROOT/work/j16"
s4a=pass
if ! command -v minisign > /dev/null 2>&1; then echo "needs: minisign is not installed"; s4a=environment; fi
BASE="https://github.com/slopvac/slopvac/releases/download/$SLOPVAC_TAG"
WHEEL="slopvac-$SLOPVAC_VERSION-py3-none-manylinux2014_x86_64.manylinux_2_17_x86_64.whl"
if test "$s4a" = pass; then
  curl -sSfL --connect-timeout 15 --max-time 60 -o pypi.json "https://pypi.org/pypi/slopvac/$SLOPVAC_VERSION/json" || { echo "fail: PyPI metadata download"; s4a=fail; }
fi
if test "$s4a" = pass; then
  URL="$("$VENV/bin/python" -c 'import json, sys; print(*[u["url"] for u in json.load(open("pypi.json"))["urls"] if u["filename"] == sys.argv[1]])' "$WHEEL")"
  curl -sSfL --connect-timeout 15 --max-time 120 -o "$WHEEL" "$URL" || { echo "fail: wheel download"; s4a=fail; }
  curl -sSfL --connect-timeout 15 --max-time 60 -o "$WHEEL.minisig" "$BASE/$WHEEL.minisig" || { echo "fail: wheel signature download"; s4a=fail; }
fi
if test "$s4a" = pass; then
  sv_run "minisign wheel" "$OUT" minisign -Vm "$WHEEL" -p "$REPO/keys/slopvac-release.pub"
  TRUSTED="$(sed -n 's/^trusted comment: //p' "$WHEEL.minisig")"
  if test "$sv_rc" -eq 0 && test "$TRUSTED" = "slopvac-release file:$WHEEL version:$SLOPVAC_SEMVER"; then
    echo "PyPI wheel verified against the release signature"
  else
    echo "fail: the verifier refused or the signed comment is wrong"; s4a=fail
  fi
fi
echo "S4a result: $s4a"
```

- **Expect:** `minisign wheel exit=0` prints, then `PyPI wheel verified against the release signature` and `S4a result: pass`. A missing `minisign` prints `needs: minisign is not installed` and `S4a result: environment`, and the session goes on.
- **Expect (negative):** the step installs nothing and downloads nothing outside the scratch directory.
- **Trace:** `docs/release/distribution.md` (Signatures: a stable release has no wheels on GitHub, and the `.minisig` files of its wheels are release assets).

### S5 -- Print completion scripts {#S5}

- **Do:** print the completion script for each of the five shells, check each one with its own shell's parser where that shell is installed, and ask for a sixth shell and for none.

```sh
. "$JLIB"
mkdir -p "$JROOT/work/j16/s5"
cd "$JROOT/work/j16/s5"
for s in bash elvish fish powershell zsh; do
  sv_run "$s" "$OUT" "$SLOPVAC" completions "$s"
  test "$sv_rc" -eq 0
  grep -q 'slopvac' "$OUT"
  echo "names slopvac"
  cp "$OUT" "c.$s"
done
bash -n c.bash
echo "bash parses"
zsh -n c.zsh
echo "zsh parses"
fish --no-execute c.fish
echo "fish parses"
pwsh -NoProfile -Command '$e = $null; $t = $null; [void][System.Management.Automation.Language.Parser]::ParseFile("c.powershell", [ref]$t, [ref]$e); "powershell parse errors: " + $e.Count; if ($e.Count -ne 0) { exit 1 }'
sv_run "nushell" "$OUT" "$SLOPVAC" completions nushell
test "$sv_rc" -eq 2
grep -o 'error\[usage\]' "$OUT"
sv_run "no shell" "$OUT" "$SLOPVAC" completions
test "$sv_rc" -eq 2
grep -o 'error\[usage\]' "$OUT"
```

- **Expect:** each of the five runs prints `<shell> exit=0` and `names slopvac`. `bash parses`, `zsh parses` and `fish parses` print, and `powershell parse errors: 0` prints. `nushell exit=2` prints, then `error[usage]`. `no shell exit=2` prints, then `error[usage]`.
- **Expect (negative):** no run writes a file in the working directory except the copies that the step makes itself.
- **Trace:** `docs/reference/cli.md` (`slopvac completions`: print a shell completion script; `<SHELL>`), `docs/contract/policies.md` (`usage`).

### S6 -- Print the man page {#S6}

- **Do:** run `slopvac man` with no option and render the page.

```sh
. "$JLIB"
mkdir -p "$JROOT/work/j16/s6"
cd "$JROOT/work/j16/s6"
sv_run "man" "$OUT" "$SLOPVAC" man
test "$sv_rc" -eq 0
head -3 "$OUT" > "$JROOT/work/t-J16-1.txt"
grep -c '^\.TH slopvac 1 ' < "$JROOT/work/t-J16-1.txt"
render "$OUT" > rendered.txt
grep -q 'slopvac' rendered.txt
echo "page renders"
grep -q -i 'lint' rendered.txt
echo "page names lint"
ls -A
```

- **Expect:** `man exit=0` prints, then `1` for the `.TH` line (the main page of section 1), `page renders` and `page names lint`. `ls -A` prints only `rendered.txt`, the file that the step made, and no `.1` file.
- **Expect (negative):** no run without `--out-dir` writes a man page file.
- **Trace:** `docs/reference/cli.md` (`slopvac man`: `--out-dir`, "Default: print the main page").

### S7 -- Write one man page per command {#S7}

- **Do:** run `slopvac man --out-dir man`, check that each top-level command of `--help` and each subcommand of `plugins` has a page, and run it again.

```sh
. "$JLIB"
mkdir -p "$JROOT/work/j16/s7"
cd "$JROOT/work/j16/s7"
sv_run "man out" "$OUT" "$SLOPVAC" man --out-dir man
test "$sv_rc" -eq 0
test ! -s "$OUT"
echo "nothing printed"
ls man/slopvac.1
"$SLOPVAC" --help > "$JROOT/work/t-J16-1.txt"
sed -n '/^Commands:/,/^$/p' < "$JROOT/work/t-J16-1.txt" > "$JROOT/work/t-J16-2.txt"
awk 'NR > 1 && NF && $1 != "help" { print $1 }' < "$JROOT/work/t-J16-2.txt" > cmds.txt
n="$(wc -l < cmds.txt | tr -d ' ')"
echo "$n"
test "$n" -gt 0
while read -r c; do test -s "man/slopvac-$c.1" || { echo "missing $c"; exit 1; }; done < cmds.txt
"$SLOPVAC" plugins --help > "$JROOT/work/t-J16-1.txt"
sed -n '/^Commands:/,/^$/p' < "$JROOT/work/t-J16-1.txt" > "$JROOT/work/t-J16-2.txt"
awk 'NR > 1 && NF && $1 != "help" { print $1 }' < "$JROOT/work/t-J16-2.txt" > sub.txt
m="$(wc -l < sub.txt | tr -d ' ')"
echo "plugins subcommands: $m"
test "$m" -gt 0
while read -r c; do test -s "man/slopvac-plugins-$c.1" || { echo "missing plugins $c"; exit 1; }; done < sub.txt
test -s man/slopvac-self-update.1
echo "self update page"
render man/slopvac-lint.1 > "$JROOT/work/t-J16-1.txt"
col -b < "$JROOT/work/t-J16-1.txt" > "$JROOT/work/t-J16-2.txt"
grep -q -- '--min-score' "$JROOT/work/t-J16-2.txt"
echo "lint page names --min-score"
sv_run "man again" "$OUT" "$SLOPVAC" man --out-dir man
```

- **Expect:** `man out exit=0` prints, then `nothing printed`, `man/slopvac.1`, the count of top-level commands that `--help` lists (a positive number that the step derives from the help text and does not pin), `plugins subcommands:` with the count that `plugins --help` lists (also positive), no `missing` line, `self update page` and `lint page names --min-score`. `man again exit=0` prints: a second run overwrites the pages.
- **Expect (negative):** no `missing` line prints for any command or `plugins` subcommand.
- **Trace:** `docs/reference/cli.md` (`slopvac man --out-dir`: write one page per command into this directory).

### S8 -- Refuse to update a wheel install {#S8}

- **Do:** hash the binary, run `slopvac self update` on the venv install of the recipe and on the uv tool install of S2, run the venv one with `--offline` too, and hash the binaries again.

```sh
. "$JLIB"
cd "$JROOT/work/j16"
before="$(shasum -a 256 "$SLOPVAC" "$UV_TOOL_BIN_DIR/slopvac")"
sv_run "self update" "$OUT" "$SLOPVAC" self update
grep -o 'error\[[a-z-]*\]' "$OUT"
sv_run "self update uv tool" "$OUT" "$UV_TOOL_BIN_DIR/slopvac" self update
grep -o 'error\[[a-z-]*\]' "$OUT"
sv_run "self update offline" "$OUT" "$SLOPVAC" --offline self update
grep -o 'error\[[a-z-]*\]' "$OUT"
after="$(shasum -a 256 "$SLOPVAC" "$UV_TOOL_BIN_DIR/slopvac")"
test "$before" = "$after"
echo "binaries unchanged"
```

- **Expect:** `self update exit=2` prints, then `error[self-update-unmanaged]`. `self update uv tool exit=2` prints `error[self-update-unmanaged]`. `self update offline exit=2` prints `error[self-update-unmanaged]`: the check for an unmanaged install comes before the offline check and any network use. `binaries unchanged` prints.
- **Expect (negative):** no run installs a binary, and no run prints `offline-network-needed` or `update-prerelease-refused` for a wheel install.
- **Trace:** `docs/release/distribution.md` (the code table: `self-update-unmanaged`, "No cargo-dist install receipt lists the binary"; the order of the checks is fixed, an unmanaged install first, then offline mode; exit 2 leaves the installed binary unchanged), `docs/reference/cli.md` (`slopvac self update`).

### S9 -- Update a receipt-managed copy {#S9}

- **Do:** copy the candidate binary into a scratch install prefix (`bin/slopvac`) and write a cargo-dist install receipt by hand (`slopvac-receipt.json`, layout `cargo-home`) that names the prefix, so the copy counts as receipt-managed. No 3.0 channel writes this receipt, so this step writes one by hand to reach the replacement path of `self update`. Run `self update` with `--offline`; with the network; with `HTTPS_PROXY` set to a closed port; and with `SLOPVAC_CACHE_DIR` set to a value that is not valid UTF-8. Snapshot the installed binary before and after each run.

```sh
. "$JLIB"
cd "$JROOT/work/j16"
MG="$JROOT/work/j16/managed"; rm -rf "$MG"; mkdir -p "$MG/prefix/bin" "$XDG_CONFIG_HOME/slopvac"
cp -L "$SLOPVAC" "$MG/prefix/bin/slopvac"; chmod 755 "$MG/prefix/bin/slopvac"
printf '{"binaries":["slopvac"],"install_layout":"cargo-home","install_prefix":"%s","source":{"app_name":"slopvac","owner":"slopvac","name":"slopvac","release_type":"github"}}' "$MG/prefix" > "$XDG_CONFIG_HOME/slopvac/slopvac-receipt.json"
MB="$MG/prefix/bin/slopvac"
sum() { shasum -a 256 "$MB" | cut -d' ' -f1; }
S0="$(sum)"
sv_run "offline" "$OUT" "$MB" --offline self update
grep -o 'error\[[a-z-]*\]' "$OUT"
sv_run "current" "$OUT" env -u SLOPVAC_OFFLINE "$MB" self update
cat "$OUT"
sv_run "closed proxy" "$OUT" env -u SLOPVAC_OFFLINE HTTPS_PROXY=http://127.0.0.1:9 https_proxy=http://127.0.0.1:9 "$MB" self update
grep -o 'error\[[a-z-]*\]' "$OUT"
sv_run "bad cache" "$OUT" env -u SLOPVAC_OFFLINE SLOPVAC_CACHE_DIR="$(printf '/tmp/\377x')" "$MB" self update
grep -o 'error\[[a-z-]*\]: environment variable [A-Z_]* is not valid UTF-8' "$OUT"
test "$(sum)" = "$S0"
echo "binary unchanged"
ls -A "$MG/prefix/bin"
rm -f "$XDG_CONFIG_HOME/slopvac/slopvac-receipt.json"
```

- **Expect:** `offline exit=2` prints, then `error[offline-network-needed]`. `current exit=0` prints, then `slopvac $SLOPVAC_SEMVER is up to date.` with the version of the candidate: the newest stable release on GitHub (`v2.18.1` when this campaign ran) is not newer than the candidate. `closed proxy exit=2` prints, then `error[update-check-failed]`. `bad cache exit=2` prints, then `error[self-update-failed]: environment variable SLOPVAC_CACHE_DIR is not valid UTF-8`. Then `binary unchanged` and `slopvac` for the one file of `bin` print.
- **Expect (negative):** no run changes the installed binary: its SHA-256 is the same after all four, and no `slopvac.update.lock` or other file appears beside it.
- **Trace:** `docs/release/distribution.md` (the codes of `self update`: `offline-network-needed`, `update-check-failed`, `self-update-failed`; a latest release that is not newer reports up to date and exits 0).
- **Result in this campaign:** `update-prerelease-refused`, a successful update, `update-verification-failed`, `update-lock-unsafe`, `update-in-progress`, `update-interrupted` and a failed download need a stable release. The lookup and the downloads are pinned to `github.com` and `api.github.com` over HTTPS (`crates/slopvac-update/src/fetch.rs`), and `3.0.0rc10` has no override of the release source. No stable 3.x release exists, and a candidate is never the latest release.

### S10 -- Install a stable release with Homebrew {#S10}

- **Do:** ask GitHub for the latest release. When it is a stable 3.x release, fetch the metadata of that exact tag and of the candidate's tag. Look for `slopvac-installer.sh` in both asset lists, and check that the Homebrew formula of the tap names the stable tag.

```sh
. "$JLIB"
cd "$JROOT/work/j16"
api="https://api.github.com/repos/slopvac/slopvac/releases"
latest="$(curl -fsS --max-time 30 "$api/latest" | "$VENV/bin/python" -c 'import json,sys; print(json.load(sys.stdin)["tag_name"])')"
echo "latest $latest"
case "$latest" in
  v3.*)
    for tag in "$latest" "$SLOPVAC_TAG"; do
      curl -fsS --max-time 30 "$api/tags/$tag" | "$VENV/bin/python" -c '
import json, sys
release, tag = json.load(sys.stdin), sys.argv[1]
names = [asset["name"] for asset in release["assets"]]
assert release["tag_name"] == tag and names, "no release with assets for " + tag
print(tag, "assets", len(names), "installer", names.count("slopvac-installer.sh"))
' "$tag" || echo "$tag unverified"
    done
    if curl -fsS --max-time 30 -o slopvac.rb https://raw.githubusercontent.com/slopvac/homebrew-tap/main/Formula/slopvac.rb && grep -q -F "/releases/download/$latest/" slopvac.rb; then
      echo "formula names $latest"
    else
      echo "formula pending"
    fi
    ;;
  *) echo "needs: no stable 3.x release" ;;
esac
```

- **Expect:** on a campaign with a stable 3.x release, `latest v3.x.y` prints, then one line for `v3.x.y` and one for `$SLOPVAC_TAG`, each with a positive asset count and `installer 0`, then `formula names v3.x.y`. A tag that prints `unverified` fails the step: a missing release earns no credit for a missing asset. `formula pending` means that the tap does not serve that release yet, and the run records the formula as pending, not passed.
- **Expect (negative):** neither of the two releases lists a shell installer, and no route of this journey installs a candidate with Homebrew.
- **Trace:** `docs/release/distribution.md` (What a release contains: a Homebrew formula and no shell installer; the tap serves stable releases), `docs/release/candidates.md`.
- **Needs:** a stable 3.x release. Before 3.0.0 the line `needs: no stable 3.x release` prints, the step is blocked, not passed, and the run records the reason kind `candidate`. The Homebrew formula therefore has no run, and the replacement path of `self update` (S9) has no successful run either.

### S11 -- Load the Elvish completion script {#S11}

- **Do:** print the Elvish completion script, and load it in Elvish 0.21 or later with the editor namespace bound to a local variable (Elvish defines `edit:` only on a terminal). Ask the completer for the arguments of `slopvac lint`, and count the `--format` candidate.

```sh
. "$JLIB"
cd "$JROOT/work/j16"
command -v elvish > /dev/null
sv_run "completions elvish" "$JROOT/work/j16/c.elv" "$SLOPVAC" completions elvish
sed 's/edit:completion:arg-completer/arg-completer/g; s/edit:complex-candidate/complex-candidate/g' c.elv > c2.elv
if grep -q 'edit:' c2.elv; then echo "edit namespace left"; fi
cat > probe.elv <<'EOS'
var arg-completer = [&]
fn complex-candidate {|text &display="" &code-suffix="" &style=""| put $text }
eval (slurp < c2.elv)
echo (has-key $arg-completer slopvac)
var n = ($arg-completer[slopvac] slopvac lint "" | count)
echo (> $n 0)
$arg-completer[slopvac] slopvac lint "" | each {|c| echo $c }
EOS
sv_run "elvish" "$OUT" elvish probe.elv
head -2 "$OUT"
grep -c -x -e '--format' "$OUT"
```

- **Expect:** `completions elvish exit=0` prints, then `elvish exit=0` prints, then `$true`, `$true` and `1`: the script parses, registers the `slopvac` completer, and completes the options of `lint`, among them `--format` once.
- **Expect (negative):** the step does not print `edit namespace left`, and Elvish reports no compile error.
- **Trace:** `docs/reference/cli.md` (`slopvac completions`: elvish).
- **Result in this campaign:** runs with Elvish 0.21.0 from `dl.elv.sh` (SHA-256 checked) on `PATH`. A run on a host with no Elvish records the reason kind `environment`.

### S12 -- Compare the man pages with the whole command tree {#S12}

- **Do:** walk `--help` of every command recursively to list every declared command path, and compare that list with the pages that `slopvac man --out-dir` writes. The step derives both sets and pins no count.

```sh
. "$JLIB"
mkdir -p "$JROOT/work/j16/s12"
cd "$JROOT/work/j16/s12"
rm -rf man; "$SLOPVAC" man --out-dir man
"$VENV/bin/python" - "$SLOPVAC" > declared.txt <<'EOS'
import re, subprocess, sys
exe = sys.argv[1]
def walk(path):
    out = subprocess.run([exe, *path, "--help"], capture_output=True, text=True, check=True).stdout
    block = re.search(r"^Commands:\n(.*?)(?:\n\n|\Z)", out, re.S | re.M)
    names = []
    if block:
        for line in block.group(1).splitlines():
            m = re.match(r"  (\S+)", line)
            if m and m.group(1) != "help":
                names.append(m.group(1))
    print("-".join(["slopvac", *path]) + ".1")
    for n in names:
        walk([*path, n])
walk([])
EOS
sort declared.txt > declared.sorted
ls man | sort > written.sorted
cmp declared.sorted written.sorted
echo "pages match the declared commands"
wc -l < declared.sorted | tr -d ' ' > count.txt
test "$(cat count.txt)" -gt 1
echo "more than the top page"
```

- **Expect:** `pages match the declared commands` and `more than the top page` print and `cmp` prints nothing: the set of declared command paths (`slopvac`, each command, each nested command) equals the set of `slopvac*.1` files, name for name.
- **Expect (negative):** no declared command lacks a page, and no page names a command that `--help` does not list.
- **Trace:** `docs/reference/cli.md` (`slopvac man --out-dir`: one page per command).

## Success criteria

- SC1: S1, S2 and S3 each install the release under test and print its version line (3 routes, 3 version lines).
- SC2: S5 prints 5 completion scripts with exit 0 that parse in 4 shells (Bash, Zsh, fish, PowerShell), and refuses 2 invalid calls with exit 2 and `usage`.
- SC3: S6 prints 1 man page that renders, and S7 writes one page for each top-level command that `--help` lists and for each `plugins` subcommand that `plugins --help` lists.
- SC4: S8 refuses 3 `self update` calls with exit 2 and `self-update-unmanaged`, and leaves 2 binaries unchanged.
- SC5: S4 verifies 1 signed archive and its signed checksum against the published key and refuses 1 tampered copy, or fails with the HTTP status of the missing archive. S4a verifies 1 PyPI wheel against its signature file on the GitHub release.
- SC6: S1, S2 and S3 each exit 0 and match the version line to the release under test, and S2 and S3 match the metadata too. S9 gives 4 outcomes for a receipt-managed copy with 0 changes to its binary. S11 loads 1 completion script in Elvish. S12 compares the set of declared command paths with the set of written pages, name for name. S10 gives 1 HTTP 200 answer, for the formula, and 2 HTTP 404 answers, for the shell installer, once a stable 3.x release exists.

## Known gaps

- G1: S9 runs a receipt-managed copy through the codes that need no release: `offline-network-needed`, up to date, `update-check-failed` and `self-update-failed`. It runs no successful update, no `update-prerelease-refused`, `update-verification-failed`, `update-lock-unsafe`, `update-in-progress`, `update-interrupted` or failed download, because the release source is pinned to GitHub and no stable 3.x release exists. A maintainer has not confirmed this gap.
- G2: The Homebrew route has no run. S10 probes it, and runs once a stable 3.x release exists. Candidates get no formula (`docs/release/distribution.md`). A maintainer has not confirmed this gap.
- G3: S11 loads the Elvish script with the editor namespace replaced by a local variable, because Elvish defines `edit:` only on a terminal. It does not drive the completer from a terminal session. A maintainer has not confirmed this gap.
- G4: S4 and S4a need the GitHub release of the version under test. The run record states the HTTP status of the archive. A maintainer has not confirmed this gap.
- G5: The mise route (`mise use pipx:slopvac`) and the release archives through `cargo binstall` have no step. A maintainer has not confirmed this gap.
- G6: S1, S2 and S3 compare the version that runs with `SLOPVAC_VERSION`. When the install is another version, as for a stable run while a newer stable release is on PyPI, they print a mismatch, and the run records it as a failure of SC1 and SC6. A maintainer has not confirmed this gap.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
- **Δ2** 2026-12-22 · S2, S3, +S9, +S10, +S11, +S12 · behavior-change
  S2 and S3 assert exit 0 and compare both versions with the candidate. S9 runs an installer-managed update through the codes that need no release, and S10 probes the stable-only installer and tap. S11 loads the Elvish script, and S12 derives the man page inventory from the command tree.
  Evidence: `docs/release/distribution.md` (the codes of `self update`), `docs/reference/cli.md` (`slopvac man`, `slopvac completions`) · by: journey-scribe (intent-gated)
- **Δ3** 2026-12-31 · S8, S9, S10 · behavior-change
  3.0.0 ships no shell installer. S9 reaches the replacement path of `self update` through a hand-written cargo-dist receipt. S10 reads the asset lists of the exact stable and candidate tags and expects no `slopvac-installer.sh` in them. It also checks that the Homebrew formula names the stable tag.
  Evidence: `docs/contract/policies.md` (section 1.2.1), `docs/contract/threat-model.md` (K16 retired), `docs/release/distribution.md` · by: drop-installer worker
- **Δ4** 2026-12-31 · S2, S3 · behavior-change
  S2 and S3 run the README install commands, `uv tool install slopvac` and `pip install slopvac`, with no prerelease flag. A release-verification run selects the version under test in its harness, through `SLOPVAC_PIN` (P4).
  Evidence: `README.md` (Install), `docs/journeys/README.md` (the `cli-rc-wheel` recipe) · by: rc.17 docs pre-pass

- **Δ5** 2026-12-31 · S1, S4, S4a · behavior-change
  The goal is the released stable slopvac. S1 runs `uvx slopvac` with no prerelease flag, and release validation pins the version in its harness (P4). S4 verifies the archive of the release under test. S4a downloads the wheel from PyPI and verifies it against the signature on the GitHub release, because a stable release has no wheels on GitHub.
  Evidence: `README.md` (Install), `docs/release/distribution.md` (Signatures), `.github/workflows/publish-pypi.yml` (`sign-stable`, `stable-signatures`) · by: rc.17 docs pre-pass
