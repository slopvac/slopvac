#!/usr/bin/env bash
# Install a pinned zig on a Linux runner and set it up as the C compiler for the
# x86_64-apple-darwin and aarch64-apple-darwin Rust targets.
#
# The Rust macOS cross-check runs `cargo check --target <darwin>` on Linux. `check` links
# nothing, but the build scripts of ring, pcre2-sys and the tree-sitter grammars still
# compile C for the target, and the runner's gcc cannot emit Mach-O. zig ships a clang and
# the macOS libc headers, so it compiles that C without an Apple SDK.
#
# Two checks run before anything is extracted, and either one failing stops the job:
# - sha256: the digests are the shasum entries of https://ziglang.org/download/index.json
#   for 0.17.1;
# - minisign: the tarball's .minisig must verify against ZIG_PUBKEY, the zig release key
#   published on https://ziglang.org/download/ ("minisign -Vm <file> -P <key>"). The key is
#   committed here and never fetched at run time.
# minisign must be on PATH: run scripts/install_minisign.sh first, which pins it by sha256.
#
# To upgrade: change VERSION and both digests together, then verify the new tarballs.
set -euo pipefail

VERSION=0.17.1
ZIG_PUBKEY=RWSGOq2NVecA2UPNdBUZykf1CCb147pkmdtYxgb3Ti+JO/wCYvhbAb/U

if [[ "$(uname -s)" != Linux ]]; then
	echo "install_zig.sh supports Linux runners only" >&2
	exit 1
fi
case "$(uname -m)" in
x86_64)
	arch=x86_64
	sha256=3581863e3cbcfd0fce0efc682ce7e9e93da96668a977791d356a26d2a7e9b17a
	;;
aarch64 | arm64)
	arch=aarch64
	sha256=a1546d5646eb184437918d6635ca6b762a0e889eac09cef720ee7a1ed3fe7795
	;;
*)
	echo "unsupported architecture: $(uname -m)" >&2
	exit 1
	;;
esac

if ! command -v minisign >/dev/null 2>&1; then
	echo "install_zig.sh needs minisign on PATH; run scripts/install_minisign.sh first" >&2
	exit 1
fi

name="zig-${arch}-linux-${VERSION}"
url="https://ziglang.org/download/${VERSION}/${name}.tar.xz"
dest="${RUNNER_TEMP:?RUNNER_TEMP must be set}/zig-${VERSION}"
mkdir -p "$dest"
archive="$dest/${name}.tar.xz"
curl --proto '=https' --tlsv1.2 -fsSL --retry 3 --retry-all-errors -o "$archive" "$url"
curl --proto '=https' --tlsv1.2 -fsSL --retry 3 --retry-all-errors -o "$archive.minisig" "$url.minisig"
if ! echo "${sha256}  ${archive}" | sha256sum --check --strict --quiet -; then
	echo "zig sha256 check failed for ${name}.tar.xz: expected ${sha256}" >&2
	exit 1
fi
if ! minisign -V -q -m "$archive" -x "$archive.minisig" -P "$ZIG_PUBKEY"; then
	echo "zig minisign signature check failed for ${name}.tar.xz" >&2
	exit 1
fi
tar -xJf "$archive" -C "$dest"
rm "$archive" "$archive.minisig"
zig="$dest/$name/zig"
"$zig" version

# cc-rs passes clang's `--target=<triple>`, which zig cannot parse, so each wrapper drops
# it and names the target with zig's own `-target` flag.
bin="$dest/bin"
mkdir -p "$bin"
for target in x86_64 aarch64; do
	cat >"$bin/cc-${target}-macos" <<EOF
#!/bin/sh
for arg do
	shift
	case "\$arg" in --target=*) continue ;; esac
	set -- "\$@" "\$arg"
done
exec '$zig' cc -target ${target}-macos "\$@"
EOF
	chmod 0755 "$bin/cc-${target}-macos"
done
printf '#!/bin/sh\nexec %s ar "$@"\n' "'$zig'" >"$bin/ar"
chmod 0755 "$bin/ar"

{
	echo "CC_x86_64_apple_darwin=$bin/cc-x86_64-macos"
	echo "CC_aarch64_apple_darwin=$bin/cc-aarch64-macos"
	echo "AR_x86_64_apple_darwin=$bin/ar"
	echo "AR_aarch64_apple_darwin=$bin/ar"
} >>"${GITHUB_ENV:?GITHUB_ENV must be set}"
