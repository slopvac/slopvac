<!-- rule: core:docs-discipline.history-narration -->

<!-- fires: plain body prose -->
# Permission modes

Sessions created without a mode previously started in `default`.

<!-- silent: labelled versioned callout -->
# Permission modes

A session created without a mode starts in the server's default mode.

:::info[Changed in v2.0]

Sessions created without a mode previously started in `default`. Pass an explicit mode if your client depends on that.

:::

<!-- fires: prose after a versioned callout -->
# Permission modes

:::info[Changed in v2.0]

Pass an explicit mode if your client depends on the change.

:::

Sessions created without a mode previously started in `default`.

<!-- fires: unlabelled callout -->
# Permission modes

:::info[Note]

Sessions created without a mode previously started in `default`.

:::

<!-- silent: upgrade section (Stacklok before) -->
# Permission modes

## Upgrade from the posture model

Earlier releases fixed allow-all for the whole process with `--posture`.

- **Sessions created without a mode** start in the server's default mode. Previously, a gRPC session created without a mode started in `default`.

<!-- fires: "previously" in a body section, next to earlier-releases wording -->
# Permission modes

## Sessions

Earlier releases fixed allow-all for the whole process. Sessions previously started in `default`.

<!-- fires: example 1, bad -->
The loader was previously named the resolver.

<!-- silent: example 1, good -->
The loader resolves paths.

<!-- fires: example 2, bad -->
The config format used to be YAML.

<!-- silent: example 2, good -->
The config format is TOML.

<!-- fires: example 3, bad -->
We switched from polling to events.

<!-- silent: example 3, good -->
The loader listens for file events.

<!-- fires: example 4, bad -->
Originally, the loader read every file.

<!-- silent: example 4, good -->
The loader reads the files that changed.

<!-- fires: example 5, bad -->
Back in 2.4, the gate had no score.

<!-- silent: example 5, good -->
The gate reports a score from 0 to 100.

<!-- fires: example 6, bad -->
In earlier versions the cache sat in the home directory.

<!-- silent: example 6, good -->
The cache sits in the project directory.

<!-- fires: example 7, bad -->
Until version 3, the flag took a path.

<!-- silent: example 7, good -->
The flag takes a glob.

<!-- silent: until a quantity is not a version -->
The receiver buffers until 2.5 MiB of data is available.

<!-- fires: until release and a number -->
<!-- matches: Until release 3 -->
Until release 3, the flag took a path.

<!-- fires: originally at the start of a sentence, owner probe -->
<!-- matches: Originally -->
Originally, the loader read every file.

<!-- silent: originally before a participle describes runtime state -->
The cache returns the originally requested URL.

<!-- fires: back in a bare version, owner probe -->
<!-- matches: Back in 2.4 -->
Back in 2.4, the gate had no score.

<!-- silent: until a version series has no version marker -->
Until 2.x, the flag took a path.

<!-- silent: at first glance is not a delta -->
At first glance the two flags look alike.

<!-- silent: at first without a comma is not a lead-in -->
The key ends at first colon.

<!-- silent: is originally sent is runtime state -->
The resulting message might not be the same as what is originally sent.

<!-- silent: until a bare dotted version has no version marker -->
Until 2.4, the gate had no score.

<!-- silent: until a count is not a version -->
Wait until 5 retries fail.

<!-- silent: back in a duration is not a version -->
The worker comes back in 2 seconds.

<!-- silent: back in a dotted duration is not a version -->
The worker comes back in 2.5 seconds.

<!-- silent: at first in a procedure is the first step -->
At first, the client receives a challenge.

<!-- silent: at first before a present-tense step -->
At first, the server sends a signed nonce.

<!-- silent: at first before a pronoun and a past verb, a known miss (slopvac-sc49.33) -->
At first, we kept every row.

<!-- silent: at first before a participial adjective and a present-tense verb -->
At first, the cached response is stale.

<!-- silent: at first before a failed adjective and a present-tense verb -->
At first, the failed job is retried.

<!-- silent: at first before a closed adjective and a present-tense verb -->
At first, the closed issue is hidden.

<!-- silent: at first before a named adjective and a present-tense verb -->
At first, the named file is the config.

<!-- silent: at first before a signed adjective after an article -->
At first, a signed nonce is required.

<!-- silent: at first before a possessive and a participial adjective -->
At first, our parsed config is empty.

<!-- silent: at first before a determiner and a participial adjective -->
At first, this cached value is empty.

<!-- silent: at first before a reduced relative clause and a present-tense verb -->
At first, the file named config is read.

<!-- silent: at first before a two-word noun phrase is ambiguous, so the error rule stays silent -->
At first, the cached response was stale.

<!-- silent: at first before a noun subject is not a pronoun subject, so the error rule stays silent -->
At first, the response was stale.

<!-- silent: at first before a noun and a regular -ed form is ambiguous, so the error rule stays silent -->
At first, the loader skipped blank lines.

<!-- silent: at first before an agent noun is not a pronoun subject, so the error rule stays silent -->
At first, the team shipped a stub.

<!-- silent: at first before a participle and the adverbial one by one, with keep as the main verb -->
At first, the developers migrated one by one keep their existing permissions.

<!-- silent: at first before a participle and the adverbial the week before, with sees as the main verb -->
At first, the team switched the week before rollout sees the legacy dashboard.

<!-- fires: originally needs no verb, so a participial adjective after it changes nothing -->
<!-- matches: Originally -->
Originally, the cached file is stale.

<!-- silent: at first before a participle and a two-word noun -->
At first, the old cached index file is stale.

<!-- silent: at first before a noun, an -ed form and a relative clause is ambiguous -->
At first, the loader dropped rows that are empty.

<!-- silent: at first before a pronoun, an -ed verb and a relative clause, a known miss (slopvac-sc49.33) -->
At first, we kept rows that are empty.

<!-- silent: at first before a noun, a present-tense verb and an -ed adjective in the object -->
At first, the loader reads cached responses.
