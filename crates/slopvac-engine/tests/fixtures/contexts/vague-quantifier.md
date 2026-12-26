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

<!-- The r1 table: each sentence pins one boundary of the class. -->

<!-- fires: tp, huge after of, before a measured noun -->
<!-- matches: huge -->
The run saw a series of huge spikes.

<!-- fires: tp, numerous after and, in a measured report -->
<!-- matches: numerous -->
The run logged one error and numerous warnings.

<!-- fires: tp, massive before a claim noun -->
<!-- matches: massive -->
The patch brings a massive improvement.

<!-- fires: tp, massive after of, before a claim noun -->
<!-- matches: massive -->
The team saw a series of massive gains.

<!-- fires: tp, vast before majority -->
<!-- matches: vast -->
The benchmark shows a vast majority of passes.

<!-- fires: tp, numerous after and, before a claim noun -->
<!-- matches: numerous -->
The release fixed bugs and numerous regressions.

<!-- fires: tp, enormous after of, before a measured noun -->
<!-- matches: enormous -->
The run produced dozens of enormous delays.

<!-- fires: tp, huge after of, before a claim noun -->
<!-- matches: huge -->
The report lists a set of huge wins.

<!-- fires: tp, numerous after or, before a measured noun -->
<!-- matches: huge | numerous -->
The run reported huge or numerous spikes.

<!-- fires: tp, tiny at a sentence opening -->
<!-- matches: Tiny -->
Tiny regressions add up.

<!-- silent: tiny after of names a class of input -->
A stream of tiny messages fills the queue.

<!-- silent: tiny files after of names a class of input -->
Thousands of tiny files slow the scan.

<!-- silent: huge files after of names a class of input -->
A list of huge files exhausts the budget.

<!-- silent: enormous payloads after of names a class of input -->
An attacker sends a batch of enormous payloads.

<!-- silent: numerous after or names a class of input -->
The scanner refuses deep or numerous nested blocks.

<!-- silent: massive objects after of names a class of input -->
A tree of massive JSON objects stalls the parser.

<!-- silent: numerous requests after or names a class of input -->
The limit covers large or numerous requests.

<!-- silent: vast archives after of names a class of input -->
A sequence of vast archives fills the disk.

<!-- silent: huge strings after of names a class of input -->
The guard caps a body of huge strings.

<!-- silent: numerous lines after or names a class of input -->
The decoder handles long or numerous lines.
