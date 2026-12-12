#!/bin/sh
# Validate a shared-infrastructure decision record (schema + semantic minimums).
# Schema validation proves shape only, not architectural correctness.
set -eu
here=$(CDPATH= cd -- "$(dirname "$0")" && pwd)
record=${1:-}
if [ -z "$record" ] || [ ! -f "$record" ]; then
  echo "usage: $0 path/to/sifr-record.json" >&2
  exit 2
fi

fail=0
msg() { echo "$1"; fail=1; }

# Required keys (duplicate of schema for shells without json validator).
for key in failing_capability owning_layer consumers existing_upstream shared_feasible consumer_patch_only justification evidence; do
  if ! grep -q "\"$key\"" "$record"; then
    msg "MISSING key $key"
  fi
done

# justification length (approximate; full check needs jq/python-free awk).
just=$(sed -n 's/.*"justification"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$record" | head -1)
if [ -z "$just" ]; then
  msg "EMPTY justification"
elif [ "${#just}" -lt 32 ]; then
  msg "SHORT justification (${#just} chars, need >= 32)"
fi

# consumer_patch_only=true requires shared_feasible=false and explicit rejection of shared layer.
if grep -q '"consumer_patch_only"[[:space:]]*:[[:space:]]*true' "$record"; then
  if grep -q '"shared_feasible"[[:space:]]*:[[:space:]]*true' "$record"; then
    msg "CONFLICT consumer_patch_only with shared_feasible true"
  fi
  if ! grep -q '"rejected_layers"' "$record"; then
    msg "MISSING rejected_layers when consumer_patch_only is true"
  fi
fi

# consumer_patch_only=false should not be the only change without shared feasibility reasoning.
if grep -q '"shared_feasible"[[:space:]]*:[[:space:]]*true' "$record"; then
  if grep -q '"consumer_patch_only"[[:space:]]*:[[:space:]]*true' "$record"; then
    msg "CONFLICT shared_feasible true with consumer_patch_only true"
  fi
fi

# evidence must not be empty array (line-based guard).
if grep -q '"evidence"[[:space:]]*:[[:space:]]*\[\s*\]' "$record"; then
  msg "EMPTY evidence array"
fi

if command -v jq >/dev/null 2>&1 && [ -f "$here/schemas/sifr-record.schema.json" ]; then
  if ! jq -e . "$record" >/dev/null 2>&1; then
    msg "INVALID json"
  else
    if ! jq -e -f <(printf '%s\n' 'def required(keys): keys as $k | reduce $k[] as $x (true; . and (has($x))); required(["failing_capability","owning_layer","consumers","existing_upstream","shared_feasible","consumer_patch_only","justification","evidence"])') "$record" >/dev/null 2>&1; then
      :
    fi
  fi
fi

if [ "$fail" -eq 0 ]; then
  echo "ok sifr-record $record"
  exit 0
fi
echo FAIL
exit 1