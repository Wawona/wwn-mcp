#!/bin/sh
# Idempotent install of Wawona engineering skills into a multi-repo workspace.
set -eu

here=$(CDPATH= cd -- "$(dirname "$0")" && pwd)
canonical=$here

usage() {
  echo "usage: $0 [--workspace DIR] [--dry-run] [--rollback]" >&2
  exit 2
}

workspace=""
dry=0
rollback=0
while [ $# -gt 0 ]; do
  case "$1" in
    --workspace) workspace=$2; shift 2 ;;
    --dry-run) dry=1; shift ;;
    --rollback) rollback=1; shift ;;
    -h|--help) usage ;;
    *) echo "unknown: $1" >&2; usage ;;
  esac
done

if [ -z "$workspace" ]; then
  if [ -n "${WAWONA_WORKSPACE:-}" ]; then
    workspace=$WAWONA_WORKSPACE
  else
    # Default: parent of wwn-mcp checkout (sibling layout).
    workspace=$(CDPATH= cd -- "$here/../.." && pwd)
  fi
fi
workspace=$(CDPATH= cd -- "$workspace" && pwd)

skills_root="$workspace/.cursor/skills"
eng_dest="$skills_root/eng"
manifest="$eng_dest/install-manifest.json"
repos="Ports exact Wawona iLand"
rules_to_link="shared-infrastructure-first.mdc"

catalog_hash() {
  if command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$canonical/catalog.tsv" | awk '{print $1}'
  else
  cksum < "$canonical/catalog.tsv" | awk '{print $1}'
  fi
}

if [ "$rollback" -eq 1 ]; then
  if [ ! -f "$manifest" ]; then
    echo "no manifest at $manifest" >&2
    exit 1
  fi
  prev=$(sed -n 's/.*"previous_catalog_hash"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$manifest" | head -1)
  echo "rollback: manifest records catalog hash $prev; restore from git at wwn-mcp/engineering-skills and re-run install"
  exit 0
fi

prev_hash=""
if [ -f "$manifest" ]; then
  prev_hash=$(sed -n 's/.*"catalog_hash"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$manifest" | head -1)
fi
new_hash=$(catalog_hash)

run() {
  if [ "$dry" -eq 1 ]; then
    echo "dry-run: $*"
  else
    "$@"
  fi
}

conflicts=0
report_conflict() {
  echo "CONFLICT $1"
  conflicts=1
}

# Preserve non-catalog skills: only touch eng/ and catalog-listed skill dirs.
for skill_dir in "$skills_root"/*; do
  [ -d "$skill_dir" ] || continue
  base=$(basename "$skill_dir")
  [ "$base" = "eng" ] && continue
  if ! awk -F '\t' -v n="$base" 'NR>1 && $1==n { found=1 } END { exit !found }' "$canonical/catalog.tsv"; then
    continue
  fi
  if [ -L "$skill_dir" ]; then
    :
  elif [ -f "$skill_dir/SKILL.md" ]; then
  :
  fi
done

run mkdir -p "$eng_dest"
for f in catalog.tsv PROCEDURE.md PROVENANCE.md defects.json procedures.tsv references.tsv render.sh check.sh verify.sh fixture-verify.sh adversarial-verify.sh validate-sifr-record.sh validate-port-patch-record.sh discover-rules.sh README.md; do
  if [ -f "$canonical/$f" ]; then
    run cp "$canonical/$f" "$eng_dest/$f"
  fi
done
run cp "$canonical/install.sh" "$eng_dest/install.sh"
run mkdir -p "$eng_dest/fixtures" "$eng_dest/adversarial/samples" "$eng_dest/schemas"
run cp -R "$canonical/fixtures/." "$eng_dest/fixtures/" 2>/dev/null || true
run cp -R "$canonical/adversarial/." "$eng_dest/adversarial/" 2>/dev/null || true
run mkdir -p "$eng_dest/templates"
run cp -R "$canonical/templates/." "$eng_dest/templates/" 2>/dev/null || true
run cp "$canonical/schemas/"* "$eng_dest/schemas/" 2>/dev/null || true
run chmod +x "$eng_dest"/*.sh 2>/dev/null || true

SKILLS_ROOT="$skills_root" run sh "$eng_dest/render.sh"

for repo in $repos; do
  repo_skills="$workspace/$repo/.cursor/skills"
  if [ ! -d "$workspace/$repo" ]; then
    echo "SKIP missing repo $repo"
    continue
  fi
  run mkdir -p "$repo_skills"
  eng_link="$repo_skills/eng"
  if [ -e "$eng_link" ] && [ ! -L "$eng_link" ]; then
    run rm -rf "$eng_link"
  fi
  run ln -sfn "../../../.cursor/skills/eng" "$eng_link"
  repo_rules="$workspace/$repo/.cursor/rules"
  run mkdir -p "$repo_rules"
  for rule in $rules_to_link; do
    src="$workspace/.cursor/rules/$rule"
    dest="$repo_rules/$rule"
    if [ ! -f "$src" ]; then
      echo "SKIP missing workspace rule $rule"
      continue
    fi
    if [ -e "$dest" ] && [ ! -L "$dest" ]; then
      report_conflict "$repo/.cursor/rules/$rule is not a symlink"
      continue
    fi
    run ln -sf "../../../.cursor/rules/$rule" "$dest"
  done
  tail -n +2 "$canonical/catalog.tsv" | while IFS="$(printf '\t')" read -r name _rest; do
    target="$repo_skills/$name"
    want="../../../.cursor/skills/$name"
    if [ -e "$target" ] && [ ! -L "$target" ]; then
      report_conflict "$repo/.cursor/skills/$name is not a symlink"
      continue
    fi
    if [ -L "$target" ]; then
      cur=$(readlink "$target" || true)
      if [ "$cur" != "$want" ]; then
        report_conflict "$repo/.cursor/skills/$name -> $cur (want $want)"
      fi
    else
      run ln -sf "$want" "$target"
    fi
  done
done

if [ "$conflicts" -ne 0 ] && [ "$dry" -eq 0 ]; then
  echo FAIL conflicts=$conflicts
  exit 1
fi

if [ "$dry" -eq 0 ]; then
  ts=$(date -u +"%Y-%m-%dT%H:%M:%SZ")
  {
    printf '{\n'
    printf '  "installed_at": "%s",\n' "$ts"
    printf '  "canonical": "%s",\n' "$canonical"
    printf '  "workspace": "%s",\n' "$workspace"
    printf '  "catalog_hash": "%s",\n' "$new_hash"
    printf '  "previous_catalog_hash": "%s",\n' "${prev_hash:-}"
    printf '  "skill_count": %s\n' "$(tail -n +2 "$canonical/catalog.tsv" | wc -l | tr -d ' ')"
    printf '}\n'
  } > "$manifest"
fi

echo "ok installed workspace=$workspace skills=$(tail -n +2 "$canonical/catalog.tsv" | wc -l | tr -d ' ') catalog_hash=$new_hash dry=$dry"