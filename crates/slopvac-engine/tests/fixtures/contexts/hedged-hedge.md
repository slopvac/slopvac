<!-- rule: core:prose-discipline.hedged-hedge -->

<!-- fires: known fp, "may" states what is permitted, but a thing as the subject cannot tell it from a guess (docs/testing-rust.md:68) -->
One fixture may serve several rows of the table.

<!-- silent: fp, "at most" is a bound (docs/guides/writing-plugins.md:49) -->
A plugin may hold at most 1 lock at a time.

<!-- fires: tp, "may help" and a vague quantifier hedge twice -->
The flag may help avoid certain failures.

<!-- fires: tp, "could" and "some of" hedge twice -->
This could potentially help reduce some of the noise.

<!-- fires: tp, two hedges in one phrase -->
The retry fires in some cases.

<!-- fires: tp, "may" before a verb that is not about permission is a hedge -->
<!-- matches: may cause several failures -->
The patch may cause several failures.

<!-- fires: known fp, "may use" states what is permitted, but a thing as the subject cannot tell it from a guess -->
A test may use several fixtures.

<!-- silent: fp, "may have as many" states a limit that the reader sets (React rendering-elements) -->
If you are integrating React into an existing app, you may have as many isolated root DOM nodes as you like.

<!-- fires: tp, "may have several" is a guess about effects -->
<!-- matches: may have several effects -->
The patch may have several effects.

<!-- fires: tp, "may contain" with a thing as its subject is a guess, not a permission -->
<!-- matches: may contain several invalid -->
The archive may contain several invalid entries.

<!-- silent: fp, "may" after a person states what is permitted -->
You may use several fixtures in one test.

<!-- silent: fp, a bracket of two or more comma-separated plural noun phrases names the cases (slopvac-8l4.24.141) -->
The full format falls back to a pretty row in some cases (wide lines, odd characters).

<!-- silent: fp, a bracket of two or more comma-separated plural noun phrases names the cases (slopvac-8l4.24.141) -->
The check skips a file in some cases (binary files, empty files, huge files).

<!-- fires: tp, near miss: instructions in the bracket name no case (slopvac-8l4.24.141) -->
<!-- matches: in some cases -->
The fallback runs in some cases (check logs, retry).

<!-- fires: tp, near miss: instructions with a determiner name no case (slopvac-8l4.24.141) -->
<!-- matches: in some cases -->
The fallback runs in some cases (review the logs, rerun the check).

<!-- fires: tp, near miss: an item that does not end in a plural noun names no case set -->
The full format falls back to a pretty row in some cases (wide lines, odd input).

<!-- fires: tp, near miss: clauses with a pronoun subject state outcomes, not cases -->
The fallback runs in some cases (it fails, it retries).

<!-- fires: tp, near miss: one word per item names no case -->
The full format falls back to a pretty row in some cases (rare, flaky).

<!-- fires: tp, near miss: an instruction to see a source is not a case list -->
The full format falls back to a pretty row in some cases (see wide lines, odd characters).

<!-- fires: tp, near miss: a single item has no list -->
The full format falls back to a pretty row in some cases (wide lines and odd characters).

<!-- fires: tp, one hedge that names no case -->
The full format falls back to a pretty row in some cases.

<!-- fires: tp, a bracket that lists no cases leaves the hedge unnamed -->
The fallback runs in some cases (see the logs).

<!-- fires: tp, a bracket that lists no cases leaves the hedge unnamed -->
In some cases the retry hides the error.

<!-- fires: tp, a bracket that lists no cases leaves the hedge unnamed -->
It fails in certain cases (rare).

<!-- fires: tp, a bracket that lists no cases leaves the hedge unnamed -->
The cache misses in many cases (see #12).

<!-- fires: tp, a bracket that lists no cases leaves the hedge unnamed -->
It stalls in most cases (for now).

<!-- fires: tp, a bracket that lists no cases leaves the hedge unnamed -->
The row wraps in some cases (wide lines).

<!-- fires: tp, a bracket that lists no cases leaves the hedge unnamed -->
It warns in some cases (

<!-- fires: tp, a bracket that lists no cases leaves the hedge unnamed -->
The check skips in some cases (the logs say why). It also retries, and logs.

<!-- fires: tp, a bracket that lists no cases leaves the hedge unnamed -->
It drops a row in some cases (see the docs; the issue).

<!-- fires: tp, a bracket that lists no cases leaves the hedge unnamed -->
The fallback runs in some cases (see the logs and the trace).

<!-- fires: tp, a bracket that lists no cases leaves the hedge unnamed -->
The fallback runs in some cases (see the logs, the trace).

<!-- fires: known fp, a bracket that lists cases with no marker: a conjunction alone does not tell a case list from an instruction (PR #1750 review) -->
It fails in certain cases (empty input or a closed pipe).

<!-- fires: known fp, the bracket skip covers `some` alone (PR #1750 review) -->
The cache misses in many cases (e.g. cold start and eviction).

<!-- fires: known fp, the bracket skip covers `some` alone (PR #1750 review) -->
It stalls in most cases (such as slow disks, full queues, lost locks).

<!-- silent: fp, a bracket that opens with e.g., such as, when or if names the cases -->
The row wraps in some cases ( e.g. wide lines, tabs ).

<!-- silent: fp, a bracket that opens with e.g., such as, when or if names the cases -->
It retries in some case (when a call times out or resets).

<!-- silent: fp, a bracket that opens with e.g., such as, when or if names the cases -->
The parser warns in some cases (if the file has tabs, CRs or a BOM).

<!-- silent: fp, a bracket that opens with e.g., such as, when or if names the cases -->
The check skips in some cases (for example a draft, a fork).

<!-- fires: known fp, the bracket skip covers `some` alone (PR #1750 review) -->
It falls back in certain cases (i.e. no TTY or NO_COLOR).

<!-- fires: known fp, the bracket skip covers `some` alone (PR #1750 review) -->
The import stops in many cases (namely a bad row, a lock).

<!-- silent: fp, a bracket that opens with e.g., such as, when or if names the cases -->
The run stops in some cases (where a lock is held).

<!-- silent: fp, a bracket that opens with e.g., such as, when or if names the cases -->
It fails in some cases (for instance an empty file).

<!-- fires: tp, a conjunction in a bracket is not a case list -->
The fallback runs in some cases (consult the logs and retry).

<!-- fires: tp, a conjunction in a bracket is not a case list -->
The fallback runs in some cases (consult the logs, then retry).

<!-- fires: tp, a marker later in the bracket does not open it -->
The cache misses in some cases (see the docs, e.g. the FAQ).

<!-- fires: tp, a case marker with no case after it -->
The fallback runs in some cases (e.g.).

<!-- silent: fp, a bracket that names the case -->
The fallback runs in some cases (e.g. when the cache is cold).

<!-- fires: tp, the bracket skip covers `some` alone -->
The fallback runs in many cases (e.g. when the cache is cold).
