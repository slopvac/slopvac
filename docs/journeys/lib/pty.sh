#!/bin/sh
# Run a command on a pseudo-terminal, on macOS (BSD script) and on Linux
# (util-linux script). Usage: sh pty.sh CMD [ARG...]
# The exit status is the status of CMD when CMD exits normally. BSD `script`
# reports a child killed by a signal as 1, so do not rely on the status then.
# The two `script`
# programs read their arguments differently: BSD takes `script -q FILE CMD ARG...`,
# util-linux takes `script -qec "CMD ARG..." FILE`.
set -eu
[ "$#" -gt 0 ] || { echo "usage: pty.sh CMD [ARG...]" >&2; exit 2; }
if [ "$(uname -s)" = Darwin ]; then
  exec script -q /dev/null "$@"
fi
line=
for a in "$@"; do
  # The trailing x keeps command substitution from stripping a final newline.
  q=$(printf '%sx' "$a" | sed "s/'/'\\\\''/g")
  q=${q%x}
  line="$line '$q'"
done
# util-linux runs -c through $SHELL, but the quoting above is POSIX.
SHELL=/bin/sh exec script -qec "exec$line" /dev/null
