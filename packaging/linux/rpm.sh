#!/usr/bin/env bash
# Build dist/audiphony-<version>-1.x86_64.rpm from dist/stage (run stage.sh first). Needs rpmbuild.
set -euo pipefail
cd "$(dirname "$0")/../.."
version=$(packaging/version.sh)
top=$(mktemp -d)
stage=$(realpath dist/stage)
cat > "$top/audiphony.spec" <<SPEC
Name: audiphony
Version: $version
Release: 1
Summary: Podcast player for RSS, nostr and YouTube
License: AGPL-3.0-or-later
URL: https://github.com/andunieee/audiphony
Requires: libxkbcommon.so.0()(64bit)
Requires: libmpv.so.2()(64bit)
Recommends: yt-dlp
%define _build_id_links none
%define __strip /bin/true
%description
Podcast player for RSS, nostr and YouTube.
%install
cp -a $stage/. %{buildroot}/
%files
/usr/bin/audiphony
/usr/share/applications/dev.audiphony.app.desktop
/usr/share/icons/hicolor/*/apps/dev.audiphony.app.png
SPEC
rpmbuild --define "_topdir $top" -bb "$top/audiphony.spec"
cp "$top"/RPMS/x86_64/*.rpm dist/
