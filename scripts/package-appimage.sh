#!/usr/bin/env bash
set -euo pipefail

# Repack a Tauri-built AppImage with X-AppImage-* desktop metadata,
# embedded gh-releases-zsync update info, and a companion .zsync file.
#
# Usage: scripts/package-appimage.sh <input.AppImage> <output_dir>

IN_APPIMAGE="${1:-}"
OUT_DIR="${2:-release}"
REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OWNER="TargetZero1"
REPO="paperbat"
APP_NAME="Paperbat"

if [ -z "$IN_APPIMAGE" ] || [ ! -f "$IN_APPIMAGE" ]; then
  echo "Usage: $0 <input.AppImage> <output_dir>" >&2
  exit 1
fi

VERSION="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["version"])' "$REPO_ROOT/apps/desktop/src-tauri/tauri.conf.json")"
if [ -z "$VERSION" ]; then
  echo "Could not read version from tauri.conf.json" >&2
  exit 1
fi

if ! command -v zsyncmake >/dev/null 2>&1; then
  echo "zsyncmake is required (install package: zsync)" >&2
  exit 1
fi

mkdir -p "$OUT_DIR"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

cp "$IN_APPIMAGE" "$WORK_DIR/in.AppImage"
chmod +x "$WORK_DIR/in.AppImage"

(
  cd "$WORK_DIR"
  APPIMAGE_EXTRACT_AND_RUN=1 ./in.AppImage --appimage-extract >/dev/null
)

DESKTOP_FILE="$(find "$WORK_DIR/squashfs-root" -maxdepth 2 -name '*.desktop' -print -quit)"
if [ -z "$DESKTOP_FILE" ] || [ ! -f "$DESKTOP_FILE" ]; then
  echo "Could not locate .desktop file inside AppImage" >&2
  exit 1
fi

# Strip any previous X-AppImage-* keys and write current release metadata.
grep -v '^X-AppImage-' "$DESKTOP_FILE" > "$WORK_DIR/app.desktop"
cat >> "$WORK_DIR/app.desktop" <<EOF
X-AppImage-Homepage=https://github.com/${OWNER}/${REPO}
X-AppImage-Name=${APP_NAME}
X-AppImage-Version=${VERSION}
X-AppImage-Arch=x86_64
X-AppImage-UpdateURL=https://github.com/${OWNER}/${REPO}
EOF
mv "$WORK_DIR/app.desktop" "$DESKTOP_FILE"
chmod -R a+rX "$WORK_DIR/squashfs-root"

# Resolve or cache appimagetool.
CACHE_DIR="${XDG_CACHE_HOME:-$HOME/.cache}/paperbat-tools"
mkdir -p "$CACHE_DIR"
APPIMAGETOOL="$CACHE_DIR/appimagetool-x86_64.AppImage"
if [ ! -x "$APPIMAGETOOL" ]; then
  curl -fsSL --retry 3 \
    "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage" \
    -o "$APPIMAGETOOL"
  chmod +x "$APPIMAGETOOL"
fi

UPD_INFO="gh-releases-zsync|${OWNER}|${REPO}|latest|${APP_NAME}_*_amd64.AppImage.zsync"
OUT_APPIMAGE="$OUT_DIR/${APP_NAME}_${VERSION}_amd64.AppImage"
rm -f "$OUT_APPIMAGE" "${OUT_APPIMAGE}.zsync"

(
  cd "$OUT_DIR"
  ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$APPIMAGETOOL" \
    -u "$UPD_INFO" \
    "$WORK_DIR/squashfs-root" \
    "$(basename "$OUT_APPIMAGE")"
)

if [ ! -f "$OUT_APPIMAGE" ] || [ ! -f "${OUT_APPIMAGE}.zsync" ]; then
  echo "Expected both $OUT_APPIMAGE and ${OUT_APPIMAGE}.zsync to be generated" >&2
  exit 1
fi

if ! readelf -p .upd_info "$OUT_APPIMAGE" 2>/dev/null | grep -Fq "$UPD_INFO" && ! grep -aFq "$UPD_INFO" "$OUT_APPIMAGE"; then
  echo "Embedded update info string not found in $OUT_APPIMAGE" >&2
  exit 1
fi

echo "AppImage packaged with update metadata and zsync:"
ls -lh "$OUT_APPIMAGE" "${OUT_APPIMAGE}.zsync"
