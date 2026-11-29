#!/bin/sh
# 7c-bytes.sh <main-binary> <head-binary>: run each scenario with both and compare the bytes.
set -u
A=$1
B=$2
T=$(mktemp -d)
n=0
bad=0
scen() {
  name=$1
  shift
  for which in A B; do
    if [ "$which" = A ]; then bin=$A; else bin=$B; fi
    d=$T/$name-$which
    mkdir -p "$d"
    printf 'x\n' > "$d/doc.md"
    printf 'schema_version = 3\n\n[categories]\nnope = "off"\n' > "$d/cfg.toml"
    printf 'schema_version = 3\n\n[categories]\n"core:nope" = "off"\n' > "$d/qual.toml"
    printf 'schema_version = 3\n\n[categories]\n"a\\"b" = "off"\n' > "$d/quote.toml"
    case $name in proj-*) cp "$d/cfg.toml" "$d/slopvac.toml" ;; esac
    (cd "$d" && env -i HOME="$d" PATH="$PATH" NO_COLOR=1 SLOPVAC_NO_UPDATE_CHECK=1 "$bin" "$@" > out 2> err; echo $? > rc)
  done
  ha=$(cat "$T/$name-A/out" "$T/$name-A/err" "$T/$name-A/rc" | sha256sum | cut -c1-16)
  hb=$(cat "$T/$name-B/out" "$T/$name-B/err" "$T/$name-B/rc" | sha256sum | cut -c1-16)
  n=$((n + 1))
  if [ "$ha" = "$hb" ]; then r=match; else r=DIFFER; bad=$((bad + 1)); fi
  echo "$name rc=$(cat "$T/$name-B/rc") main=$ha head=$hb $r"
  cat "$T/$name-B/out" "$T/$name-B/err"
}
scen category lint --category nope doc.md
scen disable lint --disable nope doc.md
scen qualified lint --category core:nope doc.md
scen quote lint --disable 'a"b' doc.md
scen known lint --category core:orwell doc.md
scen cfg-category lint --config cfg.toml doc.md
scen cfg-qualified lint --config qual.toml doc.md
scen cfg-quote lint --config quote.toml doc.md
scen proj-category lint doc.md
echo "scenarios=$n differ=$bad"
