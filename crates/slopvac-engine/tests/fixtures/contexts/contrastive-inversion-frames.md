<!-- rule: core:ai-tells-structure.contrastive-inversion-frames -->

<!-- fires: tp, the existing it-is-not frame -->
It's not a linter, it's a review partner.

<!-- fires: tp, a leading negation with but (owner 2026-12-24, rule 86) -->
<!-- matches: Not a linter, but -->
Not a linter, but a review partner.

<!-- fires: tp, a leading negation with a clause before but -->
<!-- matches: Not because it is fast, but -->
Not because it is fast, but because it is predictable.

<!-- silent: fp, a status participle before but, then what still works -->
Not found, but the cache has a copy.

<!-- silent: fp, a lone participle before but -->
Not loaded, but cached.

<!-- fires: tp, a bare noun from the closed list before but (owner 2026-12-24, slopvac-sc49.4) -->
<!-- matches: Not speed, but -->
Not speed, but determinism.

<!-- fires: tp, a leading negation with a bare comma and a determiner on each side -->
<!-- matches: Not a linter, a review partner -->
Not a linter, a review partner.

<!-- fires: tp, a bare noun from the closed list before a bare comma (slopvac-sc49.4) -->
<!-- matches: Not speed, determinism -->
Not speed, determinism.

<!-- silent: fp, an irregular participle and a follow-up step after a bare comma -->
Not found, retrying.

<!-- silent: fp, a status adjective and an instruction after a bare comma -->
Not ready, retry later.

<!-- silent: fp, a status fragment and a full clause after a bare comma -->
Not a directory, a file is expected.

<!-- silent: fp, a status cell and an independent outcome, not a contrast (docs/contract/plugin-protocol.md:656) -->
| Case | Trigger | Outcome |
| - | - | - |
| H5 | Plugin returns a version outside the host range. | Not loaded, both ranges printed. (V4) |

<!-- silent: fp, a lone participle and an independent outcome in prose -->
Not loaded, both ranges printed.

<!-- fires: tp, a leading negation split into two fragments that make one claim -->
<!-- matches: Not a linter. A review partner -->
Not a linter. A review partner.

<!-- fires: tp, a bare noun from the closed list split into two fragments (slopvac-sc49.4) -->
<!-- matches: Not speed. Determinism -->
The design goal? Not speed. Determinism.

<!-- silent: fp, a listed noun and an instruction in the next sentence (PR review r1) -->
Not power. Try another cable.

<!-- silent: fp, a listed noun and a one-word instruction -->
Not power. Restart.

<!-- silent: fp, a listed noun and a two-word instruction -->
Not tooling. Run it.

<!-- silent: fp, a listed noun and a three-word instruction -->
Not hope. Replug the cable.

<!-- silent: fp, a listed noun and a one-word imperative with an exclamation mark (PR review r2) -->
Is it a power issue? Not power. Focus!

<!-- silent: fp, a listed noun and an answer word that is also a verb -->
Not tooling. Practice!

<!-- silent: fp, a listed noun and a one-word imperative that is also a noun -->
Not luck. Design.

<!-- silent: fp, a listed noun and a one-word imperative -->
Not hope. Trust.

<!-- silent: fp, a listed noun and a noun used as a one-word instruction with an exclamation mark (PR review r3) -->
Was it power? Not power. Patience! Wait for the startup trace before drawing a conclusion.

<!-- silent: fp, a listed noun and an exhortation noun after a full stop -->
Not speed. Patience.

<!-- silent: fp, a listed noun and an exhortation noun after a bare comma -->
Not speed, patience.

<!-- fires: tp, a listed answer that ends in an exclamation mark (slopvac-sc49.53) -->
<!-- matches: Not tooling. Rigor -->
Not tooling. Rigor!

<!-- fires: tp, a listed answer with an exclamation mark after a bare comma -->
<!-- matches: Not hope, consistency -->
Not hope, consistency!

<!-- fires: tp, an exclaimed answer in a second fragment -->
<!-- matches: Not speed. Determinism -->
Not speed. Determinism!

<!-- silent: fp, a listed answer as a question asks rather than states -->
Not speed, determinism?

<!-- silent: fp, a listed noun and an instruction after a bare comma (PR review r2) -->
Not power, try another cable.

<!-- silent: fp, a listed noun and a one-word imperative after a bare comma -->
Not power, focus!

<!-- silent: fp, a listed noun and a two-word instruction after a bare comma -->
Not speed, process it.

