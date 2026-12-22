#!/usr/bin/env python3
"""Harden the cargo-dist generated shell installer (`slopvac-installer.sh`).

The cargo-dist 0.34 installer template has these weaknesses, which this script removes:

* It installs an archive without verifying it when no sha256 is embedded, or when the
  machine has no `sha256sum` (or the style is unknown). Here every one of those cases
  stops the install with an error. The sha256 comes from `sha256sum` or, where that is
  missing or fails (macOS), from `shasum -a 256`.
* It declares the checksum locals without a value. dash keeps the caller's value for such
  a `local`, so the environment could supply the checksum. Here they start empty.
* It takes the download location from `SLOPVAC_DOWNLOAD_URL`, `INSTALLER_DOWNLOAD_URL`,
  `SLOPVAC_INSTALLER_GHE_BASE_URL` and `SLOPVAC_INSTALLER_GITHUB_BASE_URL`. Here the
  environment has no say: the release URL is fixed.
* It has no way to name a mirror. Here `--download-url URL` (or `--download-url=URL`) does,
  and the embedded checksums still apply to what it downloads.
* It sends `SLOPVAC_GITHUB_TOKEN` with every download, to any host and across redirects.
  Here only curl sends it, only to the release URL over HTTPS, and never to a redirect
  target or a `--download-url` mirror.

Each rewrite must match exactly once, and the template's whole `verify_checksum` function
and download commands must match the 0.34 text, so a cargo-dist upgrade that changes the
template fails loudly here, in the release workflow, instead of silently dropping a
protection. `tests/test_patch_installer.py` runs the patch against
`tests/fixtures/slopvac-installer.generated.sh` and fails when `dist-workspace.toml` pins a
cargo-dist version other than the fixture's.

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
_USAGE_NEW = (
    """\
        --download-url URL
            Download the release archives from URL, not from the release page.
            Each archive is still checked against its embedded sha256.

"""
    + _USAGE_OLD
)

_LOCALS_OLD = "    local _checksum_style\n    local _checksum_value\n"
_LOCALS_NEW = '    local _checksum_style=""\n    local _checksum_value=""\n'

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

_DOWNLOAD_OLD = """\
    elif [ "$_dld" = curl ]; then
        if [ -n "${AUTH_TOKEN:-}" ]; then
            curl -sSfL --header "Authorization: Bearer ${AUTH_TOKEN}" "$1" -o "$2"
        else
            curl -sSfL "$1" -o "$2"
        fi
    elif [ "$_dld" = wget ]; then
        if [ -n "${AUTH_TOKEN:-}" ]; then
            wget --header "Authorization: Bearer ${AUTH_TOKEN}" "$1" -O "$2"
        else
            wget "$1" -O "$2"
        fi
