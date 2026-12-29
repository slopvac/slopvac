<!-- rule: core:ste-procedural.multiple-instructions-per-sentence -->

<!-- The owner rule review of 2026-12-24 (rule 54) allows exactly two commands joined by a comma
plus "then". The rule stays silent on that join and fires on a second ", then", on "and then",
and on "then" without a comma. Recall items, the shapes the closed pattern does not catch: a
third command after a ", then" pair when it joins with "and" and its verb is not in the rule's
list ("Open the console, then check the file and archive the logs."), and a third command that
a plain sentence or a semicolon separates. A comma-separated third command before ", then" is
caught only when its verb is in the list and the sentence does not open with a condition or
place word such as "If" or "In". -->

<!-- silent: tn, two commands joined by ", then" -->
Open the dialog, then select Save.

<!-- silent: tn, two commands joined by ", then" -->
Delete the stale branch, then push the new tag.

<!-- silent: tn, two commands joined by ", then" -->
Run the job, then verify it.

<!-- silent: tn, two commands joined by ", then" -->
Select Save, then click Close.

<!-- silent: tn, two commands joined by ", then" -->
Type the name, then confirm.

<!-- silent: tn, two commands joined by ", then" -->
Run `make build`, then deploy it.

<!-- silent: tn, two commands joined by ", then" -->
Show the user the target, then recommend the upgrade.

<!-- silent: tn, two commands joined by ", then" -->
Open the dialog, then select Save (or, on macOS, Done).

<!-- fires: tp, three commands joined by two ", then" -->
<!-- matches: Open the dialog, then select Save, then -->
Open the dialog, then select Save, then click Close.

<!-- fires: tp, a third command with a listed verb after a ", then" pair -->
<!-- matches: Open the console, then check the file and delete -->
Open the console, then check the file and delete the logs.

<!-- fires: tp, a comma-separated listed command before ", then" makes three commands -->
<!-- matches: Open the console, check the file, then -->
Open the console, check the file, then delete the logs.

<!-- silent: tn, an opening condition is no command, so the sentence joins two commands -->
If the job fails, check the log, then retry it.

<!-- silent: tn, an opening place phrase is no command, so the sentence joins two commands -->
In the console, stop the job, then start it.

<!-- fires: tp, "then" without a comma is not the allowed join -->
<!-- matches: Run the job then -->
Run the job then verify it.

<!-- silent: tn, a colon before "then" closes a condition, not a second command -->
If the status is red: then retry the job.

<!-- fires: tp, a third command after a ", then" pair (slopvac-sc49.37) -->
<!-- matches: Open the console, then check the file and archive -->
Open the console, then check the file and archive the logs.

<!-- fires: tp, another third command after a ", then" pair -->
<!-- matches: Open the console, then copy the file and upload -->
Open the console, then copy the file and upload the copy.

<!-- silent: tn, a noun phrase after "and" is no third command -->
Open the console, then check the file and the upload logs.

<!-- silent: tn, a noun after "and" that shares a stem with a listed verb -->
Open the console, then check the archive and the validation rules.

<!-- fires: tp, two commands joined by "and then" -->
<!-- matches: Delete the stale branch and then -->
Delete the stale branch and then push the new tag.

<!-- silent: tn, one command per sentence -->
Delete the stale branch. Then push the new tag.
