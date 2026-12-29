#!/usr/bin/env bash
# One real, bounded PUBLIC Wawona development snapshot; no remote fetch,
# checkout, submodule, production index, or claim of current runtime support.
set -euo pipefail
if [ "$#" -ne 3 ]; then
  echo 'usage: public_corpus_qualification.sh <trusted-public-Wawona-git-object-directory> <wwn-mcp-rust-binary> <existing-output-parent>' >&2
  exit 2
fi
# This operator-only fixture requires an owner-controlled, offline public
# object database. Never accept an arbitrary repository/worktree/config.
[ -d "$1" ] && [ ! -L "$1" ] && [ -O "$1" ] || { echo 'source must be a trusted owned Git object directory' >&2; exit 2; }
SOURCE=$(cd "$1" && pwd -P)
check_dir() {
  local dir=$1 unsafe
  [ -d "$dir" ] && [ ! -L "$dir" ] && [ -O "$dir" ] || { echo 'unsafe source object directory' >&2; exit 2; }
  unsafe=$(find "$dir" -prune \( -perm -020 -o -perm -002 \) -print)
  [ -z "$unsafe" ] || { echo 'source object directory is group/world writable' >&2; exit 2; }
}
check_dir "$SOURCE"
for dir in "$SOURCE/info" "$SOURCE/pack"; do
  if [ -e "$dir" ] || [ -L "$dir" ]; then
    check_dir "$dir"
  fi
done
# No alternates, remote object metadata or promisor packs, even for trusted
# local inputs. The sealed destination performs its own complete layout check.
if [ -d "$SOURCE/info" ] && [ -n "$(find "$SOURCE/info" -mindepth 1 -maxdepth 1 -print -quit)" ]; then
  echo 'source object info extensions/alternates are not admitted' >&2; exit 2
