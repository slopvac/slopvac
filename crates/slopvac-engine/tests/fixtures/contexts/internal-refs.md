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

<!-- fires: tp, an all-caps numbered ADR id, which history-internal-reference also reports -->
<!-- matches: ADR -->
See ADR-12 for it.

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
