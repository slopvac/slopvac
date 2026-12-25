<!-- rule: core:docs-discipline.internal-refs -->

<!-- fires: tp, a plural that is not all capitals -->
<!-- matches: ADRs -->
Read the ADRs first.

<!-- fires: tp, a mixed-case numbered ADR id; history-internal-reference reads only capitals -->
<!-- matches: AdR -->
See AdR-12 for it.

<!-- fires: tp, a lower-case numbered ADR id -->
<!-- matches: adr -->
See adr-12 for it.

<!-- silent: fp, an all-caps numbered ADR id, which history-internal-reference reports -->
See ADR-12 for it.

<!-- silent: fp, an all-caps ADR id with a space before the number -->
See ADR 12 for it.

<!-- fires: tp, a bare all-caps ADR; the decision-record genre turns the rule off for records that name themselves -->
<!-- matches: ADR -->
Write an ADR for it.

<!-- fires: tp, a document that names decision records; only the decision-record genre silences it (MADR dde827:9) -->
<!-- matches: ADR -->
When crafting an ADR placeholders need to be replaced by real values.

<!-- fires: tp, a document that names its own record; only the decision-record genre silences it (Backstage edd43a:18) -->
<!-- matches: ADR -->
This ADR describes the default format of these descriptor files.

<!-- silent: fp, an all-caps word that holds the letters -->
The ADDR register holds the address.

<!-- silent: fp, an all-caps plural, which 2.x did not read either -->
Read the ADRS first.

<!-- silent: fp, the letters inside a longer all-caps word -->
Use the MADR template.

<!-- silent: fp, the letters at the start of a longer all-caps word -->
The ADRX field holds the id.

<!-- silent: fp, the abbreviation in the path of a visible URL -->
See <https://example.com/ADR> for the template.

<!-- silent: fp, the abbreviation in a link target -->
See [the template](https://example.com/ADR) for it.

<!-- silent: fp, the abbreviation in a code span -->
Set `ADR` to the record id.

<!-- silent: fp, the abbreviation as a file name -->
Open ADR.md to edit it.

<!-- fires: tp, the bare abbreviation at the end of a sentence -->
<!-- matches: ADR -->
Each change needs an ADR.

<!-- silent: fp, an all-caps spec path, which the flag for the bare abbreviation does not admit -->
SEE SPECS/004 FOR IT.

<!-- silent: fp, an all-caps design doc -->
Read the DESIGN DOC first.

<!-- silent: fp, an all-caps phrase around a function word -->
The size is set PER the SPEC.

<!-- fires: tp, a phrase that is only partly in capitals -->
<!-- matches: per the SPEC -->
The size is set per the SPEC.

<!-- silent: fp, the abbreviation in parentheses in the query of a bare URL -->
See https://example.org/?label=(ADR) for it.

<!-- silent: fp, the abbreviation in parentheses in the path of a bare URL -->
See https://example.org/(ADR) for it.

<!-- silent: fp, the abbreviation after a question mark in a bare URL -->
See https://example.org/path?ADR for it.

<!-- fires: tp, the bare abbreviation in parentheses in prose -->
<!-- matches: ADR -->
The record (ADR) is short.
