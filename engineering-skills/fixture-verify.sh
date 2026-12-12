#!/bin/sh
# Partial semantic verification: tag-based skill selection vs fixtures/manifest.json
set -eu
here=$(CDPATH= cd -- "$(dirname "$0")" && pwd)
catalog="$here/catalog.tsv"
manifest="$here/fixtures/manifest.json"
fail=0

select_for() {
  cap=$1
  awk -F '\t' -v cap="$cap" 'NR>1 {
    n = split($3, tags, ",")
    for (i = 1; i <= n; i++) if (tags[i] == cap) print $1
  }' "$catalog"
}

union_caps() {
  caps=$1
  out=""
  for cap in $caps; do
    for skill in $(select_for "$cap"); do
      out="$out $skill"
    done
  done
  echo "$out" | tr ' ' '\n' | sort -u
}

if [ ! -f "$manifest" ]; then
  echo "missing $manifest" >&2
  exit 2
fi

if ! command -v jq >/dev/null 2>&1; then
  echo "SKIP fixture-verify: jq not installed" >&2
  exit 0
fi

n=$(jq '.fixtures | length' "$manifest")
i=0
while [ "$i" -lt "$n" ]; do
  id=$(jq -r ".fixtures[$i].id" "$manifest")
  cap=$(jq -r ".fixtures[$i].capability" "$manifest")
  extra=$(jq -r --argjson idx "$i" '.fixtures[$idx].secondary_capabilities[]? // empty' "$manifest" | tr '\n' ' ')
  selected=$(union_caps "$cap $extra")
  req=$(jq -r ".fixtures[$i].required_skills[]" "$manifest" | sort -u)
  missing=""
  for skill in $req; do
    if ! echo "$selected" | grep -qx "$skill"; then
      missing="$missing $skill"
    fi
  done
  if [ -n "$missing" ]; then
    echo "FAIL $id caps=$cap$extra missing skills:$missing"
    fail=1
  else
    echo "PASS $id caps=$cap$extra"
  fi
  i=$((i + 1))
done

if [ "$fail" -eq 0 ]; then
  echo "ok fixture-verify count=$n"
else
  echo FAIL
  exit 1
fi