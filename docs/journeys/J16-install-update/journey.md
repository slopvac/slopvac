---
id: J16
title: Install, update and extend the shell
version: 1
status: draft
last_reviewed: 2026-12-12
actors: [cli-user]
surfaces: [install, completions, man, self-update]
interfaces: [cli-rc-wheel]
trace: [docs/design/0003-release-validation.md#inventory]
---

## Goal

A user installs a candidate by each supported route, adds shell completions and man pages, and tries to update. Done means each route installs a binary that prints the candidate version, and `slopvac self update` on a wheel install refuses with `self-update-unmanaged`.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test.

## Steps

This journey is a stub. Lane S4 writes its steps. The scenarios to write:

- [ ] `uvx --from 'slopvac==3.0.0rcN'`
- [ ] `uv tool install --prerelease allow`
- [ ] `pip install --pre`
- [ ] the release archives with their `.minisig` files
- [ ] `completions` for `bash`, `elvish`, `fish`, `powershell` and `zsh`
- [ ] `man` with and without `--out-dir`
- [ ] `self update`: the `self-update-unmanaged` refusal for a wheel install

## Success criteria

None yet. Lane S4 writes them with the steps.

## Known gaps

- G1: The installer path of `slopvac self update` cannot run on a candidate: candidates ship no installers, and `self update` installs stable releases only ([distribution, Signatures](../../release/distribution.md#signatures)). Design 0003 part 2 names this gap. A maintainer has not confirmed it for this journey yet.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
