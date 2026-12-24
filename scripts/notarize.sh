#!/usr/bin/env bash
# notarize.sh — Codesign and notarize a Krat macOS app bundle and/or DMG.
# Usage: ./scripts/notarize.sh <app_bundle_path_or_name> [dmg_path]
#
# Environment required:
#   CODESIGN_IDENTITY (or APPLE_SIGNING_IDENTITY) — e.g. "Apple Development: ..."
#   APPLE_ID
#   APPLE_TEAM_ID
#   APPLE_APP_PASSWORD   (app-specific password, not your iCloud password)
#
# Signs the app with hardened runtime + packaging/macos/entitlements.plist,
# signs nested binaries, creates a ditto zip, submits to notarytool --wait,
# staples the app and (if given) the DMG, then verifies with spctl.
#
# NOTE: signing/notarization require maintainer credentials and are intended
# for CI (GitHub Actions), not for local execution on a host without
# signing identities. Missing env/identity produces clear errors.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

APP_ARG="${1:-}"
DMG_ARG="${2:-}"

if [[ -z "$APP_ARG" ]]; then
  echo "error: usage: $0 <app_bundle_path> [dmg_path]" >&2
  exit 2
fi

# Resolve the app bundle path
APP_PATH="$APP_ARG"
if [[ ! -e "$APP_PATH" ]]; then
  # Allow passing just the bundle name inside target/release/bundle/macos
  CANDIDATE="target/release/bundle/macos/${APP_ARG}"
  if [[ -d "$CANDIDATE" ]]; then APP_PATH="$CANDIDATE"; fi
fi
if [[ ! -d "$APP_PATH" ]]; then
  echo "error: app bundle not found: $APP_ARG" >&2
  exit 2
fi

ENTITLEMENTS="packaging/macos/entitlements.plist"
if [[ ! -f "$ENTITLEMENTS" ]]; then
  echo "error: entitlements file not found: $ENTITLEMENTS" >&2
  exit 2
fi

# Resolve signing identity
CODESIGN_IDENTITY="${CODESIGN_IDENTITY:-${APPLE_SIGNING_IDENTITY:-}}"
APPLE_ID="${APPLE_ID:-}"
APPLE_TEAM_ID="${APPLE_TEAM_ID:-}"
APPLE_APP_PASSWORD="${APPLE_APP_PASSWORD:-}"

missing=()
[[ -z "$CODESIGN_IDENTITY" ]] && missing+=("CODESIGN_IDENTITY (or APPLE_SIGNING_IDENTITY)")
[[ -z "$APPLE_ID" ]] && missing+=("APPLE_ID")
[[ -z "$APPLE_TEAM_ID" ]] && missing+=("APPLE_TEAM_ID")
[[ -z "$APPLE_APP_PASSWORD" ]] && missing+=("APPLE_APP_PASSWORD")

if [[ ${#missing[@]} -gt 0 ]]; then
  echo "error: missing required environment variables for notarization:" >&2
  for m in "${missing[@]}"; do echo "  - $m" >&2; done
  echo "Set these secrets in CI (GitHub Actions) — they are not available on this host." >&2
  exit 2
fi

if ! security find-identity -v -p codesigning 2>/dev/null | grep -q "$CODESIGN_IDENTITY"; then
  echo "error: code signing identity not found in keychain: $CODESIGN_IDENTITY" >&2
  echo "Available identities:" >&2
  security find-identity -v -p codesigning 2>/dev/null || true
  exit 2
fi

echo "[notarize] identity: $CODESIGN_IDENTITY"
echo "[notarize] app: $APP_PATH"
[[ -n "$DMG_ARG" ]] && echo "[notarize] dmg: $DMG_ARG"

# Sign nested binaries first (deepest first), then the bundle.
echo "[notarize] signing nested binaries"
find "$APP_PATH" -type f -perm -u+x -print0 | sort -rz | while IFS= read -r -d '' bin; do
  codesign --sign "$CODESIGN_IDENTITY" --timestamp --entitlements "$ENTITLEMENTS" --options runtime "$bin" >/dev/null
done

echo "[notarize] signing app bundle with hardened runtime"
codesign --sign "$CODESIGN_IDENTITY" --timestamp --entitlements "$ENTITLEMENTS" \
  --options runtime --deep "$APP_PATH"

# Verify the signature
echo "[notarize] verifying app signature"
codesign --verify --deep --strict --verbose=2 "$APP_PATH"

# Ditto zip for notarytool submission
ZIP_PATH="${APP_PATH}.zip"
echo "[notarize] creating ditto zip: $ZIP_PATH"
ditto -c -k --keepParent "$APP_PATH" "$ZIP_PATH"

# Submit to Apple Notary Service
echo "[notarize] submitting to notarytool (--wait)"
RESULT_JSON="$(mktemp)"
xcrun notarytool submit "$ZIP_PATH" \
  --apple-id "$APPLE_ID" \
  --team-id "$APPLE_TEAM_ID" \
  --password "$APPLE_APP_PASSWORD" \
  --wait \
  --output-format json > "$RESULT_JSON"

if ! grep -q '"status": "Accepted"' "$RESULT_JSON"; then
  echo "error: notarization was not accepted:" >&2
  cat "$RESULT_JSON" >&2
  rm -f "$RESULT_JSON"
  exit 3
fi
rm -f "$RESULT_JSON"

# Staple the app
echo "[notarize] stapling app bundle"
xcrun stapler staple "$APP_PATH"

# Staple the DMG if a path was provided
if [[ -n "$DMG_ARG" && -f "$DMG_ARG" ]]; then
  echo "[notarize] stapling DMG: $DMG_ARG"
  xcrun stapler staple "$DMG_ARG"
fi

# Verify with spctl
echo "[notarize] spctl assessment"
spctl --assess --type execute --verbose "$APP_PATH"

echo "[notarize] done: app signed, notarized, and stapled"
[[ -n "$DMG_ARG" && -f "$DMG_ARG" ]] && echo "[notarize] DMG stapled: $DMG_ARG"