<!-- silent: fp, a status and an instruction (PR #1720 review) -->
Not loaded. Retry.

<!-- silent: fp, an irregular participle and an instruction -->
Not found. Retry.

<!-- silent: fp, a status fragment and a full sentence with a determiner -->
Not a directory. A file is expected.

<!-- silent: fp, the second fragment does not repeat the determiner -->
Not a directory. The path exists.

<!-- silent: fp, a negated quantifier states a real limit -->
Not every rule applies, but most do.

<!-- silent: fp, the clause after the comma is a full instruction -->
Not sure which mode to pick, so run the default first.

<!-- silent: fp, a full sentence follows the negated fragment -->
Not supported. The parser rejects YAML input with exit 2.

<!-- silent: fp, the negation is inside the sentence -->
The parser does not read YAML, but it reads JSON.

<!-- silent: fp, a status word in a table cell (stacklok permissions-and-posture.before.md:48) -->
| Mode | Command substitution |
| - | - |
| `plan` | Not applicable, read-only |

<!-- silent: fp, a status word before a real alternative -->
Not required, but recommended for large trees.

<!-- fires: tp, another abstraction from the closed list, with a two-word answer -->
<!-- matches: Not features, fewer surprises -->
Not features, fewer surprises.

<!-- silent: fp, a bare word outside the closed list before a bare comma -->
Not cached, fetched again.

<!-- silent: fp, a noun from the closed list used as a modifier -->
Not performance tuned, so expect a slow first run.

<!-- silent: fp, a full sentence follows the fragment of a listed noun -->
Not luck. The retry loop handles a dropped connection.

<!-- silent: fp, a hyphenated word that starts with a listed noun -->
Not speed-tested, retry later.

<!-- fires: tp, a bare noun about form and a listed answer after a bare comma (slopvac-sc49.47) -->
<!-- matches: Not syntax, semantics -->
Not syntax, semantics.

<!-- fires: tp, a bare noun about form and a listed answer in a second fragment -->
<!-- matches: Not words. Meaning -->
Not words. Meaning.

<!-- silent: fp, a noun about form and an instruction after a bare comma -->
Not syntax, check the schema.

<!-- fires: tp, a listed answer and first in a second fragment (slopvac-sc49.48) -->
<!-- matches: Not speed. Predictability first -->
Not speed. Predictability first.

<!-- fires: tp, a modifier and a listed noun in a second fragment -->
<!-- matches: Not speed. Sound engineering -->
Not speed. Sound engineering.

<!-- silent: fp, an instruction with first after a listed noun -->
Not power. Check first.

<!-- silent: fp, a modifier and a word outside the list, an interjection -->
Not power. Good thinking.

<!-- fires: tp, a modifier and a listed noun after a bare comma (slopvac-sc49.51) -->
<!-- matches: Not speed, sound engineering -->
Not speed, sound engineering.

<!-- fires: tp, a modifier and a listed answer after a bare comma -->
<!-- matches: Not tooling, good habits -->
Not tooling, good habits.

<!-- fires: tp, a listed answer and first after a bare comma -->
<!-- matches: Not speed, clarity first -->
Not speed, clarity first.

<!-- silent: fp, an instruction with first after a bare comma -->
Not power, check first.

<!-- fires: tp, a modifier marks an answer that is also a verb as a noun (slopvac-sc49.50) -->
<!-- matches: Not features. Good design -->
Not features. Good design.

<!-- fires: tp, a modifier and an answer that is also a verb after a bare comma -->
<!-- matches: Not talent, deliberate practice -->
Not talent, deliberate practice.

<!-- silent: fp, a modifier and a verb with an object, an instruction -->
Not power. Better focus the beam.

<!-- silent: fp, a noun about form before but and an instruction -->
Not syntax, but check the schema anyway.

<!-- silent: fp, a noun about form and a quantifier that opens an instruction -->
Not syntax, more later.

<!-- silent: fp, a quantifier answer with an exclamation mark -->
Not power, more later!

<!-- silent: fp, a punctuation cluster that asks a question -->
Not speed, determinism!?

<!-- silent: fp, better before a word that is also a verb, an instruction -->
Not power. Better focus! The target is moving.

<!-- silent: fp, a dot inside a filename after a listed answer in a second fragment -->
Not style. Meaning.md describes the schema.

<!-- silent: fp, a dot inside a filename after a listed answer after a bare comma -->
Not syntax, semantics.yaml holds the definitions.

<!-- silent: fp, a dot inside a filename after a modifier and a listed answer -->
Not speed. Sound engineering.md lists the checks.

<!-- silent: fp, a dot inside a version number after a quantifier answer -->
Not power, more 1.5 release notes follow.

<!-- silent: fp, a question cluster that starts with a dot after a quantifier answer -->
Not power, more later...?
