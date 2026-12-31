#!/usr/bin/env sh
slopvac plugins add acme-style --source ./acme-style
slopvac plugins trust acme-style
slopvac lint README.md
