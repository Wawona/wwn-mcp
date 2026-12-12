#!/bin/sh
set -eu
here=$(CDPATH= cd -- "$(dirname "$0")" && pwd)

if [ -n "${WAWONA_WORKSPACE:-}" ]; then
  ws=$(CDPATH= cd -- "$WAWONA_WORKSPACE" && pwd)
elif [ -f "$here/../../.cursor/skills/eng/install-manifest.json" ]; then
  ws=$(CDPATH= cd -- "$here/../.." && pwd)
else
  ws=$(CDPATH= cd -- "$here/../.." && pwd)
fi

skills_root=${SKILLS_ROOT:-$ws/.cursor/skills}
fail=0

awk -F '\t' 'NR>1 && NF!=10 { print "COLUMNS " NR " " NF; err=1 } END { exit err+0 }' "$here/catalog.tsv" || fail=1

SKILLS_ROOT="$skills_root" sh "$here/render.sh" >/dev/null

awk -F '\t' -v root="$skills_root" 'NR>1 {
  file = root "/" $1 "/SKILL.md"
  if (system("test -f \"" file "\"") != 0) { print "MISSING " $1; err=1 }
}
END { exit err+0 }' "$here/catalog.tsv" || fail=1

awk -F '\t' 'NR>1 { names[$1]=1; rel[$1]=$9 }
END {
  for (n in rel) {
    m = rel[n]
    gsub(/, */, ",", m)
    split(m, parts, ",")
    for (i in parts) {
      p = parts[i]
      if (p != "" && !(p in names)) { print "RELATED " n " " p; err=1 }
    }
  }
  exit err+0
}' "$here/catalog.tsv" || fail=1

select_for() {
  cap=$1
  awk -F '\t' -v cap="$cap" 'NR>1 {
    n = split($3, tags, ",")
    for (i = 1; i <= n; i++) if (tags[i] == cap) print $1
  }' "$here/catalog.tsv"
}

awk -F '\t' 'NR>1 {
  n = split($3, tags, ",")
  for (i = 1; i <= n; i++) print tags[i] "\t" $1
}' "$here/catalog.tsv" | while IFS="$(printf '\t')" read -r cap skill; do
  if ! select_for "$cap" | grep -qx "$skill"; then
    echo "SELECT $cap missing $skill"
    exit 1
  fi
done || fail=1

if ! grep -q 'The source compiles' "$here/PROCEDURE.md"; then
  echo "PROCEDURE missing false-success list"
  fail=1
fi

for repo in Ports exact Wawona iLand; do
  link="$ws/$repo/.cursor/skills/engineering-director/SKILL.md"
  if [ ! -f "$link" ]; then
    echo "DISCOVERY $repo missing engineering-director"
    fail=1
  fi
done

count=$(awk 'NR>1 { c++ } END { print c+0 }' "$here/catalog.tsv")
if [ "$fail" -eq 0 ]; then
  echo "ok skills=$count workspace=$ws skills_root=$skills_root"
else
  echo FAIL
  exit 1
fi