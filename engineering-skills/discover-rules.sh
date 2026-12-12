#!/bin/sh
# Rules do not inherit from parent workspace when a child repo is opened alone.
set -eu
here=$(CDPATH= cd -- "$(dirname "$0")" && pwd)
ws=${WAWONA_WORKSPACE:-$(CDPATH= cd -- "$here/../.." && pwd)}
ws=$(CDPATH= cd -- "$ws" && pwd)
fail=0

required_rules="shared-infrastructure-first.mdc"
repos="Ports exact Wawona iLand"

if [ ! -f "$ws/.cursor/rules/shared-infrastructure-first.mdc" ]; then
  echo "FAIL workspace missing shared-infrastructure-first.mdc"
  exit 1
fi
echo "PASS workspace shared-infrastructure-first.mdc"

for repo in $repos; do
  rules_dir="$ws/$repo/.cursor/rules"
  if [ ! -d "$ws/$repo" ]; then
    echo "SKIP $repo absent"
    continue
  fi
  for rule in $required_rules; do
    path="$rules_dir/$rule"
    if [ ! -f "$path" ]; then
      echo "DISCOVERY $repo missing $rule"
      fail=1
    elif [ -L "$path" ]; then
      target=$(readlink "$path" || true)
      echo "PASS $repo $rule -> $target"
    else
      echo "PASS $repo $rule (file)"
    fi
  done
done

if [ "$fail" -eq 0 ]; then
  echo "ok discover-rules workspace=$ws"
else
  echo "HINT run install.sh to symlink workspace rules into child repos"
  echo FAIL
  exit 1
fi