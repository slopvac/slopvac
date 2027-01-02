#!/usr/bin/env sh
slopvac init --skip-agents
slopvac plugins add acme-style --source ./acme-style
slopvac plugins trust acme-style
printf 'We utilize the cache.\n' > README.md
slopvac lint README.md
