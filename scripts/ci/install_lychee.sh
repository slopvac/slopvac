#!/usr/bin/env bash
# Install the pinned lychee release for Linux arm64 into a directory, verified by digest.
#
# Usage: scripts/ci/install_lychee.sh <bin-dir>
#
# curl retries a transient failure (a 5xx answer, a dropped or refused connection, a timeout).
# The archive is checked against the SHA-256 pinned here before tar reads it, so a mismatched
# archive installs nothing and exits 1. After the install, `lychee --version` must name the
# pinned version. The version matches test.yml's `cargo binstall lychee@0.24.2`; the digest
# is the release's own (`gh api repos/lycheeverse/lychee/releases/tags/lychee-v0.24.2`).
#
# LYCHEE_URL and LYCHEE_SHA256 replace the pins, for the tests only; the workflow sets neither.
set -euo pipefail

version=0.24.2
asset=lychee-aarch64-unknown-linux-gnu
url="${LYCHEE_URL:-https://github.com/lycheeverse/lychee/releases/download/lychee-v$version/$asset.tar.gz}"
sha256="${LYCHEE_SHA256:-91a7bd65685da41b90ccb9bc867a3d649a7818042dae04ff405e55a25bddee4c}"
dest="${1:?usage: install_lychee.sh <bin-dir>}"

scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT
archive="$scratch/lychee.tar.gz"

curl --fail --silent --show-error --location --proto '=https,file' \
  --retry 5 --retry-all-errors --retry-delay 2 --max-time 300 \
  --output "$archive" "$url"

actual="$(sha256sum "$archive" | cut -d' ' -f1)"
if [[ "$actual" != "$sha256" ]]; then
  echo "::error::lychee archive digest $actual is not the pinned $sha256" >&2
  exit 1
fi

tar -xzf "$archive" -C "$scratch" "$asset/lychee"
mkdir -p "$dest"
install -m 0755 "$scratch/$asset/lychee" "$dest/lychee"

reported="$("$dest/lychee" --version)"
if [[ "$reported" != "lychee $version" ]]; then
  echo "::error::installed lychee reports '$reported', not 'lychee $version'" >&2
  rm -f "$dest/lychee"
  exit 1
fi
echo "installed $reported to $dest"
