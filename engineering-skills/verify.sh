#!/bin/sh
# Full engineering-skills verification (not sufficient alone for SKILLS-002 PASS).
set -eu
here=$(CDPATH= cd -- "$(dirname "$0")" && pwd)
fail=0

run() {
  echo "== $*"
  if sh "$@"; then
    :
  else
    fail=1
  fi
}

run "$here/check.sh"
run "$here/discover-rules.sh"
run "$here/fixture-verify.sh"
run "$here/adversarial-verify.sh"
run "$here/validate-sifr-record.sh" "$here/adversarial/samples/A-shared-sifr.json"
run "$here/validate-port-patch-record.sh" "$here/templates/port-patch-shared-egl-darwin.example.json"

if [ "$fail" -eq 0 ]; then
  echo "ok verify.sh"
else
  echo FAIL
  exit 1
fi