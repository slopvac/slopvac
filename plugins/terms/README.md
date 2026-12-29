# terms

The first-party data plugin of spelling and capitalization rules for product and vendor names.

Version 0.1.0 was tagged but never published, because the plugin release workflow could not accept its tag before the plugin tag rulesets were pinned. The first published version is 0.1.1.

## Install

The project needs a `slopvac.toml`. If it has none, run `slopvac init` first. Then, from the project directory, add the plugin and trust it before you lint:

```sh
slopvac plugins add terms
slopvac plugins trust terms
```

`plugins add` finds the plugin in the first-party index, adds it to the project config, pins its
version in the lock and installs it. It records no trust, and until `plugins trust` does, a lint
that needs the terms exits 2 with `plugin-untrusted`. The plugin is published as
`ghcr.io/slopvac/plugins/terms`. Ignore the `docker pull` snippet on its GitHub package page.
