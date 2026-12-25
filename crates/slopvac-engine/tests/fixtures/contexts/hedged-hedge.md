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

<!-- silent: fp, one hedge whose cases are listed in brackets -->
The full format falls back to a pretty row in some cases (wide lines, odd characters).

<!-- fires: tp, one hedge that names no case -->
The full format falls back to a pretty row in some cases.
