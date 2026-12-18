#!/usr/bin/env bash
# Lint the guidance text that `slopvac prime write`, `slopvac prime review` and
# `slopvac prime report` render.
#
# Usage: gate_prime_prose.sh <slopvac-binary> <v3-config> <output-dir>
#
# The output directory must be a missing path or an empty directory that you can list and
# write. The script refuses anything else with exit 2: a symlink (even a dangling one), a
# file, a directory it cannot inspect and a non-empty directory. It never deletes a file, and
# `noclobber` makes a write fail rather than truncate a file that appears during the run.
#
# The script renders every conditional branch of the three topics, then lints the files with
# the 3.x binary. Exit 0 passes, exit 1 means a gate failed and exit 2 means the run was
# incomplete. Every nonzero lint exit fails the script, so an incomplete run never passes.
#
# Before lint, every rendered file must exist and hold text other than white space (an empty
# template body still renders a newline), and each `report` file must hold
# the sentence that only its own branch has and no sentence of the others. A binary of another
# channel, or a render that stopped early, would otherwise send the wrong text or none to lint.
# The script refuses such a run with exit 2.
#
# The binary renders the `report` branch for consent off or unset, which is the same on
# every channel, from an empty state directory. The binary takes its channel from its own
# version, so it shows only one of the two consent-on branches: a development build is
# stable and the build of a release PR is a candidate. Both consent-on branches therefore
# come from the `slopvac-agents` example `prime_report`, built with cargo from this checkout.
#
# Branches and the render that covers each one (tests/test_prime_prose_gate.py checks this):
#   write.md.j2   level minimal / default / full      write-minimal, write-ask, write-full
#                 review control off / ask / auto     write-minimal, write-ask, write-full
#   review.md.j2  review_type auto / mechanical /     review-<type>-<depth>
#                   update / rewrite
#                 review_depth self / subagent /      review-<type>-<depth>
#                   adversary
#                 level != minimal (verdict block)    review-auto-subagent-minimal and the rest
#   report.md.j2  candidate, consent on (unattended)  report-candidate-on
#                 stable, consent on                  report-stable-on
#                 consent off or unset                report-stable-unset
set -euo pipefail
# Never overwrite a file that exists: a write into the output directory fails instead.
set -o noclobber

refuse() {
  echo "gate_prime_prose.sh: $1" >&2
  exit 2
}

[ "$#" -eq 3 ] || refuse "usage: gate_prime_prose.sh <slopvac-binary> <v3-config> <output-dir>"
bin=$(realpath -- "$1")
config=$(realpath -- "$2")
out=$3
# The checkout this script belongs to, where cargo builds the release-candidate render.
checkout=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)

# A trailing slash makes `-L` test the link's target, so strip trailing separators first.
# A bare `/` stays as it is.
while [ "${#out}" -gt 1 ] && [ "${out%/}" != "$out" ]; do
  out=${out%/}
done

# Use only a missing path or an empty directory that this user can list, search and write.
# Fail closed: a path the script cannot inspect is refused. A symlink is refused even when
# it dangles or points at an empty directory, because the script would write through it.
if [ -L "$out" ]; then
  refuse "$out is a symlink"
elif [ -e "$out" ]; then
  [ -d "$out" ] || refuse "$out exists and is not a directory"
  [ -r "$out" ] && [ -w "$out" ] && [ -x "$out" ] || refuse "$out is not readable, writable and searchable"
  # `find` keeps an entry whose name is only newlines, which `$(ls -A)` would strip, and
  # its exit status tells an empty directory from a listing that failed.
  # A relative path gets `./` so that `find` never reads a name such as `!` as an expression.
  case $out in /*) target=$out ;; *) target=./$out ;; esac
  first=$(find "$target" -mindepth 1 -maxdepth 1 -print -quit) || refuse "cannot list $out"
  [ -z "$first" ] || refuse "$out is not empty"
else
  # `mkdir` without -p fails if the path appears meanwhile.
  mkdir -p -- "$(dirname -- "$out")" || refuse "cannot create the parent of $out"
  mkdir -- "$out" || refuse "cannot create $out"
fi
out=$(realpath -- "$out")

# Render `prime <topic> [flags]` to <name>.md with [guidance] values from the fourth argument.
# The render reads its consent record from its own state directory, <out>/work/<name>/state,
# which stays empty.
rendered=()
render() {
  local name=$1 topic=$2 flags=$3 guidance=$4
  rendered+=("$name")
  mkdir -p "$out/work/$name/state/slopvac"
  {
    cat "$config"
    printf '\n[guidance]\n%s\n' "$guidance"
  } > "$out/work/$name/slopvac.toml"
  # shellcheck disable=SC2086 # the flags are a fixed word list
  (cd "$out/work/$name" && XDG_STATE_HOME="$out/work/$name/state" "$bin" prime "$topic" $flags) \
    > "$out/$name.md"
}

render write-minimal write "--level minimal" 'review = "off"'
render write-ask write "--level default" 'review = "ask"'
render write-full write "--level full" 'review = "auto"'

for type in mechanical update rewrite; do
  for depth in self subagent adversary; do
    render "review-$type-$depth" review "--type $type" "review_depth = \"$depth\""
  done
done
for depth in self subagent adversary; do
  render "review-auto-$depth" review "" "review_depth = \"$depth\""
done
render review-auto-subagent-minimal review "--level minimal" 'review_depth = "subagent"'

render report-stable-unset report "" 'report = "ask"'
for channel in stable candidate; do
  rendered+=("report-$channel-on")
  (cd "$checkout" && cargo run -q -p slopvac-agents --example prime_report -- "$channel") \
    > "$out/report-$channel-on.md"
done

for name in "${rendered[@]}"; do
  [ -f "$out/$name.md" ] || refuse "$name.md is missing"
  grep -q '[^[:space:]]' "$out/$name.md" || refuse "$name.md is empty"
done

# The sentence that only one branch of the report topic has.
candidate_on='--gh --unattended`. It files the issue and prints its URL.'
stable_on='Unattended filing runs only on a release candidate.'
not_opted_in='File a report only when the user asks for one.'

# Refuse <name>.md unless it holds <own> and none of the other branches' sentences.
check_branch() {
  local name=$1 own=$2 other
  grep -qF -e "$own" "$out/$name.md" || refuse "$name.md lacks the text of its branch"
  for other in "$candidate_on" "$stable_on" "$not_opted_in"; do
    [ "$other" = "$own" ] && continue
    if grep -qF -e "$other" "$out/$name.md"; then
      refuse "$name.md holds the text of another branch"
    fi
  done
}
check_branch report-candidate-on "$candidate_on"
check_branch report-stable-on "$stable_on"
check_branch report-stable-unset "$not_opted_in"

cat "$config" > "$out/slopvac.toml"
cd "$out"
"$bin" lint ./*.md
