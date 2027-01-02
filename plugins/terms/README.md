# terms

The first-party data plugin of spelling and capitalization rules for product and vendor names.

## Install

The project needs a `slopvac.toml`. If it has none, run `slopvac init` first. Then, from the project directory, add the plugin and trust it before you lint:

```sh
slopvac plugins add terms
slopvac plugins trust terms
```

`plugins add` finds the plugin in the first-party index, adds it to the project config, pins its
version in the lock and installs it. It records no trust. While the plugin is neither trusted
locally with `plugins trust` nor authorized in CI through `SLOPVAC_TRUST`, a lint that needs the
terms exits 2 with `plugin-untrusted`. The CI route is in
[Lint in CI](https://github.com/slopvac/slopvac/blob/main/docs/guides/ci.md). The plugin is published as
`ghcr.io/slopvac/plugins/terms`. Ignore the `docker pull` snippet on its GitHub package page.

If `plugins add` fails after it wrote the lock, fix the cause that the message names, then run
`slopvac plugins sync` and `slopvac plugins trust terms`.
