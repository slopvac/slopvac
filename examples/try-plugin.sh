#!/usr/bin/env sh
slopvac init --skip-agents &&
slopvac plugins add acme-style --source ./acme-style &&
slopvac plugins trust acme-style &&
test ! -e acme-style-sample.md &&
printf 'We utilize the cache.\n' > acme-style-sample.md &&
slopvac lint acme-style-sample.md
