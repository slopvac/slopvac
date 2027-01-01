#!/usr/bin/env bash
# Install a pinned cargo-about release binary and put it on PATH.
#
# scripts/third_party_notices.py runs this to write the third-party notices that every
# release file ships. It installs one fixed release, checked against a sha256 committed here
# (see install_release_archive.sh).
#
# The digests were computed from the upstream 0.9.3 assets. Each matches the `.sha256` file
# that the release publishes. That release has no GitHub attestations
# (`gh attestation verify -R EmbarkStudios/cargo-about` finds none), so the committed digest
# is the only check; compare any new digest with the upstream `.sha256` and a local download
# before you commit it. Linux uses the static musl builds, which upstream publishes alone.
#
# To upgrade: change VERSION and every digest together, and VERSION in
# scripts/third_party_notices.py.
set -euo pipefail

# shellcheck source=scripts/install_release_archive.sh
source "$(dirname "${BASH_SOURCE[0]}")/install_release_archive.sh"

VERSION=0.9.3
target="$(release_target)"
case "$target" in
aarch64-apple-darwin) sha256=45520df8680978a6e7c4023ace0e3f311c73efc208cd68e5a7f4ed4822fa0349 ;;
aarch64-unknown-linux-gnu)
	target=aarch64-unknown-linux-musl
	sha256=eb4d9ff6ebd2518152a8308729431a04b3836e71d2bd5ead7aea69f91a71162e
	;;
x86_64-unknown-linux-gnu)
	target=x86_64-unknown-linux-musl
	sha256=3ad1e94ea1e63d69d1961f4fb15ccbbe9575d906111f96d2cb4dce6df48f71b4
	;;
*)
	echo "no pinned cargo-about digest for ${target}" >&2
	exit 1
	;;
esac

name="cargo-about-${VERSION}-${target}"
install_release_archive cargo-about \
	"https://github.com/EmbarkStudios/cargo-about/releases/download/${VERSION}/${name}.tar.gz" \
	"$sha256" "${name}/cargo-about"
