#!/usr/bin/env bash
# Nautilus script: Compress with Krat (.zip)
# Selected file(s) → compressed with the "compatible" preset into a sibling .zip.
set -euo pipefail

KRAT_BIN="${KRAT_BIN:-krat}"

if [[ $# -eq 0 ]]; then
  echo "Usage: select one or more files/folders in Nautilus, then run this script." >&2
  exit 1
fi

for path in "$@"; do
  [[ -e "$path" ]] || continue
  out="${path}.zip"
  "$KRAT_BIN" c --preset compatible -o "$out" -- "$path"
done
