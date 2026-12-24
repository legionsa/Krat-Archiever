#!/usr/bin/env bash
# Nautilus script: Compress with Krat (.zpaq)
# Selected file(s) → compressed with the "extreme" preset into a sibling .zpaq.
set -euo pipefail

KRAT_BIN="${KRAT_BIN:-krat}"

if [[ $# -eq 0 ]]; then
  echo "Usage: select one or more files/folders in Nautilus, then run this script." >&2
  exit 1
fi

for path in "$@"; do
  [[ -e "$path" ]] || continue
  out="${path}.zpaq"
  "$KRAT_BIN" c --preset extreme -o "$out" -- "$path"
done
