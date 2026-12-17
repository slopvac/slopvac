#!/bin/sh
# Run a command on a pseudo-terminal, on macOS (BSD script) and on Linux
# (util-linux script). Usage: sh pty.sh CMD [ARG...]
# The exit status is the status of CMD on both hosts. The two `script`
# programs read their arguments differently: BSD takes `script -q FILE CMD ARG...`,
# util-linux takes `script -qec "CMD ARG..." FILE`.
set -eu
[ "$#" -gt 0 ] || { echo "usage: pty.sh CMD [ARG...]" >&2; exit 2; }
if [ "$(uname -s)" = Darwin ]; then
  exec script -q /dev/null "$@"
fi
line=
for a in "$@"; do
  q=$(printf '%s' "$a" | sed "s/'/'\\\\''/g")
  line="$line '$q'"
done
exec script -qec "exec$line" /dev/null
