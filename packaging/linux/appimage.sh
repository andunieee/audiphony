#!/usr/bin/env bash
# Build dist/audiphony-<version>-x86_64.AppImage from dist/stage (run stage.sh first).
# Needs appimagetool, or downloads it.
set -euo pipefail
cd "$(dirname "$0")/../.."
version=$(packaging/version.sh)
tmp=$(mktemp -d)
dir=$tmp/audiphony.AppDir
cp -a dist/stage "$dir"
cp packaging/linux/dev.audiphony.app.desktop "$dir/"
cp packaging/icons/512.png "$dir/dev.audiphony.app.png"
ln -s usr/bin/audiphony "$dir/AppRun"

if ! command -v appimagetool >/dev/null; then
    curl -fsSL -o "$tmp/appimagetool" https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage
    chmod +x "$tmp/appimagetool"
    export PATH="$tmp:$PATH"
fi
ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 appimagetool "$dir" "dist/audiphony-$version-x86_64.AppImage"
