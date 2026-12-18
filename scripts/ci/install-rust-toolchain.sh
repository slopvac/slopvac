#!/usr/bin/env bash
# Install the toolchain pinned in rust-toolchain.toml, recovering from a
# partial preinstalled copy.
#
# A runner without rustup, such as a self-hosted pool runner, first gets the
# rustup-init release pinned below. The script checks the download against the
# pinned sha256 and installs rustup with no default toolchain. It puts cargo's
# bin directory on PATH, and on GITHUB_PATH for the steps that follow.
#
# Some runner images ship a half-installed toolchain, and rustup then fails
# with "detected conflict" while adding components. One failed install triggers
# an uninstall of the pinned channel and a single clean retry.
#
# RUST_TOOLCHAIN_DIR overrides the directory that holds rust-toolchain.toml
# (default: the repository root).
set -euo pipefail

root="${RUST_TOOLCHAIN_DIR:-$(dirname "${BASH_SOURCE[0]}")/../..}"
file="$root/rust-toolchain.toml"

channel="$(python3 -c '
import sys

path = sys.argv[1]
try:
    import tomllib

    with open(path, "rb") as handle:
        print(tomllib.load(handle)["toolchain"]["channel"])
except ImportError:
    sys.exit("python3 3.11 or newer is required to read rust-toolchain.toml")
except (OSError, tomllib.TOMLDecodeError, KeyError, TypeError) as error:
    sys.exit(f"cannot read the toolchain channel from {path}: {error!r}")
' "$file")"
if [[ -z "$channel" ]]; then
	echo "empty channel in $file" >&2
	exit 1
fi

rustup_version=1.29.4

bootstrap_rustup() {
	local triple sha256 dir actual cargo_bin
	case "$(uname -s)-$(uname -m)" in
	Linux-x86_64)
		triple=x86_64-unknown-linux-gnu
		sha256=dd881cd289f588cae10e098b675fe77e2dc66cba7246a2ef2381f33a0f363c13
		;;
	Linux-aarch64)
		triple=aarch64-unknown-linux-gnu
		sha256=62688ed6e38d7331725d3d7d6029811188350be85d74f07f6edf22929a8a9125
		;;
	*)
		echo "rustup is missing and no rustup-init is pinned for $(uname -s) $(uname -m)" >&2
		exit 1
		;;
	esac
	dir="$(mktemp -d)"
	curl --proto '=https' --tlsv1.2 -sSfL --retry 3 --retry-all-errors -o "$dir/rustup-init" \
		"https://static.rust-lang.org/rustup/archive/$rustup_version/$triple/rustup-init"
	if command -v sha256sum >/dev/null 2>&1; then
		actual="$(sha256sum "$dir/rustup-init" | cut -d' ' -f1)"
	else
		actual="$(shasum -a 256 "$dir/rustup-init" | cut -d' ' -f1)"
	fi
	if [[ "$actual" != "$sha256" ]]; then
		echo "rustup-init $rustup_version for $triple has sha256 $actual, expected $sha256" >&2
		rm -rf "$dir"
		exit 1
	fi
	chmod +x "$dir/rustup-init"
	"$dir/rustup-init" -y --no-modify-path --profile minimal --default-toolchain none
	rm -rf "$dir"
	cargo_bin="${CARGO_HOME:-$HOME/.cargo}/bin"
	export PATH="$cargo_bin:$PATH"
	if [[ -n "${GITHUB_PATH:-}" ]]; then
		echo "$cargo_bin" >>"$GITHUB_PATH"
	fi
}

if ! command -v rustup >/dev/null 2>&1; then
	bootstrap_rustup
fi

# Run inside the repository so rustup reads components and profile from the file.
pushd "$root" >/dev/null
if ! rustup toolchain install; then
	echo "rustup toolchain install failed; reinstalling $channel from scratch" >&2
	rustup toolchain uninstall "$channel"
	rustup toolchain install
fi
rustup show active-toolchain
popd >/dev/null
