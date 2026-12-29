<!-- rule: core:ai-tells-structure.negative-inventory-core -->

<!-- silent: fp, a scope heading in a threat model (THREAT_MODEL.md:54) -->
# Threat model

## Out of scope

Attacks on the build host.

<!-- silent: fp, a non-goals heading -->
# Plan

## Non-goals

Replacing the editor.

<!-- fires: tp, an exclusion list in prose -->
Excluded from this review: browser checks and visual polish.

<!-- fires: tp, a negative inventory in a table row -->
Tooling not pinned: versions may drift.

<!-- fires: a former rule example (owner rule review 2026-12-24) -->
| Coverage | Status |
|---|---|
| Outside tooling scope | Not included |

<!-- silent: the rewrite of a former rule example -->
The parser test suite covers TOML comments; browser behavior is not run here.

<!-- fires: a former rule example (owner rule review 2026-12-24) -->
- Excluded: browser checks and visual polish.

<!-- silent: the rewrite of a former rule example -->
Trust cannot restore a capability excluded from the child's set.

<!-- fires: a former rule example (owner rule review 2026-12-24) -->
Visual polish is excluded from this release.

<!-- silent: the rewrite of a former rule example -->
Dependencies must not be pinned to a branch.

<!-- fires: a former rule example (owner rule review 2026-12-24) -->
Out of scope: visual polish.

<!-- silent: the rewrite of a former rule example -->
Do not pin the formatter to a floating tag.

<!-- fires: a former rule example (owner rule review 2026-12-24) -->
Excluded from verification: accessibility checks.

<!-- silent: the rewrite of a former rule example -->
Excluded: clients MUST NOT access telemetry.

<!-- silent: fp, a test-scope note under an Expect label (expectation skip) -->
**Expect (negative):** the preview posts nothing. The step does not pin the text that fills an empty section of the body.

<!-- fires: tp, the same note outside an expectation -->
The step does not pin the text that fills an empty section of the body.

<!-- silent: fp, a relative clause closed by a comma, then one main verb phrase to the sentence end (slopvac-8l4.24.142) -->
A key that the trust store does not pin, gives signature-invalid.

<!-- silent: fp, a relative clause closed by a comma, then one main verb phrase to the sentence end (slopvac-8l4.24.142) -->
A file that the lock does not pin, fails the check.

<!-- fires: tp, near miss: a shared subject runs a list of negatives after the comma -->
<!-- matches: does not pin -->
The loader does not pin, is not deterministic, and has no reproducibility guarantees.

<!-- fires: tp, near miss: the verb phrase after the comma is itself negative -->
The loader does not pin, is not deterministic.

<!-- fires: tp, a main clause goes on after the comma of a relative clause (slopvac-8l4.24.142) -->
The tool that we maintain does not pin, and neither does the runner.

<!-- fires: tp, near miss: a comma then a clause with its own subject -->
The project does not pin, the lock file does.

<!-- fires: tp, near miss: a comma then a clause with its own subject -->
The project does not pin, versions drift.

<!-- silent: fp, a bare label that opens a list (slopvac-sc49.56) -->
Out of scope:

- Deliberate tampering by a same-user attacker.

<!-- silent: fp, a bare label that opens a star-marker list -->
Excluded:

* Browser checks.

<!-- fires: known miss, kept for precision: the tagger reads blocks, not the bytes between them, so it takes at most a blank line and a bullet marker as adjacent; an ordered marker is longer -->
Excluded:

123. Browser checks.

<!-- silent: fp, an ordered marker without a blank line fits the 4-byte limit -->
Excluded:
1. Browser checks.

<!-- fires: tp, a main clause goes on after the comma -->
The project does not pin, and neither does the template.

<!-- fires: tp, a main clause goes on after the comma -->
The project does not pin, but the template does.

<!-- fires: tp, a main clause goes on after the comma -->
The tool does not pin, so versions drift.

<!-- fires: tp, a main clause goes on after the comma -->
It does not pin, however, the lock file does.

<!-- fires: tp, a main clause goes on after the comma -->
The step does not pin, the template pins.

<!-- fires: tp, a main clause goes on after the comma -->
The image did not pin, which let the base drift.

<!-- fires: tp, a main clause goes on after the comma -->
The workflow does not pin, then fails on a new release.

<!-- fires: tp, a main clause goes on after the comma -->
The script does not pin, because the tag moves.

<!-- fires: tp, a main clause goes on after the comma -->
The action does not pin, it floats.

<!-- fires: tp, a main clause goes on after the comma -->
The installer does not pin, we noticed.

<!-- fires: tp, an adverbial phrase goes on after the comma -->
The project does not pin, even under its strictest policy.

<!-- fires: tp, an adverbial phrase goes on after the comma -->
The workflow does not pin, despite the warning.

<!-- fires: known fp, a relative clause closes with a comma before its main verb -->
A version that the lock does not pin, resolves at install.

<!-- fires: known fp, a relative clause closes with a comma before its main verb -->
Any tag the workflow does not pin, moves on its own.

<!-- fires: known fp, a relative clause closes with a comma before its main verb -->
A file the cache does not pin, expires after a day.

<!-- fires: known fp, a relative clause closes with a comma before its main verb -->
Each action the job does not pin, runs at its latest tag.

<!-- fires: known fp, a relative clause closes with a comma before its main verb -->
The hash that the manifest does not pin, changes every build.

<!-- fires: known fp, a relative clause closes with a comma before its main verb -->
Every crate the lock did not pin, updated in the run.

<!-- fires: known fp, a relative clause closes with a comma before its main verb -->
A tool that CI does not pin, drifts.

<!-- fires: known fp, a relative clause closes with a comma before its main verb -->
A base image the build does not pin, gets the newest patch.

<!-- fires: known fp, a relative clause closes with a comma before its main verb -->
The plugin that the config does not pin, loads from main.

<!-- silent: fp, a bare label that opens a list (slopvac-sc49.56) -->
Excluded:

- Deliberate tampering by a same-user attacker.

<!-- silent: fp, a bare label that opens a list, in any case -->
EXCLUDED:

- Browser checks.

<!-- fires: near-miss, a thematic break between the label and the list -->
<!-- matches: Excluded -->
Excluded:

***

- Browser checks.

<!-- fires: near-miss, a paragraph between the label and the list -->
<!-- matches: Excluded -->
Excluded:

Browser checks stay out.

- Visual polish.

<!-- fires: near-miss, a table cell label followed by a top-level list -->
<!-- matches: Excluded -->
| Excluded: |
|---|

- Browser checks.

<!-- fires: near-miss, the label has text after the colon -->
<!-- matches: Excluded -->
Excluded: browser checks.

- Visual polish.
