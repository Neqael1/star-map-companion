#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="${1:-$(sed -n 's/^version = "\([^"]*\)"/\1/p' "$ROOT/Cargo.toml" | head -n 1)}"
ARCH="${2:-$(uname -m)}"
case "$ARCH" in
  x86_64|amd64) ARCH=x86_64 ;;
  aarch64|arm64) ARCH=aarch64 ;;
  *) echo "Unsupported Linux architecture: $ARCH" >&2; exit 2 ;;
esac
PACKAGE="star-map-companion-${VERSION}-linux-${ARCH}"
OUT="${OUTPUT_DIR:-$ROOT/dist}"
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT

cargo build --locked --release --manifest-path "$ROOT/Cargo.toml"
mkdir -p "$STAGE/$PACKAGE"
install -m 0755 "$ROOT/target/release/star-map-companion" "$STAGE/$PACKAGE/star-map-companion"
install -m 0755 "$ROOT/scripts/linux-install.sh" "$STAGE/$PACKAGE/install.sh"
install -m 0755 "$ROOT/scripts/linux-uninstall.sh" "$STAGE/$PACKAGE/uninstall.sh"
install -m 0644 "$ROOT/scripts/star-map-companion.desktop" "$STAGE/$PACKAGE/star-map-companion.desktop"
install -m 0644 "$ROOT/THIRD-PARTY-NOTICES.txt" "$STAGE/$PACKAGE/THIRD-PARTY-NOTICES.txt"
if [[ -f "$ROOT/assets/star-map-companion.png" ]]; then
  mkdir -p "$STAGE/$PACKAGE/assets"
  install -m 0644 "$ROOT/assets/star-map-companion.png" "$STAGE/$PACKAGE/assets/star-map-companion.png"
fi
cat > "$STAGE/$PACKAGE/README.txt" <<'EOF'
Star Map Companion (Linux)

Run ./install.sh to install for the current user and add an application menu entry.
Run ./uninstall.sh to remove that user installation.
EOF
mkdir -p "$OUT"
tar -C "$STAGE" -czf "$OUT/$PACKAGE.tar.gz" "$PACKAGE"
echo "$OUT/$PACKAGE.tar.gz"
