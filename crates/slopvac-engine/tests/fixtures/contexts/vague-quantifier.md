<!-- rule: core:prose-inflation.vague-quantifier -->

<!-- silent: fp, a clause after when (docs/contract/policies.md) -->
The newest layer wins when several sources set a model.

<!-- silent: fp, a relative clause (docs/contract/policies.md:456) -->
A definition that several schemas share lives in `common.schema.json`.

<!-- silent: fp, the object of a preposition (docs/reference/cli.md:167) -->
Repeat for several fields.

<!-- silent: fp, a clause after if -->
If various sources disagree, the last one wins.

<!-- fires: tp, a subject with no count -->
Several files failed.

<!-- fires: tp, "tiny" with no count (docs/contract/policies.md:222) -->
The tiny cache stays warm.

<!-- fires: tp, "numerous" with no count -->
The run reports numerous warnings.

<!-- silent: fp, a conditional clause that holds the quantifier before its comma -->
If the client retries several requests, stop.

<!-- silent: fp, a conditional clause with a longer quantifier -->
Stop when a number of requests fail.

<!-- silent: fp, a clause after unless -->
Retry unless various checks fail.

<!-- fires: tp, the comma ends the conditional clause, so the main clause is vague -->
<!-- matches: several -->
If the client times out, it retries several requests.

<!-- fires: tp, a longer quantifier with no conditional clause -->
<!-- matches: a number of -->
The client retries a number of requests.

<!-- fires: tp, the conditional clause ends at "and", so the coordinated predicate is vague -->
<!-- matches: numerous -->
The tool logs when requested and raises numerous warnings.

<!-- fires: known fp, "and" also ends the conditional clause when it joins two subjects -->
<!-- matches: several -->
Stop when the client and several workers fail.

<!-- silent: fp, "tiny" after "of" describes a class of inputs (docs/contract/policies.md:222) -->
A body of tiny array elements decodes to about 70 bytes per counted byte.

<!-- silent: fp, "numerous" coordinated with another adjective describes a class (docs/contract/threat-model.md:409) -->
The index serves oversized or numerous documents.

<!-- fires: tp, "numerous" alone before a noun keeps the match -->
<!-- matches: numerous -->
The loader rejects numerous documents.

<!-- fires: tp, "tiny" before a noun with no "of" keeps the match -->
<!-- matches: tiny -->
The loader reads a tiny file.
