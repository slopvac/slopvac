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

<!-- silent: originally inside a condition is current behaviour (review finding) -->
If the file was missing originally, the loader creates it.

<!-- silent: until a release inside a condition is current behaviour (review finding) -->
The updater waits until release 4 is available.

<!-- silent: a sentence-initial Originally, a dropped shape and a known miss -->
Originally, it accepted every path.

<!-- silent: until a marked version, a dropped shape and a known miss -->
Until release 4, the updater read plain text.

<!-- silent: back in a version, a dropped shape and a known miss -->
Back in 2.4, the gate had no score.

<!-- silent: in earlier versions, a dropped shape and a known miss -->
In earlier versions the cache sat in the home directory.

<!-- silent: at first with a modal, a past at-first false positive -->
At first, we had better keep both keys, or the importer will refuse the file.

<!-- silent: at first with a hyphenated subject, a past at-first false positive -->
At first, we used-car dealers receive the preliminary quote.

<!-- fires: at first, a pronoun and a closed past verb with a short object -->
At first, we kept every row.

<!-- fires: at first, an agent noun and a past verb (slopvac-sc49.33) -->
At first, the team shipped a stub.

<!-- fires: at first, a plural agent noun -->
At first, the maintainers wrote the parser.

<!-- silent: at first, a participle after an agent noun takes no object -->
At first, the team shipped to each site consists of two technicians.

<!-- silent: at first, a participle with an adverb -->
At first, the team shipped yesterday consists of two technicians.

<!-- silent: at first, a time phrase after the verb runs on past one word -->
At first, the team switched the week before rollout sees the legacy dashboard.

<!-- silent: at first, a present-tense verb after a noun subject -->
At first, the loader reads cached responses.

<!-- silent: at first, a present-tense pronoun clause -->
At first, we need a token.

<!-- silent: at first, the object runs on after one word -->
At first, the team kept the draft private until review.
