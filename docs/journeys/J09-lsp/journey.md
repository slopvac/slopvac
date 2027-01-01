---
id: J09
title: Lint in an editor through the language server
version: 9
status: draft
last_reviewed: 2026-12-13
actors: [editor-user]
surfaces: [lsp]
interfaces: [lsp-stdio]
trace: [docs/design/0003-release-validation.md#inventory, docs/reference/cli.md, docs/contract/policies.md, docs/contract/positions.md, docs/contract/config.md, docs/contract/plugins.md, CHANGELOG.md, "#1608"]
---

## Goal

A user's editor starts `slopvac lsp` and shows findings while the user edits a file. Done means the server answers `initialize`, publishes diagnostics that match `slopvac lint` for each opened or changed document, clears them on close, and exits 0 after `shutdown` and `exit`. When the client breaks the protocol, the server exits 2 with its own error code.

## Preconditions

- P1: The `lsp-stdio` environment of `docs/journeys/README.md` is set up for the candidate under test, from the `cli-rc-wheel` recipe. The steps use `$VENV`, `$SLOPVAC` and `$JROOT`, and the step shell exports `SLOPVAC`.
- P2: `JLIB` holds the absolute path of `docs/journeys/lib/sv.sh`, and `JDIR` holds the absolute path of `docs/journeys/J09-lsp` in the checkout under test. The client `lsp_client.py` in that directory uses only the standard library. Its header lists the actions. It writes, reads standard output and drains standard error on separate threads. It stops with exit 3 and kills the server when a reply takes longer than 30 seconds or the whole session takes longer than 120 seconds. It stops with exit 4 when `shutdown` gets anything but a reply with `"result": null`. It stops with exit 5 and the error text when `hover` or `codeAction` gets a JSON-RPC error or a reply with no `result`. It starts the server in its own process group and kills the group at the end, so that a child of the server cannot hold the client past its deadline. `lsp_selftest.py` in the same directory checks that with a fake server. It ends the server before it exits. Every step runs it through `sv_run`, so the exit status of the client is printed and a failed client never hides behind a filter.
- P3: `LSP` runs the client from the project root. Steps S1 to S11 share the project `$JROOT/work/j09/p`, and S12 and S13 share `$JROOT/work/j09/q`, which S12 creates. S11 to S13 use `$DENY` from the recipe. This block creates it, with a document that holds one finding of each of these kinds:

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
export SLOPVAC
J="$JROOT/work/j09"; rm -rf "$J"; mkdir -p "$J/p"; cd "$J/p"; git init -q
printf 'schema_version = 3\n' > slopvac.toml
printf 'We utilize the cache. Furthermore, it is seamless.\n' > a.md
printf 'Plain text here.\n' > b.md
printf 'schema_version = 3\nbogus = 1\n' > bad.toml
printf 'schema_version = 3\n' > good.toml
LSP() { "$VENV/bin/python" "$JDIR/lsp_client.py" . "$@"; }
```

- P4: Step state: shared. All steps of this journey run in one session, in the order of the step list, after the setup blocks of the preconditions. A step reads what the setup blocks and earlier steps created, so a step run alone in a new session can fail or give a wrong result. To re-check one step, run the journey again from S1.

## Steps

### S1 -- Start the server, initialize and shut down {#S1}

- **Do:** send `initialize` and `initialized`, then `shutdown` and `exit`.

```sh
. "$JLIB"
cd "$JROOT/work/j09/p"
sv_run "" o.out LSP init initialized shutdown exit; cat o.out
```

- **Expect:** the run prints `exit=0`, and the client prints `initialize ok server=slopvac`. The capabilities line names `textDocumentSync`, `hoverProvider` and `codeActionProvider`. The encoding line is `positionEncoding utf-16`, the default when the client offers none beyond it. The shutdown prints `shutdown result=null`. The last two lines are `server-exit=0` and `stderr (empty)`.
- **Expect (negative):** the server writes nothing to standard error in a clean session.
- **Trace:** `docs/reference/cli.md` (`slopvac lsp`), `docs/contract/positions.md` (LSP: UTF-16 is the default and every server supports it), `docs/contract/policies.md` (the `lsp` command exits 2 only when the server stops with an error).

### S2 -- Publish diagnostics when a document opens {#S2}

- **Do:** open `a.md`, and lint the same file with the CLI in JSON. Compare the rule ids, the start positions and the severities.

```sh
. "$JLIB"
cd "$JROOT/work/j09/p"
sv_run client s2.out LSP init initialized open=a.md wait=3 shutdown exit; client_rc=$sv_rc
grep '^diagnostics' s2.out | cut -d' ' -f1-3
rc=0; "$SLOPVAC" lint a.md --format json > l.json 2> l.err || rc=$?; echo "lint exit=$rc"
"$VENV/bin/python" - <<'EOF2'
import json
d = json.load(open("l.json"))
cli = sorted((f["rule_id"], f["line"] - 1, f["column"] - 1, {"error": 1, "warning": 2}.get(f["severity"], 3)) for f in d["documents"][0]["findings"])
lsp = []
for line in open("s2.out"):
    if line.startswith("  "):
        rule, sev, rng = line.split()
        start = rng.split("-")[0].split(":")
        lsp.append((rule, int(start[0]), int(start[1]), int(sev.split("=")[1])))
print("same diagnostics" if cli == sorted(lsp) else f"DIFFER {cli} {sorted(lsp)}")
print(sorted({(r, s) for r, _, _, s in lsp}))
EOF2
[ "$client_rc" = 0 ] && echo "client ok"
```

- **Expect:** `client exit=0` and the one line `diagnostics a.md count=3`. `lint exit=1`, because one of its findings is an error. `same diagnostics` prints. The language server and `lint` give the same three findings, and each LSP start position is the CLI `line` and `column` less 1 (LSP counts from 0, the CLI from 1). An `error` is severity 1 and a `warning` severity 2. The severity line is `[('core:prose-craft.first-person-plural', 2), ('core:prose-craft.wordiness', 2), ('core:prose-inflation.slop-lexicon', 1)]`. The last line is `client ok`.
- **Expect (negative):** no diagnostic carries a code that `lint` did not report.
- **Trace:** `docs/reference/cli.md` (`slopvac lsp`), `README.md` (the language server reports the same findings as `lint`), `docs/contract/positions.md` (LSP positions are 0-based).

### S3 -- Follow the edits of the editor {#S3}

- **Do:** open `a.md`, change its text to the plain text of `b.md`, change it back, save it, and close it. Wait after each action.

```sh
. "$JLIB"
cd "$JROOT/work/j09/p"
sv_run client o.out LSP init initialized open=a.md wait=2 change=a.md:b.md wait=2 change=a.md:a.md wait=2 save=a.md wait=2 close=a.md wait=2 shutdown exit
grep -E '^(diagnostics|server-exit)' o.out
```

- **Expect:** `client exit=0`. The first three diagnostics lines read `count=3` for the open, `count=0` for the plain text and `count=3` for the restored text. The save may publish the same `count=3` again. The last diagnostics line, for the close, reads `count=0`. The last line is `server-exit=0`.
- **Expect (negative):** after the close, the editor shows no finding for `a.md`.
- **Trace:** `docs/reference/cli.md` (`slopvac lsp`), `docs/contract/positions.md` (the server re-derives positions from its own copy after each change notification).

### S4 -- Hover over a finding {#S4}

- **Do:** open `a.md`, hover over the word `utilize` (line 0, character 5) and over a place with no finding (line 0, character 25).

```sh
. "$JLIB"
cd "$JROOT/work/j09/p"
sv_run client o.out LSP init initialized open=a.md wait=2 hover=a.md:0:5 hover=a.md:0:25 shutdown exit
grep -c '^server-exit=0$' o.out
"$VENV/bin/python" - <<'EOF'
import re
lines = open("o.out").read().splitlines()
diags = [(m[1], int(m[2]), int(m[3]), int(m[4]), int(m[5]))
         for m in (re.match(r"  (\S+) severity=\d+ (\d+):(\d+)-(\d+):(\d+)$", l) for l in lines) if m]
under = [d[0] for d in diags if d[1] == d[3] == 0 and d[2] <= 5 < d[4]]
hovers = [l for l in lines if l.startswith("hover")]
print(len(hovers), len(under), bool(under) and under[0] in hovers[0], hovers[-1] == "hover none")
EOF
```

- **Expect:** `client exit=0`, then `1` for the clean exit, then `2 1 True True`. The client printed 2 `hover` lines, and 1 diagnostic covers line 0, character 5. The first hover holds the rule id of that diagnostic. The second hover prints `hover none`, which the client prints only for a reply with an explicit `"result": null`. The step compares the hover with the diagnostic of the same server, and pins neither the hover text nor a rule id.
- **Expect (negative):** the hover on text without a finding gives no rule text.
- **Trace:** `docs/reference/cli.md` (`slopvac lsp`), `docs/contract/policies.md` (the language server publishes the findings of `lint`).

### S5 -- Offer code actions {#S5}

- **Do:** open `a.md` and ask for the code actions at the word `utilize`. Then ask at a place with no finding. Apply nothing.

```sh
. "$JLIB"
cd "$JROOT/work/j09/p"
cp a.md a.before
sv_run client o.out LSP init initialized open=a.md wait=2 action=a.md:0:5 action=b.md:0:5 shutdown exit
grep -E '^(actions|server-exit)' o.out
grep '^  action' o.out | awk '{print $2, $3, ($0 ~ /core:prose-craft.wordiness/)}'
grep -c '^  action .* new=\["use"\] ' o.out || true
grep -c '^  action .* new=\["<!-- slopvac-allow: rule=core:prose-craft.wordiness ' o.out || true
cmp a.md a.before && echo "document unchanged"
```

- **Expect:** `client exit=0`. The first request gives `actions count=2`, and its two action lines are each `kind=quickfix edits=1 1`: a quick fix with one edit that names the rule `core:prose-craft.wordiness`. The next two lines are `1` and `1`: exactly one action applies the fix, with the new text `use` in place of `utilize`, and exactly one other action inserts an allow directive for the rule. The second request, for a file that the client never opened, gives `actions count=0`, from a reply with an explicit empty `result`. The last lines are `server-exit=0` and `document unchanged`.
- **Expect (negative):** the request applies no action. A code action request changes no file on disk. Only an edit that the client applies changes a document.
- **Trace:** `docs/contract/policies.md` (the code actions of the language server offer the fix of a finding), PR #1862 (the `utilize` fix).

### S6 -- Show a broken config and recover {#S6}

- **Do:** open `a.md`. Replace `slopvac.toml` with a config that has an unknown key and report the change through file watching. Then restore the good config and report it again.

```sh
. "$JLIB"
cd "$JROOT/work/j09/p"
sv_run client o.out LSP init initialized open=a.md wait=2 copy=bad.toml:slopvac.toml watch=slopvac.toml wait=3 copy=good.toml:slopvac.toml watch=slopvac.toml wait=3 shutdown exit
grep -E '^(diagnostics|server-exit)' o.out
cmp slopvac.toml good.toml && echo "config restored"
```

- **Expect:** `client exit=0`. The lines read, in order: `diagnostics a.md count=3`, then `diagnostics slopvac.toml count=1 codes=config-unknown-key` and `diagnostics a.md count=1 codes=lsp-lint-incomplete` for the broken config, then `diagnostics slopvac.toml count=0` and `diagnostics a.md count=3` after the restore. The server keeps running. The last lines are `server-exit=0` and `config restored`.
- **Expect (negative):** while the config does not load, the document shows the one incomplete diagnostic and no finding, so a document is never shown as clean on a config that did not load.
- **Trace:** `docs/contract/config.md` section 2. `lsp` keeps running while the config does not load, and shows the failure as an error diagnostic with the code that `lint` reports. It shows one `lsp-lint-incomplete` diagnostic per open document and clears it when the fixed file loads. It reads the config again when file watching reports a change.

### S7 -- Negotiate the position encoding {#S7}

- **Do:** initialize with three lists of encodings. Open a file that starts with a byte order mark, in two encodings.

```sh
. "$JLIB"
cd "$JROOT/work/j09/p"
printf '\357\273\277We utilize it.\n' > bom.md
for enc in utf-8,utf-32 utf-32,utf-16 utf-16; do
  sv_run "$enc" o.out LSP init=$enc initialized shutdown exit; grep -E '^positionEncoding' o.out
done
sv_run utf16 o.out LSP init=utf-16 initialized open=bom.md wait=2 shutdown exit; grep 'first-person' o.out
sv_run utf8 o.out LSP init=utf-8,utf-16 initialized open=bom.md wait=2 shutdown exit; grep 'first-person' o.out
```

- **Expect:** each of the five client runs prints `exit=0`. The three encoding lines read `positionEncoding utf-8`, `positionEncoding utf-32` and `positionEncoding utf-16`: the server picks the first of `utf-8`, `utf-32` and `utf-16` that the client offers. The finding `core:prose-craft.first-person-plural` on `We` after the byte order mark starts at character 1 in UTF-16 (`0:1-0:4`) and at character 3 in UTF-8 (`0:3-0:6`). The buffer text counts the mark as one character, or three bytes.
- **Trace:** `docs/contract/positions.md` (LSP: server choice, and buffer coordinates for U+FEFF).

### S8 -- Answer a request before initialize {#S8}

- **Do:** send a hover request before `initialize`, then initialize and shut down.

```sh
. "$JLIB"
cd "$JROOT/work/j09/p"
sv_run client o.out LSP 'frame={"jsonrpc":"2.0","id":9,"method":"textDocument/hover","params":{}}' wait=2 init initialized shutdown exit
grep -E '^(reply|initialize ok|server-exit)' o.out
```

- **Expect:** `client exit=0`. The first line is `reply id=9 error=-32002`, the `ServerNotInitialized` reply. Then `initialize ok server=slopvac` prints, and the last line is `server-exit=0`: the server keeps waiting for `initialize`.
- **Expect (negative):** the early request does not end the server.
- **Trace:** `docs/contract/policies.md` (before `initialize`, a request other than `initialize` gets a `ServerNotInitialized` reply, and the server keeps waiting).

### S9 -- Stop with an error when the client breaks the protocol {#S9}

- **Do:** run four sessions that end badly. In the first, the client closes the pipe before it sends `initialize`, and in the second it sends `exit` before `initialize`. In the third it sends `initialize` with parameters that are not an object. In the fourth it sends a frame without a valid header after the handshake.

```sh
. "$JLIB"
cd "$JROOT/work/j09/p"
sv_run "eof before initialize" o.out LSP eof; cat o.out
sv_run "exit before initialize" o.out LSP exit; cat o.out
sv_run "bad parameters" o.out LSP 'frame={"jsonrpc":"2.0","id":1,"method":"initialize","params":7}' eof; cat o.out
sv_run "bad frame" o.out LSP init initialized 'raw=garbage\r\n\r\n' eof; cat o.out
```

- **Expect:** each client run prints `exit=0` (the client reports the exit code of the server and is not the one that fails), and each session prints `server-exit=2`. The stderr lines read `error[lsp-protocol-error]` for the first and second session, `error[lsp-initialize-invalid]` for the third and `error[lsp-io-failed]` for the fourth. No stderr line holds the retired code `lsp-failed`.
- **Trace:** `docs/contract/policies.md` (the `lsp` command exits 2 when the server stops with an error, with `lsp-protocol-error`, `lsp-initialize-invalid` and `lsp-io-failed`; `lsp-failed` is retired), `CHANGELOG.md` ("report the language server's own error codes from slopvac lsp").

### S10 -- Exit without a shutdown {#S10}

- **Do:** initialize, then send `exit` without `shutdown`.

```sh
. "$JLIB"
cd "$JROOT/work/j09/p"
sv_run client o.out LSP init initialized exit
grep -E '^(server-exit|stderr)' o.out
```

- **Expect:** `client exit=0`. The server follows the LSP specification for `exit` without a prior `shutdown`: the client prints `server-exit=1` and `stderr (empty)`, with no error line.
- **Trace:** the LSP specification (`exit`: the server exits with code 1 when `shutdown` was not received), `crates/slopvac/tests/it/cli.rs:1097` (`lsp_exit_without_shutdown_exits_1`). `docs/contract/policies.md` does not name this case (G3).

### S11 -- Serve a session with egress denied {#S11}

- **Do:** run the client under `"$DENY"`, with `SLOPVAC_OFFLINE` and the update guard unset, open `a.md`, ask for a hover and shut down. The server talks to the client over standard input and output, so the sandbox needs no loopback.

```sh
. "$JLIB"
cd "$JROOT/work/j09/p"
sv_run "" d.out env -u SLOPVAC_OFFLINE -u SLOPVAC_NO_UPDATE_CHECK "$DENY" "$VENV/bin/python" "$JDIR/lsp_client.py" . init initialized open=a.md wait=3 hover=a.md:0:3 shutdown exit; cat d.out | cut -c1-60
```

- **Expect:** the run prints `exit=0`. The client prints `initialize ok server=slopvac`, a line `diagnostics a.md count=3`, a line that starts with `hover **core:`, `shutdown result=null`, `server-exit=0` and `stderr (empty)`.
- **Expect (negative):** the session needs no network: no reply is missing, late or an error, and the server writes nothing to standard error. An exit of 125 means the sandbox failed: the run records the step with the reason kind `environment` (RUN-TEMPLATE.md).
- **Trace:** `docs/contract/policies.md` (`slopvac lsp` opens no connection), `docs/reference/cli.md` (`slopvac lsp`).

### S12 -- Load a data plugin only after trust {#S12}

- **Do:** in a second project, add a data plugin under `"$DENY"` and open a document that its rule matches, first untrusted and then trusted. The client runs under `"$DENY"`, because the server reads the lock, the store and the trust answers that `lint` reads.

```sh
. "$JLIB"
cd "$JROOT/work/j09"; rm -rf q; mkdir q; cd q; git init -q; printf 'schema_version = 3\n' > slopvac.toml
"$SLOPVAC" plugins new demo-data --dir plug/demo-data > /dev/null
"$DENY" "$SLOPVAC" plugins add demo-data --source plug/demo-data > /dev/null 2>&1
printf 'We utilize it.\n' > u.md
DLSP() { "$DENY" "$VENV/bin/python" "$JDIR/lsp_client.py" . "$@"; }
sv_run untrusted o.out DLSP init initialized open=u.md wait=3 shutdown exit; grep -E '^(diagnostics|server-exit)' o.out | cut -d' ' -f1-4
sv_run trust t.out "$DENY" "$SLOPVAC" plugins trust demo-data
sv_run trusted o.out DLSP init initialized open=u.md wait=3 shutdown exit; grep -E '^(diagnostics|server-exit)' o.out | cut -d' ' -f1-4
```

- **Expect:** `untrusted exit=0`, with `diagnostics slopvac.toml count=1 codes=plugin-untrusted` and `diagnostics u.md count=1 codes=lsp-lint-incomplete`, then `server-exit=0`: the server does not show a document as clean on a config whose plugin it may not load. `trust exit=0`. `trusted exit=0`, with one `diagnostics u.md count=3` line whose codes include `demo-data:words.utilize`, then `server-exit=0`.
- **Expect (negative):** the untrusted session shows no finding of the plugin, and no session needs the network.
- **Trace:** `crates/slopvac/src/lsp_project.rs` (`Project::load_catalog`: the plugins of the document's nearest config, loaded through the lock, the store and the trust answers that `slopvac lint` reads), `docs/contract/plugins.md` section 8 (a data plugin loads only after the user trusts it), `docs/contract/config.md` section 2 (`lsp-lint-incomplete`). Behaviour of 3.0 after #1608.

### S13 -- Say once that the language server runs no code hook {#S13}

- **Do:** in the project of S12, list a reporter hook in `[hooks]` and open the document. Lint the same file with the CLI.

```sh
. "$JLIB"
cd "$JROOT/work/j09/q"
cp slopvac.toml cfg.keep; printf '\n[hooks]\nreporters = ["demo-data:rep"]\n' >> slopvac.toml
sv_run hooks o.out "$DENY" "$VENV/bin/python" "$JDIR/lsp_client.py" . init initialized open=u.md wait=3 open=b.md:u.md wait=2 shutdown exit
grep -c '^server-message window/showMessage ' o.out
grep -c '^server-message window/showMessage type=2 message=.*\[hooks\]' o.out
grep '^diagnostics' o.out | cut -d' ' -f1-3
sv_run lint l.out "$DENY" "$SLOPVAC" lint u.md; grep -o '^error\[[a-z0-9-]*\]' l.out | head -1
cp cfg.keep slopvac.toml
```

- **Expect:** `hooks exit=0`, then the counts `1` and `1`: one `window/showMessage` in the whole session, across both opens, and it is the hook notice. The client prints the level and the text of each message. The hook notice is the one with the level `2` (warning, the level that the server gives every notice: `crates/slopvac-lsp/src/server.rs`, `show_warning`) whose text names the `[hooks]` table of the config. The notice code is not on the wire, so the step identifies the notice by that table name, not by its wording. After the counts come the lines `diagnostics u.md count=3` and `diagnostics b.md count=3`. The language server drops the `[hooks]` routes and says so once for each config that names them with the notice `hooks-not-in-lsp` (level 2 on the wire, with the name `[hooks]`). It lints with the declarative rules of the plugin. `lint exit=2` with `error[config-hook-unclaimed]`, because `lint` checks every hook it may call before it lints.
- **Expect (negative):** the server starts no plugin process and sends the notice no more than once.
- **Trace:** `docs/contract/policies.md` (the `hooks-not-in-lsp` row: the language server runs no code hook in 3.0, so its findings can differ from `slopvac lint`, and it reports the notice once for each config that names `[hooks]`), `crates/slopvac/src/lsp_project.rs` (`hooks_notice`), `docs/contract/config.md` section 1.3.4. Behaviour of 3.0 after #1608.

### S14 -- Register the file watchers only for a client that supports it {#S14}

- **Do:** initialize once with a client that offers dynamic registration of `workspace/didChangeWatchedFiles` (`init=utf-16+watch`) and once with a client that does not. Open a document in both sessions and read the request that the server sends.

```sh
. "$JLIB"
cd "$JROOT/work/j09"; rm -rf r; mkdir r; cd r; git init -q; printf 'schema_version = 3\n' > slopvac.toml
printf 'We utilize the cache.\n' > a.md
sv_run "watch" o.out LSP init=utf-16+watch initialized open=a.md wait=2 shutdown exit
grep -c '^server-request client/registerCapability workspace/didChangeWatchedFiles ' o.out || true
"$VENV/bin/python" - <<'EOF'
import json, os, pathlib
line = [l for l in open("o.out") if l.startswith("server-request client/registerCapability")][0]
globs = json.loads(line.split("globs=", 1)[1])
print(sorted(g.rsplit("/", 1)[-1] for g in globs), "**/slopvac.toml" in globs)
state = os.path.join(os.environ["XDG_STATE_HOME"], "slopvac")
files = [os.path.join(state, n) for n in ("trust.json", "revocations.json", "provenance.json")]
want = sorted(str(pathlib.Path(p).resolve()) for p in ("slopvac.toml", ".slopvac/plugins.lock", *files))
print(sorted(g for g in globs if g.startswith("/")) == want)
EOF
sv_run "plain" o.out LSP init initialized open=a.md wait=2 shutdown exit
grep -c '^server-request' o.out || true
```

- **Expect:** `watch exit=0`, the count `1`, and the lines `['plugins.lock', 'provenance.json', 'revocations.json', 'slopvac.toml', 'slopvac.toml', 'trust.json'] True` and `True`: one registration for `workspace/didChangeWatchedFiles`. Its globs are the pattern `**/slopvac.toml` and the absolute paths of the project config and of `.slopvac/plugins.lock`. They also name three files in `$XDG_STATE_HOME/slopvac`: the trust store `trust.json`, the revocation list cache `revocations.json` and the provenance floor `provenance.json`. A change to a trust record, the revocation list or a floor reloads the plugins. `plain exit=0` and the count `0`: a client without dynamic registration gets no request.
- **Expect (negative):** the server sends no registration to the client that did not offer it, and the `plain` session still publishes diagnostics.
- **Trace:** `docs/contract/config.md` section 2 (the server asks for file watching only when the client supports dynamic registration of it), `crates/slopvac-lsp/src/server.rs` (`sync_watch`), `crates/slopvac/src/lsp_project.rs` (`project_linter`: the watched state files). The client script prints each registration as a `server-request` line.

### S15 -- Reload the config when a terms file changes {#S15}

- **Do:** in a project whose `terms.files` names `t.toml`, open a document with the terms file malformed, replace it with a good one and report a change to the config through file watching. Replace it with another good one and save the config..

```sh
. "$JLIB"
cd "$JROOT/work/j09"; rm -rf s; mkdir s; cd s; git init -q
printf 'schema_version = 3\n\n[terms]\nfiles = ["t.toml"]\n' > slopvac.toml
printf 'schema_version = 3\nterms = [\n' > t.bad
printf 'schema_version = 3\n\n[[terms]]\nterm = "Zorblax"\n' > t.zorblax
printf 'schema_version = 3\n\n[[terms]]\nterm = "Quuxify"\n' > t.quuxify
printf 'Use zorblax and quuxify here.\n' > z.md
cp t.bad t.toml
sv_run "fix" o.out LSP init initialized open=z.md wait=3 copy=t.zorblax:t.toml watch=slopvac.toml wait=3 shutdown exit
grep -E '^diagnostics' o.out | cut -d' ' -f1-4
cp t.zorblax t.toml
sv_run "swap" o.out LSP init initialized open=z.md wait=3 copy=t.quuxify:t.toml save=slopvac.toml wait=3 shutdown exit
grep -E '^diagnostics' o.out | cut -d' ' -f1-4
"$VENV/bin/python" -c 'import re,sys; print(sorted(set(re.findall(r"core:terms.casing severity=\d (\d+:\d+)", open("o.out").read()))))'
```

- **Expect:** `fix exit=0`, and the diagnostics lines `diagnostics z.md count=1` with the code `lsp-lint-incomplete` (the malformed terms file), then `diagnostics z.md count=1` with the code `core:terms.casing` (the good file). The watch event names `slopvac.toml`, not the terms file: the server reads the config and the terms files that it names again when the client reports a change to a config file. `swap exit=0` and two `diagnostics z.md count=1` lines with the code `core:terms.casing`, then the line `['0:16', '0:4']`. The first finding is at `0:4`, the position of `zorblax`, and the second at `0:16`, the position of `quuxify` after the terms file changed.
- **Expect (negative):** while the terms file does not load, the document shows no finding, so it is never shown as clean.
- **Trace:** `docs/contract/config.md` section 2 (a terms file that does not load gives one `lsp-lint-incomplete` per open document; the server reads the config again when the client saves a config file or reports a change to one). The server reads a terms file again with the config and does not watch the terms file. A change to `t.toml` alone, reported through file watching, does not reload it, and this step does not assert otherwise.

### S16 -- Refuse a document over the size cap and keep the session {#S16}

- **Do:** open a document of 64 MiB and one byte, then a small document. Send the large text as a full-text `didChange` of the small document, then the small text again.

```sh
. "$JLIB"
cd "$JROOT/work/j09"; rm -rf big; mkdir big; cd big; git init -q; printf 'schema_version = 3\n' > slopvac.toml
"$VENV/bin/python" -c 'open("big.md", "w").write("a" * (64 * 1024 * 1024 + 1) + "\n")'
printf 'We utilize the cache.\n' > small.md; cp small.md small.src
sv_run "big" o.out LSP init initialized open=big.md wait=3 open=small.md wait=3 change=small.md:big.md wait=3 change=small.md:small.src wait=3 shutdown exit
grep -E '^(diagnostics|server-exit|stderr error)' o.out | cut -c1-120
```

- **Expect:** `big exit=0`, then in order: `diagnostics big.md count=1 codes=document-too-large`, `diagnostics small.md count=2`, `diagnostics small.md count=1 codes=document-too-large`, `diagnostics small.md count=2` and `server-exit=0`. The server drops a document over the cap, publishes the notice instead of findings, and lints it again after a full-text change under the cap.
- **Expect (negative):** the session does not end with an error because one document is too large, and no line starts with `error`.
- **Trace:** `docs/contract/policies.md` section 1.9 (document in the language server: 64 MiB of decoded text; the frame cap is 65 MiB), PR #1644. Finding JV-0021.

### S17 -- Show an unsupported diagram as an information diagnostic {#S17}

- **Do:** open a document with a Mermaid `gitGraph` fence and a PlantUML mind map, with the default config, where the diagram rules are on, and with the diagram category off.

```sh
. "$JLIB"
cd "$JROOT/work/j09"; rm -rf d; mkdir d; cd d; git init -q
printf '# Unsupported\n\n```mermaid\ngitGraph\n  commit\n```\n\n```plantuml\n@startmindmap\n* root\n@endmindmap\n```\n' > u.md
printf 'schema_version = 3\n' > slopvac.toml
sv_run "default" o.out LSP init initialized open=u.md wait=3 shutdown exit
grep -E '^(diagnostics|  )' o.out | cut -c1-100
printf 'schema_version = 3\n\n[categories]\ndiagram = "off"\n' > slopvac.toml
sv_run "off" o.out LSP init initialized open=u.md wait=3 shutdown exit
grep -E '^(diagnostics|  )' o.out | cut -c1-100
```

- **Expect:** `default exit=0` and `diagnostics u.md count=2 codes=extract-unsupported`, each of the two lines with `severity=3` (information) at `0:0-0:0`. A diagram type that no extractor reads is a root notice at the start of the document, and the document stays complete. `off exit=0` and `diagnostics u.md count=2 codes=diagram-unchecked`, each of the two lines with `severity=2` (a warning: no rule read the fence).
- **Expect (negative):** with the default config, no `diagram-unchecked` diagnostic appears, and the unsupported notice is not an error or a warning.
- **Trace:** `docs/contract/policies.md` line 528 (`extract-unsupported` is an `info` notice), `crates/slopvac-lsp/src/analysis.rs:136-150`.

### S18 -- Reload the plugins when the lock changes {#S18}

- **Do:** in a project with a trusted data plugin, open a document that its rule matches. Replace the lock with a file that locks nothing and report the change through file watching. Restore the lock and report it again. The client runs under `"$DENY"`.

```sh
. "$JLIB"
cd "$JROOT/work/j09"; rm -rf k; mkdir k; cd k; git init -q; printf 'schema_version = 3\n' > slopvac.toml
"$SLOPVAC" plugins new demo-data --dir plug/demo-data > /dev/null
sv_run "add" o.out "$DENY" "$SLOPVAC" plugins add demo-data --source plug/demo-data
sv_run "trust" o.out "$DENY" "$SLOPVAC" plugins trust demo-data
cp .slopvac/plugins.lock lock.full; printf 'schema_version = 3\n' > lock.empty
printf 'We utilize it.\n' > u.md
sv_run "lock" o.out "$DENY" "$VENV/bin/python" "$JDIR/lsp_client.py" . init initialized open=u.md wait=3 copy=lock.empty:.slopvac/plugins.lock watch=.slopvac/plugins.lock wait=3 copy=lock.full:.slopvac/plugins.lock watch=.slopvac/plugins.lock wait=3 shutdown exit
grep -E '^diagnostics' o.out | cut -d' ' -f1-4
```

- **Expect:** `add exit=0`, `trust exit=0` and `lock exit=0`, and the lines: `diagnostics u.md count=3` (the plugin rule runs), then `diagnostics slopvac.toml count=1` and `diagnostics u.md count=1` for the lock that locks nothing, and `diagnostics slopvac.toml count=0` and `diagnostics u.md count=3` after the restore. The diagnostic on `slopvac.toml` has the code `plugins-lock-invalid` and the one on `u.md` has the code `lsp-lint-incomplete`.
- **Expect (negative):** while the lock does not match the config, the document shows no finding of the plugin and no clean result.
- **Trace:** `crates/slopvac/src/lsp_project.rs` (`Project::build`: the lock pins the plugins the config lists, so a change to it loads them again), `docs/contract/plugins.md` section 8 (a data plugin loads only after the user trusts it, so the step needs `plugins trust` of a data plugin). Behaviour of 3.0 after #1608.

### S19 -- Refuse a ranged change and recover on a full change {#S19}

- **Do:** open a document, send a `didChange` whose event carries a `range`, then a full-text change.

```sh
. "$JLIB"
cd "$JROOT/work/j09"; rm -rf rng; mkdir rng; cd rng; git init -q; printf 'schema_version = 3\n' > slopvac.toml
printf 'We utilize the cache.\n' > r.md; cp r.md r.src
URI="file://$PWD/r.md"
RANGED='{"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":"'"$URI"'","version":5},"contentChanges":[{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":2}},"text":"I"}]}}'
sv_run "ranged" o.out LSP init initialized open=r.md wait=3 "frame=$RANGED" wait=3 change=r.md:r.src wait=3 shutdown exit
grep -E '^(diagnostics|server-exit|stderr error)' o.out | cut -c1-120
```

- **Expect:** `ranged exit=0`, then in order: `diagnostics r.md count=2`, `diagnostics r.md count=1 codes=lsp-change-ranged`, `diagnostics r.md count=2` and `server-exit=0`. The server advertises full sync only, so it drops the document on a ranged event and lints again only on the whole text.
- **Expect (negative):** the ranged event is never linted as the whole text: no `diagnostics r.md` line between the refusal and the full change holds findings.
- **Trace:** `docs/contract/policies.md` section 1.9 (`lsp-change-ranged`), `docs/reference/error-codes.lock` (`lsp-change-ranged`), PR #1644.

### S20 -- Refuse an encoded frame over the cap before reading its body {#S20}

- **Do:** this boundary is separate from the decoded-text cap of S16, and it has two sides. First send a frame between the old 64 MiB ceiling and the new 65 MiB one. It is a `didOpen` whose text is 64 MiB plus one byte, so the whole frame is a few hundred bytes over 64 MiB and well under 65 MiB. The frame passes the wire check and reaches the decoded-document check. Then send only the header of a frame whose `Content-Length` is 65 MiB plus one byte (68157441), and no body byte, once before `initialize` and once after the handshake. Keep standard input open: the client waits for the server to exit (`await`) and never sends `eof`.

```sh
. "$JLIB"
cd "$JROOT/work/j09"; rm -rf frame; mkdir frame; cd frame; git init -q; printf 'schema_version = 3\n' > slopvac.toml
"$VENV/bin/python" -c 'open("big.md", "w").write("a" * (64 * 1024 * 1024 + 1) + "\n")'; printf 'We utilize the cache.\n' > small.md
sv_run "between the ceilings" o.out LSP init initialized open=big.md wait=3 open=small.md wait=3 shutdown exit; grep -E '^(diagnostics|server-exit|stderr error)' o.out | cut -c1-120
CL=$(( 65 * 1024 * 1024 + 1 )); echo "content-length=$CL"
sv_run "before initialize" o.out LSP "raw=Content-Length: $CL\r\n\r\n" await; grep -E '^(server-exit|diagnostics|stderr error)' o.out
sv_run "after initialized" o.out LSP init initialized "raw=Content-Length: $CL\r\n\r\n" await; grep -E '^(server-exit|diagnostics|stderr error)' o.out
```

- **Expect:** the first run prints `between the ceilings exit=0`, then `diagnostics big.md count=1 codes=document-too-large`, `diagnostics small.md count=2` and `server-exit=0`. The two findings of `We utilize the cache.` under this config are `core:prose-craft.first-person-plural` and `core:prose-craft.wordiness` (the same text and config as S16, which expects 2). A frame of 64 MiB plus one byte of text, under the 65 MiB frame cap, is read and then refused by the decoded-document check, and the session goes on. Under the old 64 MiB ceiling the same frame ends the session with `server-exit=2` and no `document-too-large`, so this run tells the two ceilings apart. Then `content-length=68157441`. Both header-only runs print `exit=0` (the client reports the server's exit). The first prints `server-exit=2` and `stderr error[lsp-protocol-error]`, because the frame came before `initialized`. The second prints `server-exit=2` and `stderr error[lsp-io-failed]`. Neither prints a `diagnostics` line. The client sent no body byte and never closed standard input, so the server exited on the header alone, without waiting for a body or for end of input. A server that waits ends the run with exit 3 after the client timeout.
- **Expect (negative):** no run ends with `server-exit=0` above the 65 MiB ceiling, and no handler sees a message. A document of 64 MiB or less whose JSON escaping makes the frame larger than 65 MiB ends the session the same way, and S16 does not cover it. A 65 MiB plus one header rejected for another reason does not count: both ceilings return the same phase-specific codes for it, so only the first run proves the new ceiling.
- **Trace:** `docs/contract/policies.md` section 1.9 (decoded text 64 MiB per document; encoded frame 65 MiB per message, refused from the header with `lsp-io-failed`, or `lsp-protocol-error` before `initialized`), PR #1644.

## Success criteria

- SC1: In S2 the rule ids of the language server equal the rule ids of `lint` for the same file: 3 of 3, and 0 extra.
- SC2: In S3 the diagnostics of `a.md` read 3, 0 and 3 for the open and the two changes, 0 for the close, and the server exits 0.
- SC3: In S6 a broken config gives 1 error diagnostic on `slopvac.toml` and 0 findings on `a.md`, and the fixed config brings 3 findings back.
- SC4: In S9 4 of 4 broken sessions exit 2 with their documented code, and no session hangs: the client never reaches its 30 second limit.
- SC5: No session leaves a server process running: each step ends with `server-exit` printed or with the client killing the server.
- SC6: Step S11 gives the same session as S2 with egress denied, and exits 0.
- SC7: In S12 an untrusted data plugin gives 0 plugin findings and 1 `lsp-lint-incomplete` diagnostic, and the trusted plugin gives its rule. In S13 a `[hooks]` route gives exactly 1 `window/showMessage` of level 2 that names `[hooks]`, and no other `window/showMessage`.
- SC8: In S14 a client that offers dynamic registration gets 1 `client/registerCapability` request with 3 globs, and a client that does not gets 0. In S15 and S18 the document shows 1 `lsp-lint-incomplete` while a terms file or the lock does not load, and its findings again after the fix. In S17 the unsupported diagrams are 2 diagnostics of severity 3 by default, and 2 `diagram-unchecked` diagnostics of severity 2 with the diagram category off. S16 gives the `document-too-large` notice for the 64 MiB document and keeps the server running.
- SC10: In S20 an encoded frame header of 65 MiB plus one byte ends 2 of 2 sessions with `server-exit=2`, `lsp-protocol-error` before `initialized` and `lsp-io-failed` after it. Standard input stays open and no body is read. A frame of a 64 MiB plus one byte document, between the old and the new ceiling, gets `document-too-large` and `server-exit=0`.
- SC9: In S16 and S19, each of the 2 oversized documents and the 1 ranged change gets a diagnostic with its code and no finding, and the session goes on. The next full text under the cap gets its 2 findings again, and the server exits 0.

## Known gaps

- G1: The stub scenario "exit 2 with `lsp-failed`" is stale: `docs/contract/policies.md` retires `lsp-failed`. S9 covers its replacements `lsp-protocol-error`, `lsp-initialize-invalid` and `lsp-io-failed`. `lsp-connection-closed` and `lsp-worker-panicked` are not reachable from a client. Unconfirmed.
- G2: `workspace/didChangeWatchedFiles` is sent by the client script whether or not the server registered a watcher. S14 checks the registration and the globs, and S15 and S18 check the reload. A change that the editor reports for a terms file alone, without a config event, is not asserted. Unconfirmed.
- G3: `docs/contract/policies.md` lists a broken `shutdown` sequence under `lsp-protocol-error` and does not say that `exit` without `shutdown` exits 1 with no error. S10 asserts the LSP specification and the CLI test. Whether the policy page should name the case is open. Unconfirmed.
- G4: Resolved in part: step S11 runs a full session under `"$DENY"` and shows that the server needs no network. An attempt to connect that the server drops without a trace is not observable, so no step proves that the server opens no connection. Unconfirmed.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
- **Δ9** 2026-12-29 · S20 · script-fix
  The filter of S20 keeps the `stderr error[...]` lines that the client prints, which the old pattern dropped, so the expected error codes are now checked.
  Evidence: run of S20 on the rc.15 candidate · by: rc.15 cut fixes
- **Δ8** 2026-12-29 · S5 · behavior-change
  `utilize` has its fix again (PR #1862), so the code actions at `utilize` offer the fix and the allow action: `actions count=2`.
  Evidence: PR #1862 (`b9d7fad54`), run of S5 on the rc.15 candidate · by: rc.15 cut fixes
- **Δ7** 2026-12-29 · S5 · behavior-change
  `--fix` withholds the `utilize` replacement, so the code actions at `utilize` offer only the allow action: `actions count=1`.
  Evidence: PR #1831 (`a40fbf306`), journeys pre-pass rc.15 · by: journeys pre-pass fixes (intent-gated)
- **Δ6** 2026-12-29 · S2, S3, S6, S11, S17 · behavior-change
  `core:orwell.unsupported-evaluative` merged into `core:prose-inflation.slop-lexicon`, so the fixture gives 3 diagnostics, not 4. The diagram rules are on by default: S17 reads `extract-unsupported` by default and keeps `diagram-unchecked` covered with the category off.
  Evidence: PR #1763, `docs/reference/rules.md` · by: rc.13 cut sweep (intent-gated)
- **Δ2** 2026-12-22 · +S12, +S13 · behavior-change
  The language server loads a listed data plugin only when it is trusted, and shows `plugin-untrusted` on the config and `lsp-lint-incomplete` on each open document otherwise. It runs no code hook, drops `[hooks]` routes and says so once for each config that names them with `hooks-not-in-lsp`.
  Evidence: PR #1608, `docs/contract/policies.md` (`hooks-not-in-lsp`), `docs/contract/plugins.md` section 8 · by: coder agent (intent-gated)
- **Δ3** 2026-12-23 · S16, +S19 · behavior-change
  A document over the 64 MiB cap gets `document-too-large` and the session goes on, for `didOpen` and a full-text `didChange`. A `didChange` event with a `range` is refused with `lsp-change-ranged`.
  Evidence: PR #1644, `docs/contract/policies.md` section 1.9 · by: journey-scribe (intent-gated)
- **Δ4** 2026-12-24 · +S20 · behavior-change
  An encoded frame over 65 MiB ends the language server session at its header, apart from the 64 MiB decoded-text cap.
  Evidence: PR #1644, `docs/contract/policies.md` section 1.9 · by: journey-scribe (intent-gated)
- **Δ5** 2026-12-28 · S14 · behavior-change
  The file watcher registration also covers the revocation list cache and the provenance floor in the state directory, `revocations.json` and `provenance.json`.
  Evidence: commit `78cbde041`, `crates/slopvac/src/lsp_project.rs` (`project_linter`) · by: journey sweep 2
