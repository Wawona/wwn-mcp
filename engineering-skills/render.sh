#!/bin/sh
# Generate workspace SKILL.md wrappers from catalog.tsv (+ optional procedures.tsv).
set -eu
here=$(CDPATH= cd -- "$(dirname "$0")" && pwd)
root=$(CDPATH= cd -- "$here/.." && pwd)
skills_root=${SKILLS_ROOT:-$(CDPATH= cd -- "$here/../../.cursor/skills" 2>/dev/null && pwd || echo "$root/../.cursor/skills")}
catalog="$here/catalog.tsv"
procedures="$here/procedures.tsv"
references="$here/references.tsv"

extra_for() {
  skill=$1
  if [ ! -f "$procedures" ]; then
    return 0
  fi
  awk -F '\t' -v s="$skill" '
    $1 == s && $2 != "" {
      n = split($2, parts, "|")
      for (i = 1; i <= n; i++) print parts[i]
    }
  ' "$procedures"
}

refs_for() {
  skill=$1
  field=$2
  if [ ! -f "$references" ]; then
    return 0
  fi
  awk -F '\t' -v s="$skill" -v f="$field" '
    $1 == s && f == "tools" && $2 != "" {
      n = split($2, parts, ";")
      for (i = 1; i <= n; i++) print parts[i]
    }
    $1 == s && f == "refs" && $3 != "" {
      n = split($3, parts, ";")
      for (i = 1; i <= n; i++) print parts[i]
    }
  ' "$references"
}

tail -n +2 "$catalog" | while IFS="$(printf '\t')" read -r name group tags purpose when verify fail bounds related equiv
do
  dir="$skills_root/$name"
  mkdir -p "$dir"
  {
    printf '%s\n' "---"
    printf 'name: %s\n' "$name"
    printf 'description: %s Use when: %s\n' "$purpose" "$when"
    printf '%s\n' "---"
    printf '\n# %s\n\n%s\n' "$name" "$purpose"
    printf '\nGroup: %s. Tags: %s.\n' "$group" "$tags"
    if [ -n "$equiv" ]; then
      printf '\nExisting implementation: `%s`. This file is the workspace entry. Do not copy that body.\n' "$equiv"
    fi
    printf '\n## Activate\n\n%s\n' "$when"
    printf '\n## Inputs\n\nThe failing artifact, the command that produced it, and the capability tag.\n'
    printf '\n## Procedure\n\n1. Read `../eng/PROCEDURE.md`.\n2. Apply the verify check to the artifact named in the input. Stop when the fail condition is true.\n'
    extra_for "$name" | while IFS= read -r line; do
      [ -n "$line" ] || continue
      printf '%s\n' "$line"
    done
    printf '\n## Verify\n\n%s\n' "$verify"
    printf '\n## Fail\n\n%s\n' "$fail"
    printf '\n## Output\n\nAn evidence record with the artifact identity and the remaining gap.\n'
    printf '\n## Bounds\n\n%s\n' "$bounds"
    if refs_for "$name" tools | grep -q .; then
      printf '\n## Tools\n\n'
      refs_for "$name" tools | while IFS= read -r line; do
        [ -n "$line" ] || continue
        printf '%s\n' "- $line"
      done
    fi
    if refs_for "$name" refs | grep -q .; then
      printf '\n## References\n\n'
      refs_for "$name" refs | while IFS= read -r line; do
        [ -n "$line" ] || continue
        printf '%s\n' "- $line"
      done
    fi
    printf '\n## Related\n\n%s\n' "$related"
  } > "$dir/SKILL.md"
done
echo "rendered $(tail -n +2 "$catalog" | wc -l | tr -d ' ') skills into $skills_root"