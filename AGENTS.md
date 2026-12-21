# slopvac

This repository ships the `slopvac` CLI. Run `slopvac prime` before writing or
reviewing prose; it prints the current lint guidance from the installed version.

Run the relevant crate tests with `cargo nextest run -p <crate>`. Run `pytest`
only for the Python that remains: the repository scripts and evals (`tests/`), the
plugin SDK (`packages/slopvac-plugin`) and the rule-data generators. Use
`just lint` or `cargo run -p slopvac -- lint <files...>` for the repository
prose gate; it builds the 3.x binary from the checkout and reads the root
`slopvac.toml`. Treat lint exit 2 as incomplete, and verify documentation claims
against the code rather than inferring correctness from a prose score.

Rust changes must meet `docs/engineering.md`; reviewers check against it.
