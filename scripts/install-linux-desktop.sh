#!/usr/bin/env bash
# install-linux-desktop.sh — Install Krat desktop integration for the current user.
# Installs the .desktop file, icon, MIME package and Nautilus scripts, then
# refreshes the desktop database / icon cache when the tools are present.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

DESKTOP_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
ICON_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/scalable/apps"
MIME_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/mime/packages"
NAUTILUS_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/nautilus/scripts"

mkdir -p "$DESKTOP_DIR" "$ICON_DIR" "$MIME_DIR" "$NAUTILUS_DIR"

# Desktop entry
cp packaging/linux/krat.desktop "$DESKTOP_DIR/krat.desktop"

# Icon (reuse the rendered logo as the app icon)
if [[ -f assets/logo.png ]]; then
  cp assets/logo.png "$ICON_DIR/krat.png"
fi

# Custom MIME types
if [[ -f packaging/linux/krat-mime.xml ]]; then
  cp packaging/linux/krat-mime.xml "$MIME_DIR/krat.xml"
fi

# Nautilus context-menu scripts
cp "packaging/linux/nautilus-scripts/Compress with Krat (.zip).sh" "$NAUTILUS_DIR/"
cp "packaging/linux/nautilus-scripts/Compress with Krat (.zpaq).sh" "$NAUTILUS_DIR/"
chmod +x "$NAUTILUS_DIR"/"*.sh"

# Refresh databases if the tools exist
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$DESKTOP_DIR" 2>/dev/null || true
fi
if command -v update-mime-database >/dev/null 2>&1; then
  update-mime-database "${XDG_DATA_HOME:-$HOME/.local/share}/mime" 2>/dev/null || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -q -t "${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor" 2>/dev/null || true
fi

echo "Krat desktop integration installed for $USER."
echo "  Desktop: $DESKTOP_DIR/krat.desktop"
echo "  Nautilus scripts: $NAUTILUS_DIR/"
