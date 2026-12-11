#!/usr/bin/env bash
# Install a pinned cargo-binstall release binary and put it on PATH.
#
# The cargo-bins/cargo-binstall action downloads with a plain `curl --retry` that gives up on
# HTTP 403 and pipes the archive to tar without a digest. This script installs one fixed
# release instead, checked against a sha256 committed here (see install_release_archive.sh).
#
# The digests are the asset digests that the GitHub API reports for the v1.27.0 release
# (https://github.com/cargo-bins/cargo-binstall/releases/tag/v1.27.0). All four assets were
# also downloaded and hashed by hand, and every hash matched the API digest. Linux uses the
# static musl builds, as the action does; macOS ships a zip, which bsdtar extracts.
#
# To upgrade: change VERSION and every digest together, then verify the new assets.
set -euo pipefail

# shellcheck source=scripts/install_release_archive.sh
source "$(dirname "${BASH_SOURCE[0]}")/install_release_archive.sh"

VERSION=1.27.0
target="$(release_target)"
case "$target" in
aarch64-apple-darwin)
	suffix=zip
	sha256=69cfe1156ad39e91f4e6802db1ce1e2f02ac926452d6c20fd14a328c68f676c8
	;;
x86_64-apple-darwin)
	suffix=zip
	sha256=1bb92ce2e92b32db64c4f4f9c29c836991ff7b37bf4be1f227334f596c287b1b
	;;
aarch64-unknown-linux-gnu)
	target=aarch64-unknown-linux-musl
	suffix=tgz
	sha256=84f2afefd325e52c92702a1f2a396902301ccdafd7614270cbbf46b9cff3accf
	;;
x86_64-unknown-linux-gnu)
	target=x86_64-unknown-linux-musl
	suffix=tgz
	sha256=b2e4b70fcddc5bd6fd90c5cf8dc17b4cf0ea54a3db16c65ee0307f42c9bd3187
	;;
*)
	echo "no pinned cargo-binstall digest for ${target}" >&2
	exit 1
	;;
esac

install_release_archive cargo-binstall \
	"https://github.com/cargo-bins/cargo-binstall/releases/download/v${VERSION}/cargo-binstall-${target}.${suffix}" \
	"$sha256" cargo-binstall
