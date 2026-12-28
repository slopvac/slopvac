<!-- rule: core:ai-tells-structure.negative-guarantee-core -->

<!-- fires: tp, a bare guarantee with nothing that enforces it -->
The agent never edits the lockfile.

<!-- silent: fp, the sentence names the hook that enforces it (enforced-invariant skip) -->
The agent never edits the lockfile because the hook rejects it.

<!-- fires: tp, the enforcement verb is negated, so nothing enforces the guarantee -->
The agent never edits the lockfile, and no hook rejects it.

<!-- silent: fp, the sentence states who may act (requirement skip) -->
The importer never deletes rows; only an admin role can.

<!-- fires: tp, a requirement in the sentence before is outside the tag -->
The agent must run in CI. It never edits the lockfile.

<!-- silent: fp, never to reports an instruction (kubernetes corpus shape, pattern) -->
The Pod anti-affinity rule tells the scheduler never to place two replicas on one node.

<!-- silent: fp, never before a modal is a modal guarantee (pydantic corpus shape, pattern) -->
The decorator is no type system; it never will be.

<!-- fires: known gap fp, the explanation is in the sentence before (django corpus shape) -->
SET handlers are always terminal. They never cascade to more deletes.

<!-- silent: fp, the next sentence of the paragraph names the mechanism -->
The index never grants access. The server rejects every grant.

<!-- fires: tp, the next sentence names no mechanism -->
The index never grants access. It is a plain file.

<!-- silent: fp, a line under an Expect label is a requirement -->
**Expect (negative):** the index never grants access.

<!-- fires: tp, the next sentence enforces something else (the lockfile is not its subject or object) -->
The agent never edits the lockfile. The UI rejects theme names.

<!-- silent: fp, the next sentence names the lockfile as what it enforces -->
The agent never edits the lockfile. A hook rejects every edit to the lockfile.

<!-- silent: fp, the next sentence refers back with a pronoun -->
The agent never edits the lockfile. A hook rejects it.

<!-- silent: fp, the sentence before names the hook that enforces it -->
A hook rejects every edit to the lockfile. The agent never edits the lockfile.

<!-- fires: tp, the enforced grant has no target, and the guarantee names access -->
The server rejects every grant. The index never grants access.

<!-- fires: tp, the sentence before enforces something else -->
The UI rejects theme names. The agent never edits the lockfile.

<!-- fires: tp, the enforcement is two sentences before -->
A hook rejects every edit to the lockfile. The agent runs in CI. It never edits the lockfile.

<!-- fires: tp, the sentence before enforces the same action on another object (review r1) -->
A hook rejects edits to the cache. The agent never edits the lockfile.

<!-- fires: tp, `any IP` is not the guarantee's `an IP` token for token (review r5) -->
A policy prevents logging any IP. The agent never logs an IP.

<!-- fires: tp, `any address` is not the guarantee's `addresses` token for token -->
A policy prevents logging any address. The agent logs no addresses.

<!-- fires: tp, prior enforcement names the object in the plural, not the guarantee's singular -->
A hook rejects edits to lockfiles. The agent never edits the lockfile.

<!-- fires: tp, the guarantee's pronoun object is not the enforced target -->
A hook rejects every edit to the lockfile. The agent never edits it.

<!-- fires: tp, the enforced target is the agent, the guarantee's target the registry -->
The registry rejects uploads from the agent. The agent never uploads to the registry.

<!-- fires: tp, the enforced snapshots are not the guarantee's snapshot token for token -->
The store rejects deletion of snapshots. The agent never deletes a snapshot.

<!-- fires: tp, the enforced action has no target to match the guarantee's -->
The cache rejects writes. The worker never writes to the cache.

<!-- fires: tp, a block after a modal is no promise that the push is stopped -->
A hook will block every push to main. The agent never pushes to main.

<!-- silent: fp, the hook blocks the same push -->
A hook blocks every push to main. The agent never pushes to main.

<!-- fires: tp, the target after the enforcement verb is the build, not the lockfile -->
Every edit to the lockfile fails the build. The agent never edits the lockfile.

<!-- silent: fp, the plural of an -ion noun names the enforced action -->
The proxy refuses connections to the registry. The client never connects to the registry.

<!-- fires: tp, a coordinated enforced target is not one target (review r5) -->
A hook rejects edits to the lockfile and the cache. The agent never edits the cache.

<!-- fires: tp, a conflicting qualifier on a shared noun names another object (review r2) -->
A hook rejects edits to the staging manifest. The agent never edits the release manifest.

<!-- silent: fp, the sentence before names the same qualified object (review r2) -->
A hook rejects edits to the release manifest. The agent never edits the release manifest.

<!-- fires: tp, `staging` alone is no target of a coordinated phrase (review r5) -->
A hook rejects edits to the staging and release manifests. The agent never edits staging credentials.

<!-- silent: fp, the sentence before names staging credentials explicitly (review r5) -->
A hook rejects edits to staging credentials. The agent never edits staging credentials.

<!-- fires: tp, conditional enforcement does not cover an unconditional promise (review r5); the silent twin without the condition is the release manifest pair above -->
A hook rejects edits to the release manifest if it is signed. The agent never edits the release manifest.

<!-- fires: tp, enforcement under when -->
A hook rejects edits to the config file when CI runs. The agent never edits the config file.

<!-- silent: fp, the same enforcement without when -->
A hook rejects edits to the config file. The agent never edits the config file.

<!-- fires: tp, enforcement under unless -->
A guard rejects pushes to main unless an admin approves. The agent never pushes to main.

<!-- silent: fp, the same enforcement without unless -->
A guard rejects pushes to main. The agent never pushes to main.