fi
unsafe=$(find "$SOURCE" -maxdepth 2 \( -type l -o -type f -links +1 \) -print -quit)
[ -z "$unsafe" ] || { echo 'source linked object layout is not admitted' >&2; exit 2; }
for p in "$SOURCE"/pack/*.promisor; do
  [ ! -e "$p" ] && [ ! -L "$p" ] || { echo 'source promisor objects are not admitted' >&2; exit 2; }
done
BINARY=$(cd "$(dirname "$2")" && pwd -P)/$(basename "$2")
PARENT=$(cd "$3" && pwd -P)
[ -x "$BINARY" ] || { echo 'missing Rust binary' >&2; exit 2; }
# Public refs/heads/development independently observed 2026-12-29.
PIN=557976c140e038c2cc1dcfc83e5ce50121384cc2
URL=https://github.com/Wawona/Wawona.git
umask 077
RUN=$(mktemp -d "$PARENT/wwn-public-qualification.XXXXXXXX")
DATA="$RUN/data"
MIRROR="$DATA/corpus/wawona-public"
CONTEXT="$RUN/source-context"
mkdir -p "$MIRROR" "$CONTEXT"
echo "qualification=$RUN"
command -v jq >/dev/null || { echo 'jq is required for qualification assertions' >&2; exit 2; }
# Neither source nor destination reads existing repository config. Source Git
# runs in a disposable empty context with only the selected object directory.
git_env() {
  env -i PATH=/usr/bin:/bin GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null \
    GIT_TERMINAL_PROMPT=0 GIT_ALLOW_PROTOCOL= GIT_NO_LAZY_FETCH=1 GIT_NO_REPLACE_OBJECTS=1 "$@"
}
git_safe() { git_env /usr/bin/git -c core.hooksPath=/dev/null "$@"; }
git_source() { git_env GIT_OBJECT_DIRECTORY="$SOURCE" /usr/bin/git --git-dir="$CONTEXT" -c core.hooksPath=/dev/null "$@"; }
git_safe -C "$CONTEXT" init --bare --template= -q
git_safe -C "$MIRROR" init --bare --template= -q
git_safe -C "$MIRROR" config remote.origin.url "$URL"
: > "$RUN/objects.tsv"
bytes=0
copy_object() {
  local id=$1 type=$2 n actual
  case "$id" in *[!0-9a-f]*) echo 'invalid Git object ID' >&2; exit 1;; esac
  [ "${#id}" -eq 40 ] || { echo 'invalid object ID length' >&2; exit 1; }
  if grep -q "^$id " "$RUN/objects.tsv"; then return; fi
  [ "$(git_source cat-file -t "$id")" = "$type" ] || { echo 'object type mismatch' >&2; exit 1; }
  n=$(git_source cat-file -s "$id")
  case "$n" in ''|*[!0-9]*) exit 1;; esac
  [ "$n" -le 1048576 ] || { echo 'individual object exceeds 1MiB' >&2; exit 1; }
  bytes=$((bytes+n))
  [ "$bytes" -le 26214400 ] || { echo 'public source exceeds 25MiB budget' >&2; exit 1; }
  actual=$(git_source cat-file "$type" "$id" | git_safe -C "$MIRROR" hash-object -w -t "$type" --stdin)
  [ "$actual" = "$id" ] || { echo 'object hash mismatch' >&2; exit 1; }
  printf '%s %s %s\n' "$id" "$type" "$n" >> "$RUN/objects.tsv"
}
# Git checks the root .gitattributes blob when admitting its tree. Copy
# this exact public metadata object before the root tree, but do not index it.
copy_object "$(git_source rev-parse "$PIN:.gitattributes")" blob
copy_object "$PIN" commit
copy_object "$(git_source rev-parse "$PIN^{tree}")" tree
# Fixed literal paths. Preserve complete ancestor tree bytes, but copy only
# required blob objects. This is an object-verified literal-scope subset,
# not a complete Git mirror or a new fabricated commit.
FILES=(
  README.md
  platforms.json
  docs/agent-rules/wawona-all-targets.md
  docs/agent-rules/wawona-platform-targets.md
  docs/2026-SOURCE-OF-TRUTH.md
  docs/2026-SOURCE-LAYOUT-RULES.md
  docs/ui-quality/platform-concepts/ALL_TARGETS_STATUS.md
  docs/2026-UI-PARITY-CHECKLIST.md
  docs/2026-UI-DESIGN.md
  docs/2026-build-ci-optimization.md
)
for path in "${FILES[@]}"; do
  prefix=$(dirname "$path")
  while [ "$prefix" != . ]; do
    copy_object "$(git_source rev-parse "$PIN:$prefix")" tree
    prefix=$(dirname "$prefix")
  done
  copy_object "$(git_source rev-parse "$PIN:$path")" blob
done
{
  printf '[[source]]\nname = "wawona-public"\nproject = "wawona"\nkind = "git"\npublic = true\nurl = "%s"\nref = "%s"\ninclude = [\n' "$URL" "$PIN"
  printf '  "%s",\n' "${FILES[@]}"
  printf ']\nlicense = "MIT"\nplatform = ["all"]\n'
} > "$RUN/corpus.toml"
# No inherited model, dataset or corpus overrides; only explicit selections.
run_mcp() {
  env -i PATH=/usr/bin:/bin "$BINARY" --data-dir "$DATA" --manifest "$RUN/corpus.toml" "$@"
}
run_mcp index > "$RUN/index.json"
run_mcp info > "$RUN/info.json"
jq -e '.files == 10 and .chunks == 50 and .embed_backend == "hashing" and .durability == "synced"' "$RUN/index.json" >/dev/null
jq -e --arg pin "$PIN" '.chunks == 50 and .state == "readable" and .source_shas == {"wawona-public":$pin} and .hybrid_state == "pending-vector-admission" and .model==null and .embed_dim==null and .admitted_embedding==null and .requested_model_metadata=="BAAI/bge-small-en-v1.5" and .requested_embed_dim==384' "$RUN/info.json" >/dev/null
# Actual protocol exchange and real ranking. Result citations must all point to
# the immutable selected commit, not moving HEAD or a local filesystem path.
run_mcp serve > "$RUN/queries.jsonl" <<'JSONL'
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"public-qualification","version":"1"}}}
{"jsonrpc":"2.0","method":"notifications/initialized","params":{}}
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"list_projects","arguments":{}}}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"search","arguments":{"query":"ALL_TARGETS DESKTOP_TARGETS platforms.json","project":"wawona","top_k":8}}}
{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"search_docs","arguments":{"query":"never silently omit a target","project":"wawona","top_k":5}}}
{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"get_architecture","arguments":{"topic":"one app.contract native UI platform capability gates","top_k":5}}}
{"jsonrpc":"2.0","id":6,"method":"resources/read","params":{"uri":"wwn://status"}}
{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"get_capability","arguments":{"platform":"ios"}}}
{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"search_lexical","arguments":{"query":"ALL_TARGETS DESKTOP_TARGETS","project":"wawona","kind":"text","top_k":4}}}
{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"read_document","arguments":{"ref":"wawona-public/platforms.json","start":1,"end":30}}}
JSONL
jq -e -s 'length == 9 and (map(.id) == [1,2,3,4,5,6,7,8,9])' "$RUN/queries.jsonl" >/dev/null
jq -e 'select(.id==2)|.result.isError == false and (.result.content[0].text|fromjson) == [{"project":"wawona","chunks":50}]' "$RUN/queries.jsonl" >/dev/null
for id in 3 4 5 8; do
  jq -e --argjson id "$id" --arg pin "$PIN" 'select(.id==$id)|.result.isError==false and (.result.content[0].text|fromjson|length>0 and all(.[]; .project=="wawona" and (.url|startswith("https://github.com/Wawona/Wawona/blob/"+$pin+"/"))))' "$RUN/queries.jsonl" >/dev/null
done
jq -e 'select(.id==4)|.result.content[0].text|fromjson|any(.[]; .path=="docs/agent-rules/wawona-all-targets.md" and (.snippet|contains("Never silently omit a target")))' "$RUN/queries.jsonl" >/dev/null
jq -e --arg pin "$PIN" 'select(.id==6)|.result.contents[0].text|fromjson|.source_shas=={"wawona-public":$pin} and .hybrid_state=="admitted-hashing" and .hybrid_search_supported==true and .model==null and .admitted_embedding=={"backend":"hashing","algorithm":"python-md5-ascii-lower-l2-v1","format":"f32-le","model_metadata":"BAAI/bge-small-en-v1.5","dimension":384}' "$RUN/queries.jsonl" >/dev/null
jq -e 'select(.id==7)|.error.code==-32602 and (.error.message|contains("unavailable"))' "$RUN/queries.jsonl" >/dev/null
jq -e 'select(.id==9)|.result.isError==true and (.result.content[0].text|contains("read indexed chunk ID"))' "$RUN/queries.jsonl" >/dev/null
CHUNK=$(jq -er 'select(.id==8)|.result.content[0].text|fromjson|map(select(.path=="platforms.json" and .lines==[1,60]))|.[0].chunk_id' "$RUN/queries.jsonl")
{
  printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"public-qualification","version":"1"}}}' '{"jsonrpc":"2.0","method":"notifications/initialized","params":{}}'
  jq -cn --arg ref "$CHUNK" '{jsonrpc:"2.0",id:2,method:"tools/call",params:{name:"read_document",arguments:{ref:$ref}}}'
} | run_mcp serve > "$RUN/read-chunk.jsonl"
jq -e --arg pin "$PIN" 'select(.id==2)|.result.isError==false and (.result.content[0].text|fromjson|.lines==[1,60] and .path=="platforms.json" and .url==("https://github.com/Wawona/Wawona/blob/"+$pin+"/platforms.json"))' "$RUN/read-chunk.jsonl" >/dev/null
jq -r 'select(.id==2)|.result.content[0].text|fromjson|.text' "$RUN/read-chunk.jsonl" > "$RUN/read-chunk.txt"
git_source cat-file blob "$PIN:platforms.json" > "$RUN/platforms.json"
sed -n '1,60p' "$RUN/platforms.json" > "$RUN/expected-chunk.txt"
cmp "$RUN/read-chunk.txt" "$RUN/expected-chunk.txt"
# Scope is not runtime qualification. Verify actual declared inventory at the
# immutable pin; do not promote stale prose/catalog claims into a capability API.
jq -e '.version==1 and (.aliases.ALL_TARGETS|length)==15 and (.aliases.ALL_TARGETS|sort)==([.targets[].id]|sort) and (.aliases.DESKTOP_TARGETS|index("linux"))!=null' "$RUN/platforms.json" >/dev/null
cat "$RUN/index.json"
cat "$RUN/info.json"
echo 'PASS: pinned public corpus, actual hybrid/lexical/architecture retrieval, exact chunk bytes, 15 declared targets, unavailable capability API, no bare-file read'
printf 'pinned=%s files=%s copied_objects=%s source_object_bytes=%s\n' "$PIN" "${#FILES[@]}" "$(wc -l < "$RUN/objects.tsv" | tr -d ' ')" "$bytes"
