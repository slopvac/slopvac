<!-- rule: core:prose-craft.spacing -->

<!-- silent: fp, a comment between two sentences keeps one space on each side -->
SDK_PY names its version. <!-- 3.0: a note --> This block installs it.

<!-- fires: tp, two spaces -->
SDK_PY names its version.  This block installs it.

<!-- fires: tp, two spaces after a comment are one more than the comment's own gap -->
Run the job. <!-- note -->  Then check the log.

<!-- fires: tp, a space entity after a comment's own gap is a second space -->
Run the job. <!-- note --> &#32;Then check the log.

<!-- silent: fp, one space on each side of the comment -->
Run the job. <!-- note --> Then check the log.

<!-- silent: fp, a comment and then a hard break leave one space -->
Run the job. <!-- note -->\
Then check the log.

<!-- fires: tp, two spaces before the comment -->
Run the job.  <!-- note --> Then check the log.

<!-- fires: tp, a space entity right after a comment is a second space, not the comment's gap -->
Run the job. <!-- note -->&#32;Then check the log.

<!-- fires: tp, a hex space entity right after a comment is a second space -->
Run the job. <!-- note -->&#x20;Then check the log.

<!-- silent: fp, a no-break space entity is not an ASCII space -->
Run the job. <!-- note -->&nbsp;Then check the log.
