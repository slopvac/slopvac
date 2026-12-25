<!-- rule: core:prose-craft.negative-requirement -->

<!-- silent: fp, a description of behaviour, and the match crossed two clauses (docs/engineering.md:167) -->
The job does not check titles, and a merge group runs the check without a token.

<!-- silent: fp, a description of behaviour (docs/journeys/J05-config/journey.md:50) -->
The base config does not merge in unless the file lists it.

<!-- silent: fp, the match would join two independent clauses -->
You must not deploy and the mirror starts without a token.

<!-- silent: fp, "never" with a third-person verb is a guarantee, not a requirement (docs/design/binary-inputs.md:128) -->
So its text never disappears without a notice.

<!-- fires: tp, a bare imperative after never keeps the match -->
<!-- matches: Never delete the cache without -->
Never delete the cache without a backup.

<!-- fires: tp, one clause with a compound verb keeps the match -->
<!-- matches: must not push and merge without -->
You must not push and merge without a review.

<!-- fires: tp, a prohibition with must not -->
<!-- matches: must not write to the cache unless -->
A plugin must not write to the cache unless it holds the lock.

<!-- fires: tp, "cannot" states what is required -->
You cannot deploy without a token.

<!-- fires: tp, never -->
Never push to the branch without a review.

<!-- fires: tp, "don't" after "but" is an instruction (rust-by-example, error/multiple_error_types) -->
Swallow the error, but don't do that unless you have a fallback.

<!-- fires: tp, "(please don't" is an instruction (rust-by-example) -->
You can `unwrap` them as well (please don't
do that unless it's a test or quick prototype).

<!-- fires: tp, a determiner after "and" starts a coordinated object, not a new clause -->
<!-- matches: cannot deploy the API and the worker without -->
You cannot deploy the API and the worker without a token.

<!-- fires: tp, a plural noun after "and the" is still a coordinated object -->
<!-- matches: cannot deploy the API and the workers without -->
You cannot deploy the API and the workers without a token.

<!-- The r1 table: each sentence pins one boundary of the class. -->

<!-- fires: tp, a bare imperative never at a sentence opening, its verb ending in -us -->
<!-- matches: Never focus on latency without -->
Never focus on latency without checking throughput.

<!-- fires: tp, a bare imperative never, its verb ending in -ss -->
<!-- matches: Never pass a token without -->
Never pass a token without a scope.

<!-- fires: tp, a bare imperative never with process -->
<!-- matches: Never process a batch without -->
Never process a batch without a lock.

<!-- fires: tp, an imperative never that opens a list item -->
<!-- matches: Never merge unless -->
- Never merge unless the build passes.

<!-- fires: tp, never after please -->
<!-- matches: never merge without -->
Please never merge without a review.

<!-- fires: tp, never after a modal -->
<!-- matches: never push without -->
You must never push without a review.

<!-- fires: tp, never after should -->
<!-- matches: never deploy unless -->
You should never deploy unless the tests pass.

<!-- fires: tp, never after the reader as subject -->
<!-- matches: never deploy without -->
You never deploy without a review.

<!-- fires: tp, never after to -->
<!-- matches: never rotate keys without -->
Remember to never rotate keys without a window.

<!-- fires: tp, an imperative never coordinated with and -->
<!-- matches: never delete the cache without -->
Check the lock and never delete the cache without a backup.

<!-- fires: tp, an imperative never after an opening clause -->
<!-- matches: never delete it without -->
If the lock is held, never delete it without a backup.

<!-- fires: tp, an imperative never that opens a later sentence -->
<!-- matches: Never run it without -->
The loader is small. Never run it without a lease.

<!-- silent: never between a subject and an adverb with a verb is a guarantee -->
The loader never silently retries without a new lease.

<!-- silent: never after a subject is a guarantee -->
The cache never expires unless the owner deletes it.

<!-- silent: never after a plural subject is a guarantee -->
Workers never retry without a lease.

<!-- silent: never after a pronoun subject is a guarantee -->
When it starts, it never retries without a lease.

<!-- silent: never coordinated after a subject, with a third-person verb -->
The loader retries and never stops without a lease.

<!-- silent: never after then, with a third-person verb -->
The job starts, then never exits without a report.

<!-- silent: never after a comma, with a third-person verb -->
The loader, by design, never retries without a lease.

<!-- silent: never with an adverb before a third-person verb -->
The parser never actually allocates without a budget.

<!-- silent: never after we states the project's guarantee -->
We never store keys without encryption.

<!-- silent: never after will is a prediction -->
The daemon will never restart without a signal.
