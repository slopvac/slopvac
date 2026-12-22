#!/usr/bin/env python3
"""Harden the cargo-dist generated shell installer (`slopvac-installer.sh`).

The cargo-dist 0.34 installer template has three weaknesses that this script removes:

* It installs an archive without verifying it when no sha256 is embedded, or when the
  machine has no `sha256sum` (or the style is unknown). Here every one of those cases
  stops the install with an error.
* It takes the download location from `SLOPVAC_DOWNLOAD_URL`, `INSTALLER_DOWNLOAD_URL`,
  `SLOPVAC_INSTALLER_GHE_BASE_URL` and `SLOPVAC_INSTALLER_GITHUB_BASE_URL`. Here the
  environment has no say: the release URL is fixed.
* It has no way to name a mirror. Here `--download-url URL` (or `--download-url=URL`) does,
  and the embedded checksums still apply to what it downloads.

Each rewrite must match exactly once, so a cargo-dist upgrade that changes the template
fails loudly here, in the release workflow, instead of silently dropping a protection.
`tests/test_patch_installer.py` runs the patch against `tests/fixtures/slopvac-installer.generated.sh`
and fails when `dist-workspace.toml` pins a cargo-dist version other than the fixture's.

Usage: patch_installer.py INSTALLER   (rewrites the file in place)
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

# The generated `if/elif/else` that chooses ARTIFACT_DOWNLOAD_URLS from the environment.
_URL_CHAIN = re.compile(
    r'^if \[ -n "\$\{[A-Z_]+_DOWNLOAD_URL:-\}" \]; then\n'
    r"(?:.*\n)*?"
    r'else\n    ARTIFACT_DOWNLOAD_URLS="(?P<default>https://[^"\n]+)"\nfi\n',
    re.MULTILINE,
)

_ARG_LOOP_OLD = '    for arg in "$@"; do\n        case "$arg" in\n            --help)\n'
_ARG_LOOP_NEW = """\
    while [ "$#" -gt 0 ]; do
        arg="$1"
        shift
        case "$arg" in
            --download-url)
                if [ "$#" -eq 0 ] || [ -z "$1" ]; then
                    err "--download-url needs a URL"
                fi
                ARTIFACT_DOWNLOAD_URLS="$1"
                shift
                ;;
            --download-url=*)
                ARTIFACT_DOWNLOAD_URLS="${arg#--download-url=}"
                if [ -z "$ARTIFACT_DOWNLOAD_URLS" ]; then
                    err "--download-url needs a URL"
                fi
                ;;
            --help)
"""

_USAGE_OLD = "    -h, --help\n            Print help information\n"
_USAGE_NEW = """\
        --download-url URL
            Download the release archives from URL, not from the release page.
            Each archive is still checked against its embedded sha256.

""" + _USAGE_OLD

_NO_CHECKSUM_OLD = """\
        else
            say "no checksums to verify" 1>&2
        fi
"""
_NO_CHECKSUM_NEW = """\
        else
            err "no checksum is embedded for $_artifact_name; refusing to install it unverified"
        fi
"""

_EMPTY_VALUE_OLD = """\
    if [ -z "$_checksum_value" ]; then
        return 0
    fi
"""
_EMPTY_VALUE_NEW = """\
    if [ -z "$_checksum_value" ]; then
        err "the embedded $_checksum_style checksum is empty; refusing to install unverified"
    fi
"""

# `say "skipping X"` followed by `return 0`: the check could not run, so the install stops.
_SKIPPED = re.compile(r'say "skipping (?P<what>[^"\n]+)"\n\s+return 0\n')

# Anything that still reads the environment for a location, or skips a check, is a miss.
_FORBIDDEN = re.compile(
    r"[A-Z_]+_DOWNLOAD_URL\b|_BASE_URL\b|skipping|no checksums to verify"
)


def _replace_once(text: str, old: str, new: str, what: str) -> str:
    if text.count(old) != 1:
        raise ValueError(
            f"expected exactly one {what} in the generated installer, found {text.count(old)}"
        )
    return text.replace(old, new)


def _drop_env_urls(text: str) -> str:
    matches = list(_URL_CHAIN.finditer(text))
    if len(matches) != 1:
        raise ValueError(
            f"expected exactly one download URL chain in the generated installer, found {len(matches)}"
        )
    default = matches[0].group("default")
    return _URL_CHAIN.sub(lambda _m: f'ARTIFACT_DOWNLOAD_URLS="{default}"\n', text)


def _fail_on_skipped_checks(text: str) -> str:
    text, count = _SKIPPED.subn(
        lambda m: f'err "refusing to install unverified: {m.group("what")}"\n', text
    )
    if count < 1:
        raise ValueError("expected skipped-verification branches in the generated installer")
    return text


def patch(text: str) -> str:
    """Return the hardened installer, or raise ValueError when the template has changed."""
    text = _drop_env_urls(text)
    text = _replace_once(text, _ARG_LOOP_OLD, _ARG_LOOP_NEW, "argument loop")
    text = _replace_once(text, _USAGE_OLD, _USAGE_NEW, "usage text")
    text = _replace_once(text, _NO_CHECKSUM_OLD, _NO_CHECKSUM_NEW, "missing-checksum branch")
    text = _replace_once(text, _EMPTY_VALUE_OLD, _EMPTY_VALUE_NEW, "empty-checksum branch")
    text = _fail_on_skipped_checks(text)
    left = sorted(set(_FORBIDDEN.findall(text)))
    if left:
        raise ValueError(f"the patched installer still contains {', '.join(left)}")
    return text


def main(argv: list[str]) -> int:
    if len(argv) != 1:
        print("usage: patch_installer.py INSTALLER", file=sys.stderr)
        return 2
    path = Path(argv[0])
    try:
        patched = patch(path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as err:
        print(f"error: {err}", file=sys.stderr)
        return 1
    path.write_text(patched, encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
