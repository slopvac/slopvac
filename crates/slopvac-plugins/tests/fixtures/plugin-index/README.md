# Plugin index producer vector

The output of `scripts/plugin_index.py build` for a fixed input. `tests/index_publish.rs`
reads it back through the index reader and the signed-index verifier, and
`tests/test_plugin_index.py` (repository root) rebuilds it and requires the same bytes.

- `tree/plugins/*/slopvac-plugin.toml` is the checkout: two plugins, one with a quoted
  description and one with a prerelease version and a non-ASCII character.
- `snapshot/` is what `fetch` would read from the registry for a first publication: no
  published index, and the manifest that each plugin's version tag serves.
- `plugin-index.json` and `statement.json` are the producer's output, with the publisher
  key of `keys/slopvac-plugins.pub`.
- `manifest.json` is `manifest_for` over that output with the placeholder signature bytes
  `placeholder signature\n`. The fixture holds no real signature: the Rust test signs the
  statement with a test key, after it shows that the statement equals the one
  `Statement::for_manifest` builds for the manifest.
