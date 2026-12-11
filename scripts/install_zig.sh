#!/usr/bin/env bash
# Install a pinned zig on a Linux runner and set it up as the C compiler for the
# x86_64-apple-darwin and aarch64-apple-darwin Rust targets.
#
# The Rust macOS cross-check runs `cargo check --target <darwin>` on Linux. `check` links
# nothing, but the build scripts of ring, pcre2-sys and the tree-sitter grammars still
# compile C for the target, and the runner's gcc cannot emit Mach-O. zig ships a clang and
# the macOS libc headers, so it compiles that C without an Apple SDK.
#
# The digests are the shasum entries of https://ziglang.org/download/index.json for 0.17.1.
# Both tarballs were also checked against their .minisig with the zig release key
# RWSGOq2NVecA2UPNdBUZykf1CCb147pkmdtYxgb3Ti+JO/wCYvhbAb/U, published on
# https://ziglang.org/download/.
#
# To upgrade: change VERSION and both digests together, then verify the new tarballs.
set -euo pipefail

VERSION=0.17.1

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

name="zig-${arch}-linux-${VERSION}"
dest="${RUNNER_TEMP:?RUNNER_TEMP must be set}/zig-${VERSION}"
mkdir -p "$dest"
curl --proto '=https' --tlsv1.2 -fsSL --retry 3 --retry-all-errors \
	-o "$dest/zig.tar.xz" "https://ziglang.org/download/${VERSION}/${name}.tar.xz"
echo "${sha256}  ${dest}/zig.tar.xz" | sha256sum --check --strict -
tar -xJf "$dest/zig.tar.xz" -C "$dest"
rm "$dest/zig.tar.xz"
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
