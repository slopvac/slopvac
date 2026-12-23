| ID | Setup | Expected |
|---|---|---|
| H27 | Edit in a fixer result outside its finding span, with a missing finding index, with an index past the findings, and a whole-file edit. | The whole document's edits are rejected as `plugin-output-invalid`. Nothing is applied. Other documents stand. |
