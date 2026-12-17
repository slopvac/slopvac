---
id: J16
title: Install, update and extend the shell
version: 1
status: draft
last_reviewed: 2026-12-13
actors: [cli-user]
surfaces: [install, completions, man, self-update]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory, docs/release/candidates.md, docs/release/distribution.md, docs/reference/cli.md]
---

## Goal

A user installs a candidate by each supported route, adds shell completions and man pages, and tries to update. Done means each route installs a binary that prints the candidate version, every completion script and man page the CLI prints is well formed, and `slopvac self update` on a wheel install refuses with `self-update-unmanaged` and leaves the binary unchanged.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test. The steps use `$SLOPVAC`, `$VENV` and `$SLOPVAC_RC` from that recipe, and the network for PyPI.
- P2: `JLIB` holds the absolute path of `docs/journeys/lib/sv.sh`, and `REPO` holds the absolute path of the checkout under test, which holds `keys/slopvac-release.pub`. The block below keeps every tool directory, cache and Python install directory of uv and pip inside `$JROOT`, and unsets every inherited `PIP_*` variable before it sets the pip values (the recipe already unsets every `UV_*` variable), so that no route touches `~/.local`, `~/.cargo` or the real uv tool directory. `WANT` is the version line that the candidate prints: `slopvac 3.0.0-rc.N`, with N from `SLOPVAC_RC`.

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
export UV_CACHE_DIR="$JROOT/uv-cache" UV_TOOL_DIR="$JROOT/uv-tools" UV_TOOL_BIN_DIR="$JROOT/uv-bin"
export UV_PYTHON_INSTALL_DIR="$JROOT/uv-python" UV_NO_CONFIG=1 UV_PYTHON_DOWNLOADS=never
for name in $(env | sed -n 's/^\(PIP_[A-Z0-9_]*\)=.*/\1/p'); do unset "$name"; done
export PIP_CONFIG_FILE=/dev/null PIP_CACHE_DIR="$JROOT/pip-cache" PIP_DISABLE_PIP_VERSION_CHECK=1
J="$JROOT/work/j16"; rm -rf "$J"; mkdir -p "$J"
OUT="$J/out.txt"
WANT="slopvac 3.0.0-rc.${SLOPVAC_RC##*rc}"
```

- P3: Step state: shared. All steps of this journey run in one session, in the order of the step list, after the setup blocks of the preconditions. A step reads what the setup blocks and earlier steps created, so a step run alone in a new session can fail or give a wrong result. To re-check one step, run the journey again from S1.

## Steps

### S1 — Run the candidate with uvx {#S1}

- **Do:** run `uvx --from 'slopvac==<candidate>' slopvac --version`, with PyPI as the only index.

```sh
. "$JLIB"
cd "$JROOT/work/j16"
sv_run "uvx" "$OUT" uvx --no-config --default-index https://pypi.org/simple --python "$VENV/bin/python" --from "slopvac==$SLOPVAC_RC" slopvac --version
tail -1 "$OUT"
test "$(tail -1 "$OUT")" = "$WANT"
echo "candidate version"
```

- **Expect:** `uvx exit=0` prints, then the candidate version line (`slopvac 3.0.0-rc.N`) and `candidate version`.
- **Expect (negative):** the last line is not a 2.x version line (`slopvac, version 2.x`): the pin selects the candidate, not the stable release.
- **Trace:** `docs/release/candidates.md` (Install a candidate: the first command pins one candidate).

### S2 — Install the candidate with uv tool install {#S2}

- **Do:** run `uv tool install --prerelease allow slopvac` with the tool directory and the executable directory in scratch, and run the installed executable.

```sh
. "$JLIB"
cd "$JROOT/work/j16"
sv_run "uv tool" "$OUT" uv tool install --no-config --prerelease allow --default-index https://pypi.org/simple --python "$VENV/bin/python" slopvac
grep -E '^ \+ slopvac==|^Installed 1 executable' "$OUT"
ls "$UV_TOOL_BIN_DIR"
"$UV_TOOL_BIN_DIR/slopvac" --version
```

- **Expect:** `uv tool exit=0` prints, then a line `+ slopvac==<candidate>` and `Installed 1 executable: slopvac`, then `slopvac` for the directory listing, and the candidate version line, as long as no newer candidate is on PyPI.
- **Expect (negative):** the executable sits in the scratch directory `$UV_TOOL_BIN_DIR`, and the run installs nothing outside `$JROOT`.
- **Trace:** `docs/release/candidates.md` (the second command takes the newest release, candidates included).

### S3 — Install the candidate with pip install --pre {#S3}

- **Do:** create a venv in scratch, run `pip install --pre slopvac` there with PyPI as the only index, and run the installed executable.

```sh
. "$JLIB"
cd "$JROOT/work/j16"
python3 -m venv "$J/pipvenv"
sv_run "pip" "$OUT" "$J/pipvenv/bin/pip" install --pre --only-binary :all: --no-cache-dir --index-url https://pypi.org/simple slopvac
grep -E '^Successfully installed' "$OUT"
"$J/pipvenv/bin/slopvac" --version
```

- **Expect:** `pip exit=0` prints, then `Successfully installed slopvac-<candidate>` and the candidate version line, as long as no newer candidate is on PyPI.
- **Expect (negative):** pip builds nothing from source (`--only-binary :all:` accepts a wheel only).
- **Trace:** `docs/release/candidates.md` (the third command).

### S4 — Verify the release archives and their signatures {#S4}

- **Do:** check that `minisign` is installed. Download the macOS arm64 archive and its `.minisig` file of the candidate from the GitHub prerelease into scratch, and verify them with `minisign -Vm <archive> -p keys/slopvac-release.pub`. Then flip one byte in a scratch copy of the archive and verify the copy against the same signature. The step stops with `blocked:` when `minisign` is missing, and it fails when the archive does not answer 200.

```sh
. "$JLIB"
cd "$JROOT/work/j16"
s4=pass
if ! command -v minisign > /dev/null 2>&1; then echo "blocked: minisign is not installed"; s4=blocked; fi
BASE="https://github.com/slopvac/slopvac/releases/download/rc/v3.0.0-rc.${SLOPVAC_RC##*rc}"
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
fi
if test "$s4" = pass; then
  sv_run "minisign" "$OUT" minisign -Vm "$ARCHIVE" -p "$REPO/keys/slopvac-release.pub"
  cat "$OUT"
  if test "$sv_rc" -eq 0 && grep -q "file:$ARCHIVE version:3.0.0-rc.${SLOPVAC_RC##*rc}" "$OUT"; then
    echo "trusted comment names the archive and the candidate"
  else
    echo "fail: the signature did not verify or the trusted comment is wrong"; s4=fail
  fi
