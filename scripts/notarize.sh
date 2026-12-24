#!/usr/bin/env bash
# notarize.sh — Codesign and notarize the Krat macOS app, then (optionally)
# build, notarize and staple a DMG containing the signed app.
# Usage: ./scripts/notarize.sh <app_bundle_path> [dmg_out_path]
#
# Signing identity:
#   CODESIGN_IDENTITY (or APPLE_SIGNING_IDENTITY) — e.g. "Developer ID Application: Name (TEAMID)"
# Notary credentials (either Apple ID or an App Store Connect API key):
#   APPLE_ID + APPLE_TEAM_ID + APPLE_APP_PASSWORD
#   APPLE_API_KEY (path to AuthKey_XXXX.p8) + APPLE_API_KEY_ID + APPLE_API_ISSUER
#
# The app is signed with hardened runtime + packaging/macos/entitlements.plist,
# verified, zipped, submitted with notarytool, and stapled. When a DMG output
# path is supplied, a fresh DMG is created from the signed/stapled app, then
# notarized, stapled, and assessed with spctl. Any failure exits non-zero.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

APP_ARG="${1:-}"
DMG_OUT="${2:-}"

if [[ -z "$APP_ARG" ]]; then
  echo "error: usage: $0 <app_bundle_path> [dmg_out_path]" >&2
  exit 2
fi

APP_PATH="$APP_ARG"
if [[ ! -d "$APP_PATH" && -d "target/universal-apple-darwin/release/bundle/macos/${APP_ARG}" ]]; then
  APP_PATH="target/universal-apple-darwin/release/bundle/macos/${APP_ARG}"
elif [[ ! -d "$APP_PATH" && -d "target/release/bundle/macos/${APP_ARG}" ]]; then
  APP_PATH="target/release/bundle/macos/${APP_ARG}"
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

CODESIGN_IDENTITY="${CODESIGN_IDENTITY:-${APPLE_SIGNING_IDENTITY:-}}"
APPLE_ID="${APPLE_ID:-}"
APPLE_TEAM_ID="${APPLE_TEAM_ID:-}"
APPLE_APP_PASSWORD="${APPLE_APP_PASSWORD:-}"
APPLE_API_KEY="${APPLE_API_KEY:-}"
APPLE_API_KEY_ID="${APPLE_API_KEY_ID:-}"
APPLE_API_ISSUER="${APPLE_API_ISSUER:-}"

missing=()
[[ -z "$CODESIGN_IDENTITY" ]] && missing+=("CODESIGN_IDENTITY (or APPLE_SIGNING_IDENTITY)")
USE_API_KEY=0
if [[ -n "$APPLE_API_KEY$APPLE_API_KEY_ID$APPLE_API_ISSUER" ]]; then
  [[ -z "$APPLE_API_KEY" ]] && missing+=("APPLE_API_KEY")
  [[ -z "$APPLE_API_KEY_ID" ]] && missing+=("APPLE_API_KEY_ID")
  [[ -z "$APPLE_API_ISSUER" ]] && missing+=("APPLE_API_ISSUER")
  if [[ -n "$APPLE_API_KEY" && ! -f "$APPLE_API_KEY" ]]; then
    missing+=("APPLE_API_KEY (file not found: $APPLE_API_KEY)")
  fi
  USE_API_KEY=1
else
  [[ -z "$APPLE_ID" ]] && missing+=("APPLE_ID")
  [[ -z "$APPLE_TEAM_ID" ]] && missing+=("APPLE_TEAM_ID")
  [[ -z "$APPLE_APP_PASSWORD" ]] && missing+=("APPLE_APP_PASSWORD")
fi

