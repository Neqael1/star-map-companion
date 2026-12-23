#!/usr/bin/env bash
set -euo pipefail

rm -rf "${XDG_DATA_HOME:-$HOME/.local/share}/star-map-companion"
rm -f "${XDG_BIN_HOME:-$HOME/.local/bin}/star-map-companion"
rm -f "${XDG_DATA_HOME:-$HOME/.local/share}/applications/star-map-companion.desktop"
rm -f "${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/128x128/apps/star-map-companion.png"
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "${XDG_DATA_HOME:-$HOME/.local/share}/applications" >/dev/null 2>&1 || true
fi
echo "Removed the current user's Star Map Companion installation."
