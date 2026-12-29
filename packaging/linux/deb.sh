#!/usr/bin/env bash
# Build dist/podmaster_<version>_amd64.deb from dist/stage (run stage.sh first). Needs dpkg-deb.
set -euo pipefail
cd "$(dirname "$0")/../.."
version=$(packaging/version.sh)
dir=$(mktemp -d)/podmaster
cp -a dist/stage "$dir"
mkdir -p "$dir/DEBIAN"
cat > "$dir/DEBIAN/control" <<CONTROL
Package: podmaster
Version: $version
Architecture: amd64
Maintainer: andunie <andunie@cassis.cash>
Installed-Size: $(du -sk "$dir" | cut -f1)
Depends: libc6 (>= 2.35), libstdc++6, libgcc-s1, libfontconfig1, libfreetype6, libegl1, libgl1, libxkbcommon0, libmpv2 | libmpv1
Recommends: libwayland-client0, libwayland-egl1, libx11-xcb1, libxcursor1, libxi6, libxrandr2, yt-dlp
Section: sound
Priority: optional
Homepage: https://github.com/andunieee/podmaster
Description: Podcast player for RSS, nostr and YouTube
CONTROL
dpkg-deb --root-owner-group --build "$dir" "dist/podmaster_${version}_amd64.deb"
