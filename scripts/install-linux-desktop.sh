#!/usr/bin/env bash
# install-linux-desktop.sh — Install Krat desktop integration for the current user.
# Installs the .desktop file, icon, MIME package and Nautilus scripts, then
# refreshes the desktop database / icon cache when the tools are present.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"
DESKTOP_DIR="$DATA_HOME/applications"
ICON_DIR="$DATA_HOME/icons/hicolor/scalable/apps"
MIME_DIR="$DATA_HOME/mime/packages"
NAUTILUS_DIR="$DATA_HOME/nautilus/scripts"
BIN_DIR="${XDG_BIN_HOME:-$HOME/.local/bin}"

mkdir -p "$DESKTOP_DIR" "$ICON_DIR" "$MIME_DIR" "$NAUTILUS_DIR" "$BIN_DIR"

# Desktop entry
cp packaging/linux/krat.desktop "$DESKTOP_DIR/krat.desktop"

# Install the GUI (and CLI when built) into the user's bin directory.
GUI_SRC="${KRAT_GUI_BIN:-}"
if [[ -z "$GUI_SRC" ]]; then
  for candidate in target/release/krat-gui target/universal-apple-darwin/release/krat-gui apps/krat-gui/src-tauri/target/release/krat-gui; do
    if [[ -x "$candidate" ]]; then GUI_SRC="$candidate"; break; fi
  done
fi
if [[ -n "$GUI_SRC" && -x "$GUI_SRC" ]]; then
  install -m 0755 "$GUI_SRC" "$BIN_DIR/krat-gui"
  echo "  GUI binary: $BIN_DIR/krat-gui"
else
  echo "warning: built krat-gui binary not found; build it with 'cargo build --release -p krat-gui' or set KRAT_GUI_BIN=/path/to/krat-gui" >&2
fi
if [[ -x target/release/krat ]]; then
  install -m 0755 target/release/krat "$BIN_DIR/krat"
  echo "  CLI binary: $BIN_DIR/krat"
elif [[ -n "${KRAT_CLI_BIN:-}" && -x "${KRAT_CLI_BIN}" ]]; then
  install -m 0755 "$KRAT_CLI_BIN" "$BIN_DIR/krat"
  echo "  CLI binary: $BIN_DIR/krat"
else
  echo "warning: built krat CLI not found; Nautilus scripts need 'krat' on PATH (set KRAT_BIN)" >&2
fi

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
find "$NAUTILUS_DIR" -maxdepth 1 -type f -name '*.sh' -exec chmod +x {} +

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
echo "  Binaries: $BIN_DIR (ensure this directory is on PATH)"
echo "  Nautilus scripts: $NAUTILUS_DIR/"
