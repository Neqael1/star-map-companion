#!/usr/bin/env bash
set -euo pipefail

SOURCE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
APP_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/star-map-companion"
BIN_DIR="${XDG_BIN_HOME:-$HOME/.local/bin}"
APPS_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
ICON_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/128x128/apps"

mkdir -p "$APP_DIR" "$BIN_DIR" "$APPS_DIR"
install -m 0755 "$SOURCE_DIR/star-map-companion" "$APP_DIR/star-map-companion"
ln -sfn "$APP_DIR/star-map-companion" "$BIN_DIR/star-map-companion"
if [[ -f "$SOURCE_DIR/assets/star-map-companion.png" ]]; then
  mkdir -p "$ICON_DIR"
  install -m 0644 "$SOURCE_DIR/assets/star-map-companion.png" "$ICON_DIR/star-map-companion.png"
  ICON="star-map-companion"
else
  ICON="applications-internet"
fi
sed "s|@EXEC@|$BIN_DIR/star-map-companion|g; s|@ICON@|$ICON|g" \
  "$SOURCE_DIR/star-map-companion.desktop" > "$APPS_DIR/star-map-companion.desktop"
chmod 0644 "$APPS_DIR/star-map-companion.desktop"
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$APPS_DIR" >/dev/null 2>&1 || true
fi
echo "Installed Star Map Companion. Launch it from your application menu or run $BIN_DIR/star-map-companion."
