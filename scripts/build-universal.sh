#!/usr/bin/env bash
# build-universal.sh — Build a macOS universal (Apple Silicon + Intel) Tauri DMG for Krat.
# Usage: ./scripts/build-universal.sh [--no-dmg]
#
# Reads the workspace version from Cargo.toml, builds the GUI for
# universal-apple-darwin, stages the .app with an /Applications symlink, and
# produces dist/Krat_<VERSION>_universal.dmg. Prints the DMG sha256.
set -euo pipefail

NO_DMG=0
if [[ "${1:-}" == "--no-dmg" ]]; then
  NO_DMG=1
fi

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

# Read version from workspace Cargo.toml
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)"
if [[ -z "$VERSION" ]]; then
  echo "error: could not read version from Cargo.toml" >&2
  exit 1
fi

APP_NAME="Krat"
APP_BUNDLE="${APP_NAME}.app"
APP_PATH="target/universal-apple-darwin/release/bundle/macos/${APP_BUNDLE}"
DMG_OUT="dist/Krat_${VERSION}_universal.dmg"

echo "[build-universal] version=$VERSION"

# Ensure Apple Silicon + Intel targets are installed
for target in aarch64-apple-darwin x86_64-apple-darwin; do
  if ! rustup target list --installed 2>/dev/null | grep -qx "$target"; then
    echo "[build-universal] adding rust target $target"
    rustup target add "$target"
  fi
done

# Ensure GUI npm dependencies (use the lockfile)
if [[ ! -d apps/krat-gui/node_modules ]]; then
  echo "[build-universal] running npm ci in apps/krat-gui"
  npm ci --prefix apps/krat-gui
fi

# Build the Tauri app bundle for universal macOS
echo "[build-universal] npm run build -- --target universal-apple-darwin --bundles app"
npm --prefix apps/krat-gui run build -- --target universal-apple-darwin --bundles app

# Locate the built .app (fall back to known Tauri paths)
if [[ ! -d "$APP_PATH" ]]; then
  APP_PATH="$(find target/universal-apple-darwin/release/bundle -maxdepth 3 -type d -name '*.app' | head -n1)"
fi
if [[ -z "$APP_PATH" || ! -d "$APP_PATH" ]]; then
  echo "error: could not locate ${APP_BUNDLE} under target/universal-apple-darwin/release/bundle" >&2
  exit 1
fi
echo "[build-universal] app bundle: $APP_PATH"

if [[ "$NO_DMG" -eq 1 ]]; then
  echo "[build-universal] app bundle ready at $APP_PATH (no DMG requested)"
  if [[ -n "${GITHUB_OUTPUT:-}" ]]; then echo "APP_PATH=$APP_PATH" >> "$GITHUB_OUTPUT"; fi
  exit 0
fi

mkdir -p dist

# Stage the bundle into a temp dir with an /Applications symlink
STAGING="$(mktemp -d)"
APP_STAGE="${STAGING}/${APP_BUNDLE}"
cp -a "$APP_PATH" "$APP_STAGE"
ln -s /Applications "${STAGING}/Applications"

# Prefer diskutil; fall back to hdiutil
if command -v diskutil >/dev/null 2>&1; then
  echo "[build-universal] creating DMG with diskutil"
  rm -f "$DMG_OUT"
  diskutil image create from "$STAGING" \
    --format UDZO \
    --volumeName "Krat ${VERSION}" \
    "$DMG_OUT" >/dev/null
else
  echo "[build-universal] creating DMG with hdiutil"
  hdiutil create -srcfolder "$STAGING" -volname "Krat ${VERSION}" -ov -format UDZO -o "$DMG_OUT" >/dev/null
fi

rm -rf "$STAGING"

if [[ ! -f "$DMG_OUT" ]]; then
  echo "error: DMG was not created at $DMG_OUT" >&2
  exit 1
fi

echo "[build-universal] DMG created: $DMG_OUT"
DMG_SHA="$(shasum -a 256 "$DMG_OUT" | awk '{print $1}')"
echo "sha256: $DMG_SHA"
if [[ -n "${GITHUB_OUTPUT:-}" ]]; then echo "DMG_PATH=$DMG_OUT" >> "$GITHUB_OUTPUT"; fi
if [[ -n "${GITHUB_OUTPUT:-}" ]]; then echo "DMG_SHA256=$DMG_SHA" >> "$GITHUB_OUTPUT"; fi