"""
_DOWNLOAD_NEW = """\
    elif [ "$_dld" = curl ]; then
        # The token goes only to the release URL, over HTTPS. This request follows no
        # redirect; its target is fetched without the token.
        local _to_release=0
        local _location=""
        case "$1" in
            "$_RELEASE_URL"/*) _to_release=1 ;;
        esac
        if [ -n "${AUTH_TOKEN:-}" ] && [ "$_to_release" = 1 ]; then
            _location="$(curl -sSf --proto '=https' --header "Authorization: Bearer ${AUTH_TOKEN}" -w '%{redirect_url}' "$1" -o "$2")" || return 1
            if [ -n "$_location" ]; then
                curl -sSfL --proto '=https' --proto-redir '=https' "$_location" -o "$2"
            fi
        else
            curl -sSfL "$1" -o "$2"
        fi
    elif [ "$_dld" = wget ]; then
        # wget repeats a header on every redirect, so it never sends the token.
        wget "$1" -O "$2"
"""

# The cargo-dist 0.34.0 `verify_checksum`, every arm of it. Any change to the template's
# verification, an arm added, dropped or edited, fails the patch.
_VERIFY_OLD = """\
verify_checksum() {
    local _file="$1"
    local _checksum_style="$2"
    local _checksum_value="$3"
    local _calculated_checksum

    if [ -z "$_checksum_value" ]; then
        return 0
    fi
    case "$_checksum_style" in
        sha256)
            if ! check_cmd sha256sum; then
                say "skipping sha256 checksum verification (it requires the 'sha256sum' command)"
                return 0
            fi
            _calculated_checksum="$(sha256sum -b "$_file" | awk '{printf $1}')"
            ;;
        sha512)
            if ! check_cmd sha512sum; then
                say "skipping sha512 checksum verification (it requires the 'sha512sum' command)"
                return 0
            fi
            _calculated_checksum="$(sha512sum -b "$_file" | awk '{printf $1}')"
            ;;
        sha3-256)
            if ! check_cmd openssl; then
                say "skipping sha3-256 checksum verification (it requires the 'openssl' command)"
                return 0
            fi
            _calculated_checksum="$(openssl dgst -sha3-256 "$_file" | awk '{printf $NF}')"
            ;;
        sha3-512)
            if ! check_cmd openssl; then
                say "skipping sha3-512 checksum verification (it requires the 'openssl' command)"
                return 0
            fi
            _calculated_checksum="$(openssl dgst -sha3-512 "$_file" | awk '{printf $NF}')"
            ;;
        blake2s)
            if ! check_cmd b2sum; then
                say "skipping blake2s checksum verification (it requires the 'b2sum' command)"
                return 0
            fi
            # Test if we have official b2sum with blake2s support
            local _well_known_blake2s_checksum="93314a61f470985a40f8da62df10ba0546dc5216e1d45847bf1dbaa42a0e97af"
            local _test_blake2s
            _test_blake2s="$(printf "can do blake2s" | b2sum -a blake2s | awk '{printf $1}')" || _test_blake2s=""

            if [ "X$_test_blake2s" = "X$_well_known_blake2s_checksum" ]; then
                _calculated_checksum="$(b2sum -a blake2s "$_file" | awk '{printf $1}')" || _calculated_checksum=""
            else
                say "skipping blake2s checksum verification (installed b2sum doesn't support blake2s)"
                return 0
            fi
            ;;
        blake2b)
            if ! check_cmd b2sum; then
                say "skipping blake2b checksum verification (it requires the 'b2sum' command)"
                return 0
            fi
            _calculated_checksum="$(b2sum "$_file" | awk '{printf $1}')"
            ;;
        false)
            ;;
        *)
            say "skipping unknown checksum style: $_checksum_style"
            return 0
            ;;
    esac

    if [ "$_calculated_checksum" != "$_checksum_value" ]; then
        err "checksum mismatch
            want: $_checksum_value
            got:  $_calculated_checksum"
    fi
}
"""
_VERIFY_NEW = """\
verify_checksum() {
    local _file="$1"
    local _checksum_style="$2"
    local _checksum_value="$3"
    local _calculated_checksum=""

    if [ -z "$_checksum_value" ]; then
        err "the embedded $_checksum_style checksum is empty; refusing to install unverified"
    fi
    if [ "$_checksum_style" != sha256 ]; then
        err "unsupported checksum style $_checksum_style; refusing to install unverified"
    fi
    if check_cmd sha256sum; then
        _calculated_checksum="$(sha256sum -b "$_file" | awk '{printf $1}')" || _calculated_checksum=""
    fi
    if [ -z "$_calculated_checksum" ] && check_cmd shasum; then
        _calculated_checksum="$(shasum -a 256 -b "$_file" | awk '{printf $1}')" || _calculated_checksum=""
    fi
    if [ -z "$_calculated_checksum" ]; then
        err "a sha256 needs a working 'sha256sum' or 'shasum'; refusing to install unverified"
    fi

    if [ "$_calculated_checksum" != "$_checksum_value" ]; then
        err "checksum mismatch
            want: $_checksum_value
            got:  $_calculated_checksum"
    fi
}
"""

# Anything that still reads the environment for a location, skips a check, or lets wget
# carry a header is a miss.
_FORBIDDEN = re.compile(
    r"[A-Z_]+_DOWNLOAD_URL\b|_BASE_URL\b|skipping|no checksums to verify|wget --header"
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
    fixed = f'_RELEASE_URL="{default}"\nARTIFACT_DOWNLOAD_URLS="$_RELEASE_URL"\n'
    return _URL_CHAIN.sub(lambda _m: fixed, text)


def patch(text: str) -> str:
    """Return the hardened installer, or raise ValueError when the template has changed."""
    text = _drop_env_urls(text)
    text = _replace_once(text, _ARG_LOOP_OLD, _ARG_LOOP_NEW, "argument loop")
    text = _replace_once(text, _USAGE_OLD, _USAGE_NEW, "usage text")
    text = _replace_once(text, _LOCALS_OLD, _LOCALS_NEW, "checksum locals")
    text = _replace_once(
        text, _NO_CHECKSUM_OLD, _NO_CHECKSUM_NEW, "missing-checksum branch"
    )
    text = _replace_once(text, _DOWNLOAD_OLD, _DOWNLOAD_NEW, "download commands")
    text = _replace_once(text, _VERIFY_OLD, _VERIFY_NEW, "verify_checksum function")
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
