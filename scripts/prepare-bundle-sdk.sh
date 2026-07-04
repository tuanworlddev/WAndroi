#!/bin/bash
# Prepare the SDK payload that gets bundled into WAndroid.app.
#
# Copies emulator + platform-tools + one arm64 Google Play system image into
# src-tauri/resources/sdk (gitignored). `npm run tauri build` then produces a
# fully self-contained DMG: first launch installs these into
# ~/Library/Application Support/WAndroid with zero downloads.
#
# Usage:
#   scripts/prepare-bundle-sdk.sh [SOURCE_SDK] [IMAGE_DIR_RELATIVE]
#
#   SOURCE_SDK           default: ~/Library/Android/sdk
#   IMAGE_DIR_RELATIVE   default: newest system-images/*/google_apis_playstore*/arm64-v8a
#
# Building WITHOUT a bundled SDK also works: the app then offers a
# license-gated download from Google's repository on first run (that is the
# path to use for public distribution — redistributing Google's emulator and
# Play images in a DMG requires reviewing Google's license terms yourself).

set -euo pipefail

SRC="${1:-$HOME/Library/Android/sdk}"
DEST="$(cd "$(dirname "$0")/.." && pwd)/src-tauri/resources/sdk"

if [[ ! -x "$SRC/emulator/emulator" ]]; then
  echo "error: no emulator at $SRC/emulator — pass the SDK path as \$1" >&2
  exit 1
fi
if [[ ! -x "$SRC/platform-tools/adb" ]]; then
  echo "error: no adb at $SRC/platform-tools" >&2
  exit 1
fi

# Pick the system image: explicit arg, or newest available arm64 Play image.
if [[ -n "${2:-}" ]]; then
  IMG_REL="$2"
else
  IMG_REL="$(cd "$SRC" && ls -d system-images/*/google_apis_playstore*/arm64-v8a 2>/dev/null | sort -V | tail -1 || true)"
fi
if [[ -z "$IMG_REL" || ! -f "$SRC/$IMG_REL/system.img" ]]; then
  echo "error: no arm64 Google Play system image found under $SRC/system-images" >&2
  echo "       install one first, e.g.: sdkmanager 'system-images;android-34;google_apis_playstore;arm64-v8a'" >&2
  exit 1
fi

echo "source SDK : $SRC"
echo "image      : $IMG_REL"
echo "dest       : $DEST"

rm -rf "$DEST"
mkdir -p "$DEST"

echo "copying platform-tools…"
ditto --noqtn "$SRC/platform-tools" "$DEST/platform-tools"

echo "copying emulator…"
ditto --noqtn "$SRC/emulator" "$DEST/emulator"
# Trim pieces the packaged app never uses (saves ~200 MB).
rm -rf "$DEST/emulator/netsim-ui" "$DEST/emulator/include" \
       "$DEST/emulator/lib/cmake" "$DEST/emulator/lib/pkgconfig" 2>/dev/null || true

echo "copying system image…"
ditto --noqtn "$SRC/$IMG_REL" "$DEST/$IMG_REL"

du -sh "$DEST"
echo "done — run 'npm run tauri build' to produce the self-contained DMG"
