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

<!-- fires: known fp, a relative clause that closes with a comma: a closed test for it needs a variable-length lookbehind (PR #1750 review) -->
A key that the trust store does not pin, gives signature-invalid.

<!-- silent: fp, a bare label that opens a list -->
Out of scope:

- Deliberate tampering by a same-user attacker.

<!-- fires: tp, a label with the inventory on the same line -->
Out of scope: browser checks and visual polish.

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

<!-- fires: tp, a bare label that opens a paragraph, not a list -->
Excluded:

Browser checks and visual polish.

<!-- silent: fp, a bare label that opens an ordered list -->
Not included:

1. Deliberate tampering by a same-user attacker.

<!-- silent: fp, a list item label that opens a nested list -->
- Excluded:
  - Deliberate tampering by a same-user attacker.

<!-- fires: tp, a list item label with a sibling item after it -->
- Excluded:
- Deliberate tampering by a same-user attacker.

<!-- fires: tp, a list item label whose sibling item holds only a nested list -->
- Excluded:
- - Deliberate tampering by a same-user attacker.

<!-- fires: tp, a label before a list in a block quote it is not in -->
Excluded:

> - Deliberate tampering by a same-user attacker.

<!-- fires: tp, a quoted label before a list in another block quote -->
> Excluded:

> - Deliberate tampering by a same-user attacker.

<!-- silent: fp, a quoted label that opens a list in the same block quote -->
> Excluded:
>
> - Deliberate tampering by a same-user attacker.