if [[ ${#missing[@]} -gt 0 ]]; then
  echo "error: missing required environment variables for notarization:" >&2
  for m in "${missing[@]}"; do echo "  - $m" >&2; done
  exit 2
fi

if ! security find-identity -v -p codesigning 2>/dev/null | grep -Fq "$CODESIGN_IDENTITY"; then
  echo "error: code signing identity not found in keychain: $CODESIGN_IDENTITY" >&2
  exit 2
fi

echo "[notarize] identity: $CODESIGN_IDENTITY"
echo "[notarize] app: $APP_PATH"
[[ -n "$DMG_OUT" ]] && echo "[notarize] dmg out: $DMG_OUT"

TMP_DIR="$(mktemp -d)"
cleanup() {
  rm -rf "$TMP_DIR"
}
trap cleanup EXIT

# 1) Sign nested executables/dylibs first, then the outer bundle without --deep.
echo "[notarize] signing nested binaries"
while IFS= read -r -d '' bin; do
  codesign --force --sign "$CODESIGN_IDENTITY" --timestamp --options runtime "$bin" >/dev/null
done < <(find "$APP_PATH/Contents" -type f \( -perm -u+x -o -name '*.dylib' \) -print0)

echo "[notarize] signing app bundle with hardened runtime"
codesign --force --sign "$CODESIGN_IDENTITY" --timestamp --entitlements "$ENTITLEMENTS" \
  --options runtime "$APP_PATH"
codesign --verify --deep --strict --verbose=2 "$APP_PATH"

# 2) Store a temporary notarytool keychain profile. The API-key path keeps
# credentials out of process argv; the Apple ID path passes the app-specific
# password once to store-credentials (never to submit).
PROFILE="krat-notary-$$-${RANDOM}"
if [[ "$USE_API_KEY" -eq 1 ]]; then
  xcrun notarytool store-credentials "$PROFILE" \
    --key "$APPLE_API_KEY" \
    --key-id "$APPLE_API_KEY_ID" \
    --issuer "$APPLE_API_ISSUER"
else
  xcrun notarytool store-credentials "$PROFILE" \
    --apple-id "$APPLE_ID" \
    --team-id "$APPLE_TEAM_ID" \
    --password "$APPLE_APP_PASSWORD"
fi

submit_and_wait() {
  local artifact="$1"
  local out="$TMP_DIR/notary-result.json"
  echo "[notarize] submitting $(basename "$artifact") to notarytool (--wait)"
  xcrun notarytool submit "$artifact" --keychain-profile "$PROFILE" --wait --output-format json > "$out"
  if ! grep -q '"status"[[:space:]]*:[[:space:]]*"Accepted"' "$out"; then
    echo "error: notarization was not accepted for $artifact:" >&2
    cat "$out" >&2
    return 3
  fi
}

# 3) Notarize + staple the app bundle.
APP_ZIP="$TMP_DIR/$(basename "$APP_PATH").zip"
ditto -c -k --keepParent "$APP_PATH" "$APP_ZIP"
submit_and_wait "$APP_ZIP"
echo "[notarize] stapling app bundle"
xcrun stapler staple "$APP_PATH"
xcrun stapler validate "$APP_PATH"

# 4) Optional DMG: build from the signed/stapled app, then notarize + staple the DMG.
if [[ -n "$DMG_OUT" ]]; then
  echo "[notarize] creating DMG from signed app: $DMG_OUT"
  STAGE="$TMP_DIR/stage"
  mkdir -p "$STAGE"
  cp -a "$APP_PATH" "$STAGE/$(basename "$APP_PATH")"
  ln -s /Applications "$STAGE/Applications"
  DMG_DIR="$(dirname "$DMG_OUT")"
  mkdir -p "$DMG_DIR"
  rm -f "$DMG_OUT"
  VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)"
  if command -v diskutil >/dev/null 2>&1; then
    diskutil image create from "$STAGE" --format UDZO --volumeName "Krat ${VERSION}" "$DMG_OUT" >/dev/null
  else
    hdiutil create -srcfolder "$STAGE" -volname "Krat ${VERSION}" -ov -format UDZO -o "$DMG_OUT" >/dev/null
  fi
  submit_and_wait "$DMG_OUT"
  echo "[notarize] stapling DMG: $DMG_OUT"
  xcrun stapler staple "$DMG_OUT"
  xcrun stapler validate "$DMG_OUT"
  spctl --assess --type open --context context:primary-signature --verbose "$DMG_OUT"
fi

echo "[notarize] spctl assessment (app)"
spctl --assess --type execute --verbose "$APP_PATH"
echo "[notarize] done"
if [[ -n "$DMG_OUT" ]]; then
  echo "[notarize] notarized DMG: $DMG_OUT"
  shasum -a 256 "$DMG_OUT"
fi
