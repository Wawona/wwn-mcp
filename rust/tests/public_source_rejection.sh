#!/usr/bin/env bash
# Synthetic source admission negatives only. No remote, real corpus or user data.
set -euo pipefail
[ "$#" -eq 1 ] && [ -x "$1" ] || { echo 'usage: public_source_rejection.sh <wwn-mcp-rust-binary>' >&2; exit 2; }
ROOT=$(cd "$(dirname "$0")" && pwd -P)
BINARY=$(cd "$(dirname "$1")" && pwd -P)/$(basename "$1")
umask 077
TMP=$(mktemp -d "${TMPDIR:-/tmp}/wwn-public-source.XXXXXXXX")
trap 'rm -rf "$TMP"' EXIT
mkdir -p "$TMP/alternate/objects/info" "$TMP/promisor/objects/pack" "$TMP/symlink/objects/aa" "$TMP/hardlink/objects/aa" "$TMP/writable/objects" "$TMP/info/objects/info"
printf '/nonexistent\n' > "$TMP/alternate/objects/info/alternates"
: > "$TMP/promisor/objects/pack/pack-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.promisor"
ln -s /nonexistent "$TMP/symlink/objects/aa/bad"
printf 'synthetic\n' > "$TMP/hardlink/original"
ln "$TMP/hardlink/original" "$TMP/hardlink/objects/aa/bad"
chmod 0770 "$TMP/writable/objects"
: > "$TMP/info/objects/info/unsupported"
for kind in alternate promisor symlink hardlink writable info; do
  case "$kind" in
    alternate|info) reason='source object info extensions/alternates are not admitted';;
    promisor) reason='source promisor objects are not admitted';;
    symlink|hardlink) reason='source linked object layout is not admitted';;
    writable) reason='source object directory is group/world writable';;
  esac
  set +e
  "$ROOT/public_corpus_qualification.sh" "$TMP/$kind/objects" "$BINARY" "$TMP" > "$TMP/$kind.log" 2>&1
  rc=$?
  set -e
  [ "$rc" -eq 2 ] && grep -F "$reason" "$TMP/$kind.log" >/dev/null || { cat "$TMP/$kind.log"; exit 1; }
  printf '%s: PASS (rc=%s)\n' "$kind" "$rc"
done
[ -z "$(find "$TMP" -maxdepth 1 -name 'wwn-public-qualification.*' -print -quit)" ] || { echo 'unexpected published qualification directory' >&2; exit 1; }
