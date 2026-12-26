<!-- rule: core:ai-tells-register.disclaimed-claim-core -->

<!-- fires: a former rule example (owner rule review 2026-12-24) -->
Keep the IaC server configured without claiming it manages the same resources.

<!-- silent: the clean case of a former rule example -->
Keep the IaC server configured. It cannot delete stacks directly.

<!-- fires: a former rule example (owner rule review 2026-12-24) -->
The brief has no links, so this description cannot independently verify the results.

<!-- silent: the clean case of a former rule example -->
The brief has no links, and nobody reran these checks.

<!-- silent: fp, a journey step scopes what it asserts (expectation skip) -->
**Expect (negative):** the refused restore changes neither the edited file nor the backup. The step makes no claim about the edited slopvac.toml after the forced restore (G7).

<!-- fires: tp, the same sentence outside an expectation -->
The change makes no claim about the edited slopvac.toml after the restore.
