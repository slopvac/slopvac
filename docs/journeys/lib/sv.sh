# shellcheck shell=sh
# POSIX sh helper for the journey steps. Source it from a step: . "$JLIB"
# sv_run LABEL OUT CMD [ARG...]
#   Runs CMD with its standard output and standard error in the file OUT,
#   records its exit status, and prints "LABEL exit=N" ("exit=N" when LABEL is
#   empty). It never fails under `set -e`, so the step can filter OUT afterwards
#   and the status of the CLI is never hidden by a pipe. The status stays in sv_rc.
# Write CMD as "$SLOPVAC" ARGS, or as env VAR=value "$SLOPVAC" ARGS for a
# variable that applies to one run.
sv_run() {
  sv_label=$1
  sv_out=$2
  shift 2
  sv_rc=0
  "$@" > "$sv_out" 2>&1 || sv_rc=$?
  echo "${sv_label:+$sv_label }exit=$sv_rc"
}
# SV_PTY is the path of pty.sh. Run a command on a pseudo-terminal, on macOS
# and on Linux, as: sv_run LABEL OUT env VAR=value sh "$SV_PTY" "$SLOPVAC" ARGS
# shellcheck disable=SC2034 # The steps that source this file read SV_PTY.
SV_PTY=$(dirname "$JLIB")/pty.sh
