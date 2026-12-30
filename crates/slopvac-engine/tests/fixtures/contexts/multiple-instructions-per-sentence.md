<!-- rule: core:ste-procedural.multiple-instructions-per-sentence -->

<!-- The owner rule review of 2026-12-24 (rule 54) allows exactly two commands joined by a comma
plus "then". The rule stays silent on that join and fires on a second ", then", on "and then",
and on "then" without a comma. Recall items, the shapes the closed pattern does not catch: a
third command after a ", then" pair when it joins with "and", its verb is not in the rule's
list and the clause after ", then" opens with an unlisted verb ("Open the console, then review
the file and archive the logs."), and a third command that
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

<!-- fires: tp, a third command after a ", then" pair: a listed verb opens the clause and "the" follows (slopvac-sc49.37) -->
<!-- matches: Open the console, then check the file and archive -->
Open the console, then check the file and archive the logs.

<!-- fires: tp, a third command after a ", then" pair with a code span as its object -->
<!-- matches: Run the job, then verify the output and publish -->
Run the job, then verify the output and publish `report.html`.

<!-- fires: tp, a third command after a ", then" pair with "every" as its determiner -->
<!-- matches: Stop the worker, then copy the data and validate -->
Stop the worker, then copy the data and validate every record.

<!-- silent: fn, recall item: the clause after ", then" opens with an unlisted verb -->
Open the console, then review the file and archive the logs.

<!-- silent: tn, "archive the server returned" is a noun and a relative clause, not a third command -->
Open the console, then compare the receipt and archive the server returned.

<!-- silent: tn, a determiner before "archive" makes it a noun -->
Open the console, then check the file and the archive.

<!-- silent: tn, "an archive of" is a noun phrase -->
Open the console, then check the file and an archive of the logs.

<!-- silent: tn, "log archive" is a compound noun -->
Open the console, then check the log archive and the backup.

<!-- silent: tn, no determiner or code span after "archive": a noun modifier -->
Open the console, then check the file size and archive size.

<!-- silent: tn, "check marks" and "archive dates" are nouns -->
Open the console, then verify the check marks and archive dates.

<!-- silent: tn, "the open issues" is a noun phrase -->
Open the console, then check the open issues and the archive.

<!-- silent: tn, "create" and "submit" modify the noun "buttons" -->
Open the console, then check the create and submit buttons.

<!-- silent: tn, "a restore of" is a noun phrase -->
Open the console, then check the file and a restore of the logs.

<!-- silent: tn, "replace" after "the" names a mode, not a command -->
Open the console, then select the replace and inspect modes.

<!-- fires: tp, two commands joined by "and then" -->
<!-- matches: Delete the stale branch and then -->
Delete the stale branch and then push the new tag.

<!-- silent: tn, one command per sentence -->
Delete the stale branch. Then push the new tag.
