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

<!-- silent: fp, an all-caps phrase that the 2.x all-caps filter dropped; only the bare ADR is exempt from it -->
Open DESIGN DOCUMENTS to continue.

<!-- silent: fp, the abbreviation after a tilde in the query of an autolink, which Markdown keeps as visible text -->
See <https://example.org/?label=~ADR> for it.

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

<!-- silent: fp, the abbreviation after a tilde in the query of a bare URL -->
See https://example.org/?label=~ADR for it.

<!-- silent: fp, the abbreviation in quotes in the query of a bare URL -->
See https://example.org/?q="ADR" for it.

<!-- silent: fp, the abbreviation as the user of an email autolink -->
Mail <ADR@example.com> for it.

<!-- silent: fp, the abbreviation in a fenced code block -->
```text
ADR
```

<!-- silent: fp, the abbreviation that starts a longer all-caps phrase -->
The ADR REVIEW BOARD meets on Monday.

<!-- silent: fp, the abbreviation inside an all-caps sentence -->
SUBMIT THE ADR BEFORE YOU MERGE.

<!-- silent: fp, an all-caps phrase around function words -->
The size is AS SPECIFIED IN the table.

<!-- fires: tp, the bare abbreviation in a heading -->
<!-- matches: ADR -->
## ADR process

<!-- fires: tp, the bare abbreviation in the text of a link -->
<!-- matches: ADR -->
Read [the ADR](https://example.com/records) first.

<!-- silent: fp, the abbreviation in double quotes, which the quotation exception skips -->
Call the record an "ADR" here.

<!-- fires: tp, the bare abbreviation before a colon -->
<!-- matches: ADR -->
ADR: a record of one decision.

<!-- fires: tp, the bare abbreviation before a possessive -->
<!-- matches: ADR -->
The ADR's status is set.

<!-- fires: tp, the bare abbreviation in emphasis -->
<!-- matches: ADR -->
Write **ADR** in the title.

<!-- fires: tp, the bare abbreviation that starts a sentence -->
<!-- matches: ADR -->
ADR files live next to the code.

<!-- fires: tp, the bare abbreviation before a comma -->
<!-- matches: ADR -->
Read the ADR, then merge.

<!-- fires: tp, the bare abbreviation before a question mark -->
<!-- matches: ADR -->
Is this an ADR?

<!-- fires: tp, the bare abbreviation before a lower-case word -->
<!-- matches: ADR -->
Each ADR names one decision.

<!-- fires: tp, the bare abbreviation in single quotes -->
<!-- matches: ADR -->
Call the record an 'ADR' here.

<!-- fires: tp, the bare abbreviation after a mixed-case word -->
<!-- matches: ADR -->
Open the Team ADR folder.
