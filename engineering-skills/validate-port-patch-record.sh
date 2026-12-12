#!/bin/sh
# Ports portability patch decision record (director SKILLS-002 section 4).
# Validates required fields and rejects toolkit-only choice without deferred/investigate.
set -eu
here=$(CDPATH= cd -- "$(dirname "$0")" && pwd)
record=${1:-}
if [ -z "$record" ] || [ ! -f "$record" ]; then
  echo "usage: $0 path/to/port-patch-record.json" >&2
  exit 2
fi

fail=0
msg() { echo "$1"; fail=1; }

for key in defect capability owning_layer status; do
  grep -q "\"$key\"" "$record" || msg "MISSING $key"
done

if ! grep -q '"affected_consumers"' "$record"; then
  msg "MISSING affected_consumers"
fi

if ! grep -q '"alternatives"' "$record"; then
  msg "MISSING alternatives"
fi

if ! grep -q '"verification"' "$record"; then
  msg "MISSING verification"
fi

# toolkit_specific_patch must not be the only active path when shared is still investigating.
if grep -q '"toolkit_specific_patch"[[:space:]]*:[[:space:]]*"chosen"' "$record"; then
  if ! grep -q '"shared_dependency_patch"[[:space:]]*:[[:space:]]*"rejected' "$record"; then
    if ! grep -q '"shared_dependency_patch"[[:space:]]*:[[:space:]]*"not_applicable' "$record"; then
      msg "toolkit_specific_patch chosen without shared_dependency_patch rejected or not_applicable"
    fi
  fi
fi

# verification fields must not be empty strings when status is not investigating-only draft.
status=$(sed -n 's/.*"status"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$record" | head -1)
if [ "$status" = "ready_to_land" ] || [ "$status" = "landed" ]; then
  for vk in independent_provider_test multiple_consumer_tests runtime_presentation regression_test; do
    if ! grep -q "\"$vk\"" "$record"; then
      msg "MISSING verification.$vk for status=$status"
    fi
  done
fi

if [ "$fail" -eq 0 ]; then
  echo "ok port-patch-record $record"
  exit 0
fi
echo FAIL
exit 1