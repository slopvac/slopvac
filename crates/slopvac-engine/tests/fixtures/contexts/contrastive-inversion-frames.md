<!-- rule: core:ai-tells-structure.contrastive-inversion-frames -->

<!-- fires: tp, the existing it-is-not frame -->
It's not a linter, it's a review partner.

<!-- fires: tp, a leading negation with but (owner 2026-12-24, rule 86) -->
<!-- matches: Not a linter, but -->
Not a linter, but a review partner.

<!-- fires: tp, a leading negation with a bare comma -->
<!-- matches: Not speed, determinism -->
Not speed, determinism.

<!-- silent: fp, a status cell and an independent outcome, not a contrast (docs/contract/plugin-protocol.md:656) -->
| Case | Trigger | Outcome |
| - | - | - |
| H5 | Plugin returns a version outside the host range. | Not loaded, both ranges printed. (V4) |

<!-- silent: fp, a lone participle and an independent outcome in prose -->
Not loaded, both ranges printed.

<!-- fires: tp, a leading negation split into two fragments that make one claim -->
<!-- matches: Not a linter. A review partner -->
Not a linter. A review partner.

<!-- fires: tp, two one-word fragments -->
<!-- matches: Not speed. Determinism -->
The design goal? Not speed. Determinism.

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