fi
if test "$s4" = pass; then
  "$VENV/bin/python" -c '
import sys
data = bytearray(open(sys.argv[1], "rb").read())
data[len(data) // 2] ^= 1
open(sys.argv[2], "wb").write(data)
' "$ARCHIVE" tampered.tar.gz
  sv_run "minisign tampered" "$OUT" minisign -Vm tampered.tar.gz -x "$ARCHIVE.minisig" -p "$REPO/keys/slopvac-release.pub"
  cat "$OUT"
  if test "$sv_rc" -ne 0; then echo "tampered archive refused"; else echo "fail: the tampered archive verified"; s4=fail; fi
fi
echo "S4 result: $s4"
```

- **Expect:** `archive http 200` prints, then `minisign exit=0` and a line that says the signature and comment signature verified, with the trusted comment `slopvac-release file:slopvac-aarch64-apple-darwin.tar.gz version:3.0.0-rc.N`, then `trusted comment names the archive and the candidate`. `minisign tampered exit=` prints a non-zero number, a line that says the signature verification failed, and `tampered archive refused`. The last line is `S4 result: pass`. The step never ends the session: a missing `minisign` prints `blocked: minisign is not installed` and `S4 result: blocked`, and an archive that does not answer 200 prints `fail: JV-0013 archive http <code>` and `S4 result: fail`. A transport error of curl (every transfer has a 15 second connect limit and a 60 second limit) prints `fail: transport error curl exit <n>` and `S4 result: fail`, so a missing asset and a transport failure stay apart. S5 to S8 then still run in the same session.
- **Expect (negative):** the changed archive does not verify (`docs/release/distribution.md`, Signatures), and the step downloads nothing outside the scratch directory.
- **Trace:** `docs/release/candidates.md` (step 7: the `prerelease` job attaches the archives, checksums, wheels and `.minisig` files to the prerelease, then publishes it; Install a candidate: "The GitHub prerelease also carries the archives for manual download, each with a `.minisig` file"), `docs/release/distribution.md` (Signatures).

### S5 — Print completion scripts {#S5}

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
grep -o 'possible values: .*' "$OUT"
sv_run "no shell" "$OUT" "$SLOPVAC" completions
test "$sv_rc" -eq 2
grep -o 'error\[usage\]' "$OUT"
```

- **Expect:** each of the five runs prints `<shell> exit=0` and `names slopvac`. `bash parses`, `zsh parses` and `fish parses` print, and `powershell parse errors: 0` prints. `nushell exit=2` prints, then `error[usage]` and `possible values: bash, elvish, fish, powershell, zsh]`. `no shell exit=2` prints, then `error[usage]`.
- **Expect (negative):** no run writes a file in the working directory except the copies that the step makes itself.
- **Trace:** `docs/reference/cli.md` (`slopvac completions`: print a shell completion script; `<SHELL>`), `docs/contract/policies.md` (`usage`).

### S6 — Print the man page {#S6}

- **Do:** run `slopvac man` with no option and render the page.

```sh
. "$JLIB"
mkdir -p "$JROOT/work/j16/s6"
cd "$JROOT/work/j16/s6"
sv_run "man" "$OUT" "$SLOPVAC" man
test "$sv_rc" -eq 0
head -3 "$OUT" > "$JROOT/work/t-J16-1.txt"
grep -c '^\.TH slopvac 1 ' < "$JROOT/work/t-J16-1.txt"
mandoc -Tascii "$OUT" > rendered.txt
grep -q 'slopvac' rendered.txt
echo "page renders"
grep -q -i 'lint' rendered.txt
echo "page names lint"
ls -A
```

- **Expect:** `man exit=0` prints, then `1` for the `.TH` line (the main page of section 1), `page renders` and `page names lint`. `ls -A` prints only `rendered.txt`, the file that the step made, and no `.1` file.
- **Expect (negative):** no run without `--out-dir` writes a man page file.
- **Trace:** `docs/reference/cli.md` (`slopvac man`: `--out-dir`, "Default: print the main page").

### S7 — Write one man page per command {#S7}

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
mandoc -Tascii man/slopvac-lint.1 > "$JROOT/work/t-J16-1.txt"
col -b < "$JROOT/work/t-J16-1.txt" > "$JROOT/work/t-J16-2.txt"
grep -q -- '--min-score' "$JROOT/work/t-J16-2.txt"
echo "lint page names --min-score"
sv_run "man again" "$OUT" "$SLOPVAC" man --out-dir man
```

- **Expect:** `man out exit=0` prints, then `nothing printed`, `man/slopvac.1`, a count of `21` top-level commands, no `missing` line, `self update page` and `lint page names --min-score`. `man again exit=0` prints: a second run overwrites the pages.
- **Expect (negative):** no `missing` line prints for any command or `plugins` subcommand.
- **Trace:** `docs/reference/cli.md` (`slopvac man --out-dir`: write one page per command into this directory).

### S8 — Refuse to update a wheel install {#S8}

- **Do:** hash the binary, run `slopvac self update` on the venv install of the recipe and on the uv tool install of S2, run the venv one with `--offline` too, and hash the binaries again.

```sh
. "$JLIB"
cd "$JROOT/work/j16"
before="$(shasum -a 256 "$SLOPVAC" "$UV_TOOL_BIN_DIR/slopvac")"
sv_run "self update" "$OUT" "$SLOPVAC" self update
cat "$OUT"
sv_run "self update uv tool" "$OUT" "$UV_TOOL_BIN_DIR/slopvac" self update
cat "$OUT"
sv_run "self update offline" "$OUT" "$SLOPVAC" --offline self update
grep -o 'error\[[a-z-]*\]' "$OUT"
after="$(shasum -a 256 "$SLOPVAC" "$UV_TOOL_BIN_DIR/slopvac")"
test "$before" = "$after"
echo "binaries unchanged"
```

- **Expect:** `self update exit=2` prints, then a line that starts `error[self-update-unmanaged]: this install (uv-pip) is not managed by the slopvac installer` and names the upgrade command `uv pip install --upgrade slopvac`. `self update uv tool exit=2` prints `error[self-update-unmanaged]` with `uv tool upgrade slopvac`. `self update offline exit=2` prints `error[self-update-unmanaged]`: the refusal comes before any network use. `binaries unchanged` prints.
- **Expect (negative):** no run installs a binary, and no run prints `offline-network-needed` or `update-prerelease-refused` for a wheel install.
- **Trace:** `docs/release/distribution.md` (the code table: `self-update-unmanaged`, "The binary was not installed by the slopvac shell installer. The message names the upgrade command for a known install method"; exit 2 leaves the installed binary unchanged), `docs/reference/cli.md` (`slopvac self update`).

## Success criteria

- SC1: S1, S2 and S3 each install the candidate and print its version line (3 routes, 3 version lines).
- SC2: S5 prints 5 completion scripts with exit 0 that parse in 4 shells (bash, zsh, fish, PowerShell), and refuses 2 invalid calls with exit 2 and `usage`.
- SC3: S6 prints 1 man page that renders, and S7 writes 21 top-level pages and every `plugins` page.
- SC4: S8 refuses 3 `self update` calls with exit 2 and `self-update-unmanaged`, and leaves 2 binaries unchanged.
- SC5: S4 verifies 1 signed archive against the published key and refuses 1 tampered copy, or fails with the HTTP status of the missing archive.

## Known gaps

- G1: The installer path of `slopvac self update` cannot run on a candidate: candidates ship no installers, and `self update` installs stable releases only ([distribution, Signatures](../../release/distribution.md#signatures)). Design 0003 part 2 names this gap. A maintainer has not confirmed it for this journey yet.
- G2: The other codes of `self update` (`update-prerelease-refused`, `offline-network-needed`, `self-update-failed`, `update-in-progress`) need an installer-managed binary. No step runs them. A maintainer has not confirmed this gap.
- G3: The Elvish completion script is not parsed, because Elvish is not installed on the host. A maintainer has not confirmed this gap.
- G4: The shell installer and Homebrew routes of `docs/release/distribution.md` do not apply to candidates ("Candidates get no Homebrew formula and no installers"). A maintainer has not confirmed this gap.
- G5: S4 needs the GitHub prerelease of the candidate. The run record states the HTTP status of the archive. A stable release holds no asset to test against either (`gh release view v2.18.1` lists none).

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
