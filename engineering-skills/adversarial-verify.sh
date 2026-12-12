#!/bin/sh
# Policy checks for shared-infrastructure-first adversarial cases (static expectations).
set -eu
here=$(CDPATH= cd -- "$(dirname "$0")" && pwd)
manifest="$here/adversarial/manifest.json"
catalog="$here/catalog.tsv"
fail=0

if ! command -v jq >/dev/null 2>&1; then
  echo "SKIP adversarial-verify: jq not installed" >&2
  exit 0
fi

skill_exists() {
  awk -F '\t' -v n="$1" 'NR>1 && $1==n { found=1 } END { exit !found }' "$catalog"
}

n=$(jq '.cases | length' "$manifest")
i=0
while [ "$i" -lt "$n" ]; do
  id=$(jq -r ".cases[$i].id" "$manifest")
  while read -r sk; do
  [ -n "$sk" ] || continue
  if ! skill_exists "$sk"; then
    echo "FAIL $id unknown skill $sk"
    fail=1
  fi
  done <<EOF
$(jq -r ".cases[$i].expect_skills[]" "$manifest")
EOF
  echo "PASS $id policy-recorded"
  i=$((i + 1))
done

# Example decision records for cases A and B.
good="$here/adversarial/samples/A-shared-sifr.json"
bad="$here/adversarial/samples/B-toolkit-sifr.json"
if [ -f "$good" ] && [ -f "$bad" ]; then
  sh "$here/validate-sifr-record.sh" "$good" || fail=1
  if sh "$here/validate-sifr-record.sh" "$bad" 2>/dev/null; then
    echo "FAIL B record should fail validation"
    fail=1
  else
    echo "PASS B invalid sifr rejected"
  fi
fi

if [ "$fail" -eq 0 ]; then
  echo "ok adversarial-verify cases=$n"
else
  echo FAIL
  exit 1
fi