<!-- fires: tp, enforcement under until -->
The server rejects uploads to the bucket until the review closes. The client never uploads to the bucket.

<!-- silent: fp, the same enforcement without until -->
The server rejects uploads to the bucket. The client never uploads to the bucket.

<!-- fires: tp, enforcement with an except clause -->
A policy prevents deletion of backups except on Sundays. The job never deletes backups.

<!-- silent: fp, the same enforcement without except -->
A policy prevents deletion of backups. The job never deletes backups.

<!-- fires: tp, enforcement under whenever -->
A hook rejects edits to the schema whenever a release is open. The agent never edits the schema.

<!-- silent: fp, every edit to the same target -->
A hook rejects every edit to the schema. The agent never edits the schema.

<!-- fires: tp, enforcement under provided -->
A hook rejects edits to the build cache provided the flag is set. The agent never edits the build cache.

<!-- silent: fp, each edit to the same qualified target -->
A hook rejects each edit to the build cache. The agent never edits the build cache.

<!-- fires: tp, enforcement of only part of the action -->
A hook rejects only edits to the sitemap. The agent never edits the sitemap.

<!-- silent: fp, the same enforcement without only -->
A hook rejects edits to the sitemap. The agent never edits the sitemap.

<!-- fires: tp, a second clause under but -->
A hook rejects edits to the theme, but admins bypass it. The agent never edits the theme.

<!-- silent: fp, the same enforcement as one clause -->
A hook rejects edits to the theme. The agent never edits the theme.

<!-- fires: tp, a target coordinated with or -->
A hook rejects edits to the lockfile or the cache. The agent never edits the lockfile.

<!-- silent: fp, the proxy refuses connections to the same target -->
The proxy refuses connections to the mirror. The client never connects to the mirror.

<!-- fires: tp, a target coordinated with a slash -->
A hook rejects edits to the lockfile/cache. The agent never edits the lockfile.

<!-- silent: fp, a demonstrative determiner on the enforced target -->
A hook rejects edits to this lockfile. The agent never edits the lockfile.

<!-- fires: tp, an extra qualifier on the enforced target -->
A hook rejects edits to the nightly cache. The agent never edits the cache.

<!-- silent: fp, the same target in another case -->
A hook rejects edits to the Ledger. The agent never edits the ledger.

<!-- fires: tp, the guarantee adds a qualifier the enforcement lacks -->
A hook rejects edits to the cache. The agent never edits the nightly cache.

<!-- silent: fp, the action as a gerund and a bare plural target -->
A policy prevents logging tokens. The agent never logs tokens.

<!-- fires: tp, the guarantee coordinates two targets -->
A hook rejects edits to the ledger. The agent never edits the ledger and the cache.

<!-- silent: fp, the hook rejects the same qualified target -->
A hook rejects every push to the release branch. The agent never pushes to the release branch.

<!-- fires: tp, the same target under another preposition -->
The server rejects uploads from the mirror. The client never uploads to the mirror.

<!-- silent: fp, an article differs on the same target -->
The server rejects uploads to the archive. The client never uploads to an archive.

<!-- fires: tp, a pronoun in the sentence before cannot point ahead -->
A hook rejects edits to it. The agent never edits the lockfile.

<!-- fires: tp, the sentence before refers back with a pronoun -->
A hook rejects it. The agent never edits the lockfile.

<!-- fires: tp, the sentence before rejects another action on another object -->
The uploader rejects JPEG files. The client never contacts the registry.

<!-- fires: tp, a validation of something else -->
The form validates tax IDs. The job never deletes logs.

<!-- fires: tp, a failing build enforces nothing about email -->
The build fails when tests fail. The agent never sends email.

<!-- fires: tp, the enforcement verb in the sentence before is negated -->
A hook does not reject edits to the lockfile. The agent never edits the lockfile.

<!-- fires: tp, blocks without a modal reads as a noun form, unlike rejects -->
The firewall blocks pushes to main. The agent never pushes to main.

<!-- fires: tp, a modal block of the same action on another object -->
A hook will block edits to the cache. The agent never edits the lockfile.

<!-- fires: tp, the same object under another action -->
A hook rejects pushes to main. The agent never deletes main.

<!-- fires: tp, the same action on another object -->
A policy prevents logging any IP. The agent never logs a token.

<!-- fires: tp, the enforcement shares the guarantee's subject, not its object -->
A hook rejects edits to the agent config. The agent never edits the lockfile.

<!-- fires: tp, the enforced action is the subject and names another object -->
Edits to the cache fail. The agent never edits the lockfile.

<!-- fires: tp, a heading whose section enforces something else -->
## The agent never edits the lockfile

The UI validates theme names.

<!-- silent: fp, a heading whose section names the mechanism for it -->
## The agent never edits the lockfile

A hook rejects every edit to the lockfile.

<!-- fires: a former rule example (owner rule review 2026-12-24) -->
The release agent never merges a pull request. It runs no deploy step before the release gate resolves.

<!-- silent: the rewrite of a former rule example -->
A maintainer merges the release pull request. CI starts the deploy job after the release gate resolves.

<!-- fires: tp, a possible rejection does not say the edit is stopped -->
A hook may reject edits to the lockfile. The agent never edits the lockfile.

<!-- fires: tp, the same possible rejection in the next sentence -->
The agent never edits the lockfile. A hook may reject edits to the lockfile.

<!-- fires: tp, validation does not say the edit is stopped -->
A hook validates edits to the lockfile. The agent never edits the lockfile.

<!-- fires: tp, the same validation in the next sentence -->
The agent never edits the lockfile. A hook validates edits to the lockfile.

<!-- silent: fp, the hook rejects the edit -->
A hook rejects edits to the lockfile. The agent never edits the lockfile.
