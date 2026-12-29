# terms

The first-party data plugin of spelling and capitalization rules for product and vendor names.

Version 0.1.0 was tagged but never published, because the plugin release workflow could not accept its tag before the plugin tag rulesets were pinned. The first published version is 0.1.1.

## Install

From a project, run `slopvac plugins add terms`. It finds the plugin in the first-party index,
adds it to the project config, pins its version in the lock and installs it. The plugin is published as
`ghcr.io/slopvac/plugins/terms`. Ignore the `docker pull` snippet on its GitHub package page.
