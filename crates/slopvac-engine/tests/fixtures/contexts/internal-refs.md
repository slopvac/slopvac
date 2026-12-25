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

<!-- silent: fp, a decision record that names decision records (MADR dde827:9) -->
When crafting an ADR placeholders need to be replaced by real values.

<!-- silent: fp, a decision record that names itself (Backstage edd43a:18) -->
This ADR describes the default format of these descriptor files.

<!-- silent: fp, an all-caps word that holds the letters -->
The ADDR register holds the address.

<!-- silent: fn, the bare all-caps ADR in prose, which the all-caps filter drops; a known recall gap (slopvac-sc49.35) -->
Write an ADR for it.
