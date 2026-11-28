#!/usr/bin/env bash
set -euo pipefail

# Build a portable AppImage (x86_64 or aarch64 via ARCH) for fastcsv from a
# pre-built release/dist binary and pre-rendered PNG icons (no librsvg2-bin required).
#
# Usage:
#   ARCH=x86_64 packaging/linux/build-appimage.sh <version> [binary_path] [output_dir]

if [[ $# -lt 1 || $# -gt 3 ]]; then
  echo "Usage: $0 <version> [binary_path] [output_dir]" >&2
  exit 2
fi

VERSION="$1"
BIN_PATH="${2:-target/dist/fastcsv}"
OUT_DIR="${3:-target/appimage}"
ARCH="${ARCH:-$(uname -m)}"

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$REPO_ROOT"

if [[ ! -f "$BIN_PATH" ]]; then
  echo "Error: binary not found at '$BIN_PATH'" >&2
  exit 1
fi

DESKTOP_FILE="packaging/linux/fastcsv.desktop"
METAINFO_FILE="packaging/linux/io.github.mochi_cut.fastcsv.metainfo.xml"
ICON_SIZES=(16 32 48 64 128 256 512)

for f in "$DESKTOP_FILE" "$METAINFO_FILE"; do
  if [[ ! -f "$f" ]]; then
    echo "Error: required metadata file missing: '$f'" >&2
    exit 1
  fi
done

for size in "${ICON_SIZES[@]}"; do
  if [[ ! -f "assets/icons/fastcsv-${size}.png" ]]; then
    echo "Error: pre-rendered icon missing: 'assets/icons/fastcsv-${size}.png'" >&2
    exit 1
  fi
done

WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

APPDIR="$WORK_DIR/fastcsv.AppDir"
mkdir -p \
  "$APPDIR/usr/bin" \
  "$APPDIR/usr/share/applications" \
  "$APPDIR/usr/share/metainfo"

install -Dm755 "$BIN_PATH" "$APPDIR/usr/bin/fastcsv"
install -Dm644 "$DESKTOP_FILE" "$APPDIR/usr/share/applications/fastcsv.desktop"
install -Dm644 "$DESKTOP_FILE" "$APPDIR/fastcsv.desktop"
install -Dm644 "$METAINFO_FILE" "$APPDIR/usr/share/metainfo/io.github.mochi_cut.fastcsv.metainfo.xml"

for size in "${ICON_SIZES[@]}"; do
  install -Dm644 \
    "assets/icons/fastcsv-${size}.png" \
    "$APPDIR/usr/share/icons/hicolor/${size}x${size}/apps/fastcsv.png"
done

install -Dm644 "assets/icons/fastcsv-256.png" "$APPDIR/fastcsv.png"
ln -sf "fastcsv.png" "$APPDIR/.DirIcon"

cat <<'EOF' > "$APPDIR/AppRun"
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/bin/fastcsv" "$@"
EOF
chmod 755 "$APPDIR/AppRun"

if [[ -n "${APPIMAGETOOL:-}" ]]; then
  TOOL="$APPIMAGETOOL"
elif command -v appimagetool >/dev/null 2>&1; then
  TOOL="$(command -v appimagetool)"
else
  TOOL="$WORK_DIR/appimagetool-${ARCH}.AppImage"
  TOOL_URL="https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-${ARCH}.AppImage"
  echo "Downloading appimagetool from $TOOL_URL ..."
  curl -fsSL "$TOOL_URL" -o "$TOOL"
  chmod +x "$TOOL"
fi

mkdir -p "$OUT_DIR"
OUT_FILE="$OUT_DIR/fastcsv-${VERSION}-${ARCH}.AppImage"

if [[ "$TOOL" == *.AppImage ]] || "$TOOL" --help 2>&1 | grep -q -- "--appimage-extract-and-run"; then
  ARCH="$ARCH" "$TOOL" --appimage-extract-and-run "$APPDIR" "$OUT_FILE"
else
  ARCH="$ARCH" "$TOOL" "$APPDIR" "$OUT_FILE"
fi

chmod +x "$OUT_FILE"
ls -lh "$OUT_FILE"
