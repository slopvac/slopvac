#!/bin/sh
# Regression test for pty.sh: arguments must reach the command unchanged.
# Usage: sh pty_test.sh   (run it on macOS and on Linux; on Linux set SHELL to a
# non-POSIX shell such as fish to cover the util-linux -c path)
set -eu
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -f "$tmp/show.sh" "$tmp/probe.sh" "$tmp/got" "$tmp/want"; rmdir "$tmp"' EXIT
# Stand-in command: write each argument followed by a NUL to the file $1, so
# the terminal's own output (echo, ^D) cannot disturb the comparison.
cat > "$tmp/show.sh" <<'S'
#!/bin/sh
out=$1; shift
for a in "$@"; do printf '%s\0' "$a"; done > "$out"
S
nl='
'
set -- "tail$nl" "it's" 'back\\slash' '$x' 'a b' "$nl" ''
sh "$here/pty.sh" sh "$tmp/show.sh" "$tmp/got" "$@" </dev/null >/dev/null
for a in "$@"; do printf '%s\0' "$a"; done > "$tmp/want"
# Probe: exits 1 only when standard output is a terminal. A wrapper that
# gives no PTY exits 0, and one that masks the status also fails the check.
printf '#!/bin/sh\nif test -t 1; then exit 1; fi\nexit 0\n' > "$tmp/probe.sh"
rc=0
sh "$here/pty.sh" sh "$tmp/probe.sh" </dev/null >/dev/null || rc=$?
if [ "$rc" -ne 1 ]; then
  echo "pty_test: FAIL (probe exit $rc, want 1 with a tty)" >&2; exit 1
fi
if cmp -s "$tmp/got" "$tmp/want"; then echo "pty_test: ok"; else
  echo "pty_test: FAIL (arguments changed)" >&2
  od -c "$tmp/want" >&2; od -c "$tmp/got" >&2; exit 1
fi
